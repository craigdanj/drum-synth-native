//! Offline rendering: hits, loops and stems to WAV, and patterns to MIDI files.
//! No audio hardware needed.

use crate::dsp::pad::render_pad_hit;
use crate::dsp::shared::{Shared, COND_FILL};
use crate::dsp::{build_engine, shared::Step};
use crate::params::*;
use soniclaw::core::ProcessSpec;
use std::sync::Arc;

pub const SR: u32 = 48_000;

/// One hit of pad `pad` at full velocity through its inserts, mono, normalised to -0.3 dBFS.
pub fn render_pad(params: &Params, shared: &Shared, pad: usize) -> Vec<f32> {
    let mut out = render_pad_hit(&params.pads[pad], shared.sample(pad), 1.0, SR as f32, 8.0);
    normalise(&mut out, 0.966);
    out
}

pub fn normalise(x: &mut [f32], target: f32) {
    let peak = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 1e-6 {
        let g = target / peak;
        x.iter_mut().for_each(|s| *s *= g);
    }
}

/// Length of one bar of pattern `pat` in seconds.
pub fn bar_secs(params: &Params, shared: &Shared, pat: usize) -> f64 {
    let spb = SCALE_STEPS_PER_BEAT[idx(&params.scale).min(SCALES.len() - 1)];
    60.0 / params.bpm.get() as f64 * shared.pattern_len(pat) as f64 / spb
}

/// A private copy of the parameters (so renders never touch what's playing).
fn copy_params(params: &Params) -> Arc<Params> {
    let p = Params::new().expect("parameters");
    p.set_values(&params.values());
    Arc::new(p)
}

/// `bars` bars through the full mix, plus a reverb/delay tail of `tail` seconds.
/// Plays the chain in song mode, otherwise the queued pattern. `solo` renders one pad
/// alone (a stem). Interleaved stereo.
pub fn render_loop(
    params: &Params,
    source: &Shared,
    bars: usize,
    solo: Option<usize>,
    tail: f64,
) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
    let params = copy_params(params);
    let _ = params.play.set(0.0);
    if let Some(s) = solo {
        for (i, p) in params.pads.iter().enumerate() {
            let _ = p.solo.set((i == s) as u8 as f32);
            let _ = p.mute.set(0.0);
        }
    }
    let shared = Arc::new(Shared::default());
    shared.set_song(&source.song());
    shared.set_queued(source.queued());
    for p in 0..PADS {
        shared.set_sample(p, source.sample(p));
    }
    let mut engine = build_engine(&params, &shared, None, true)?;
    engine.prepare(ProcessSpec {
        sample_rate: SR as f64,
        max_block_frames: 256,
        channels: 2,
    })?;
    let song = on(&params.song);
    let mut secs = 0.0;
    for b in 0..bars {
        let pat = if song { shared.chain_at(b) } else { shared.queued() };
        secs += bar_secs(&params, &shared, pat);
    }
    let total = ((secs + tail) * SR as f64) as usize;
    let play_frames = (secs * SR as f64) as usize;
    let mut out = vec![0.0f32; total * 2];
    let mut pos = 0;
    while pos < total {
        let n = 256.min(total - pos);
        if pos >= play_frames {
            // tail: stop the sequencer, let sends ring out
            for p in &params.pads {
                let _ = p.mute.set(1.0);
            }
        }
        engine.process(&mut out[pos * 2..(pos + n) * 2], &[])?;
        pos += n;
    }
    Ok(out)
}

pub fn write_wav(path: &std::path::Path, channels: u16, samples: &[f32]) -> Result<(), Box<dyn std::error::Error>> {
    soniclaw::io::write_wav(path, SR, channels, samples)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// MIDI file export
// ---------------------------------------------------------------------------

const PPQ: u32 = 96;

fn vlq(mut v: u32, out: &mut Vec<u8>) {
    let mut buf = [0u8; 5];
    let mut i = 4;
    buf[i] = (v & 0x7f) as u8;
    v >>= 7;
    while v > 0 {
        i -= 1;
        buf[i] = (v & 0x7f) as u8 | 0x80;
        v >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

/// The patterns as a type-0 Standard MIDI File on channel 10 with GM drum notes.
/// Plays the chain in song mode (otherwise the queued pattern) `repeats` times.
/// Ratchets become repeated notes, swing is applied, fill-only steps are left out
/// and probability steps are always written.
pub fn midi_file(params: &Params, shared: &Shared, repeats: usize) -> Vec<u8> {
    let spb = SCALE_STEPS_PER_BEAT[idx(&params.scale).min(SCALES.len() - 1)];
    let ticks_per_step = PPQ as f64 / spb;
    let swing = params.swing.get() as f64;
    let order: Vec<usize> = if on(&params.song) {
        shared.chain().iter().map(|p| *p as usize).collect()
    } else {
        vec![shared.queued()]
    };
    // (tick, on?, note, vel)
    let mut ev: Vec<(u32, bool, u8, u8)> = vec![];
    let mut bar_start = 0.0f64;
    let mut track_pos = [0usize; PADS];
    let mut last_pat = usize::MAX;
    for _ in 0..repeats.max(1) {
        for &pat in &order {
            if pat != last_pat {
                track_pos = [0; PADS];
                last_pat = pat;
            }
            let bar = shared.pattern_len(pat);
            for g in 0..bar {
                let t0 = bar_start + (g as f64 + if g % 2 == 1 { swing } else { 0.0 }) * ticks_per_step;
                for pad in 0..PADS {
                    let len = shared.track_len(pat, pad);
                    let t = track_pos[pad] % len;
                    track_pos[pad] = (t + 1) % len;
                    let s: Step = shared.step(pat, pad, t);
                    if s.vel == 0 || s.cond == COND_FILL {
                        continue;
                    }
                    let r = s.ratchets();
                    for k in 0..r {
                        let at = t0 + k as f64 * ticks_per_step / r as f64;
                        let len_t = (ticks_per_step / r as f64 * 0.5).max(1.0);
                        ev.push((at.round() as u32, true, PAD_NOTES[pad], s.vel.max(1)));
                        ev.push(((at + len_t).round() as u32, false, PAD_NOTES[pad], 0));
                    }
                }
            }
            bar_start += bar as f64 * ticks_per_step;
        }
    }
    ev.sort_by_key(|e| (e.0, e.1)); // note-offs before note-ons at the same tick
    let mut trk = vec![];
    // tempo
    let us = (60_000_000.0 / params.bpm.get() as f64).round() as u32;
    trk.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, (us >> 16) as u8, (us >> 8) as u8, us as u8]);
    let name = b"Drumforge";
    trk.extend_from_slice(&[0x00, 0xFF, 0x03, name.len() as u8]);
    trk.extend_from_slice(name);
    let mut last = 0;
    for (t, is_on, note, vel) in ev {
        vlq(t - last, &mut trk);
        last = t;
        trk.extend_from_slice(&[if is_on { 0x99 } else { 0x89 }, note, vel]);
    }
    let end = (bar_start.round() as u32).max(last);
    vlq(end - last, &mut trk);
    trk.extend_from_slice(&[0xFF, 0x2F, 0x00]);
    let mut out = b"MThd".to_vec();
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(PPQ as u16).to_be_bytes());
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(trk.len() as u32).to_be_bytes());
    out.extend_from_slice(&trk);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_file_has_one_note_per_hit() {
        let params = Params::new().unwrap();
        let shared = Shared::default();
        shared.set_step(0, 0, 0, Step::on(100));
        shared.set_step(0, 1, 4, Step { vel: 90, ratchet: 3, ..Default::default() });
        shared.set_step(0, 2, 8, Step { vel: 90, cond: COND_FILL, ..Default::default() });
        let f = midi_file(&params, &shared, 1);
        assert_eq!(&f[..4], b"MThd");
        let ons = f.windows(2).filter(|w| w[0] == 0x99).count();
        assert_eq!(ons, 4);
    }

    #[test]
    fn stems_and_loops_render() {
        let params = Params::new().unwrap();
        let shared = Shared::default();
        let kits = crate::kits::factory();
        crate::kits::apply(&params, &shared, &kits[1]);
        let full = render_loop(&params, &shared, 1, None, 0.2).unwrap();
        let kick = render_loop(&params, &shared, 1, Some(0), 0.2).unwrap();
        let e = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
        assert!(e(&kick) > 0.0 && e(&kick) < e(&full));
        assert_eq!(kick.len(), full.len());
    }
}
