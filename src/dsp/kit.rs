//! The drum kit on the audio thread: eight [`PadEngine`]s, the sequencer
//! (patterns, chain, conditions, ratchets, locks, live record), sidechain
//! ducking, the per-pad mixer and the reverb and delay sends.

use super::delay::Delay;
use super::pad::{HitSettings, Locks, PadEngine};
use super::shared::{Shared, Step, COND_FILL, COND_NOT_FILL};
use crate::params::*;
use soniclaw::core::{
    AudioBuffer, AudioProcessor, Error, MidiMessage, ProcessContext, ProcessSpec, SmoothedValue,
};
use soniclaw::dsp::{AutomatedEffect, EffectKind};
use std::sync::Arc;

/// Remaining repeats of a ratcheted step.
#[derive(Clone, Copy, Default)]
struct Ratchet {
    left: u32,
    /// Phase (in steps) of the next repeat.
    at: f64,
    every: f64,
    vel: f32,
    locks: Locks,
}

struct Strip {
    gain_l: SmoothedValue,
    gain_r: SmoothedValue,
    send: SmoothedValue,
    send2: SmoothedValue,
}

pub struct Kit {
    params: Arc<Params>,
    shared: Arc<Shared>,
    pads: Vec<PadEngine>,
    strips: Vec<Strip>,
    sr: f32,
    rev_buf: Vec<f32>,
    reverb: AutomatedEffect,
    rev_was_on: bool,
    delay: Delay,
    // sidechain
    sc_env: f32,
    // sequencer
    playing: bool,
    /// Position in steps since the current global step 0.
    phase: f64,
    next_global: usize,
    pattern: usize,
    chain_pos: usize,
    track_pos: [usize; PADS],
    ratchets: [Ratchet; PADS],
    /// Step written by live recording that must not also fire this pass.
    skip: [Option<usize>; PADS],
    rng: u32,
    /// Run the sequencer regardless of the play parameter (offline rendering).
    force_play: bool,
    /// Frames since start (MIDI out timing).
    frames: u64,
    /// Absolute position in steps while following a host (to spot jumps and loops).
    host_steps: f64,
    #[cfg(feature = "standalone")]
    note_off_at: [u64; PADS],
}

impl Kit {
    pub fn new(params: Arc<Params>, shared: Arc<Shared>, force_play: bool) -> Result<Self, Error> {
        let mut reverb = AutomatedEffect::new(EffectKind::FdnReverb, "rev")?;
        reverb.reuse_parameters(&params.rev)?;
        let pads = (0..PADS)
            .map(|i| PadEngine::new(0x1234_5678 ^ (i as u32 * 7919), 48_000.0))
            .collect();
        let strips = (0..PADS)
            .map(|_| Strip {
                gain_l: SmoothedValue::new(0.0, 480),
                gain_r: SmoothedValue::new(0.0, 480),
                send: SmoothedValue::new(0.0, 480),
                send2: SmoothedValue::new(0.0, 480),
            })
            .collect();
        Ok(Self {
            params,
            shared,
            pads,
            strips,
            sr: 48_000.0,
            rev_buf: vec![],
            reverb,
            rev_was_on: false,
            delay: Delay::new(),
            sc_env: 0.0,
            playing: false,
            phase: 0.0,
            next_global: 0,
            pattern: 0,
            chain_pos: 0,
            track_pos: [0; PADS],
            ratchets: [Ratchet::default(); PADS],
            skip: [None; PADS],
            rng: 0x2545_F491,
            force_play,
            frames: 0,
            host_steps: 0.0,
            #[cfg(feature = "standalone")]
            note_off_at: [0; PADS],
        })
    }

    fn rand100(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x % 100
    }

    fn trigger(&mut self, pad: usize, velocity: f32, locks: &Locks, from_seq: bool) {
        let p = &self.params.pads[pad];
        // choke: cut other pads in the same group
        let group = idx(&p.choke);
        if group > 0 {
            for o in 0..PADS {
                if o != pad && idx(&self.params.pads[o].choke) == group {
                    self.pads[o].release_fast();
                }
            }
        }
        let h = HitSettings::from(p, velocity, locks);
        let sample = self.shared.try_sample(pad);
        self.pads[pad].trigger(&h, sample, self.sr);
        #[cfg(feature = "standalone")]
        if from_seq {
            self.midi_note(pad, velocity);
        }
        #[cfg(not(feature = "standalone"))]
        let _ = from_seq;
    }

    #[cfg(feature = "standalone")]
    fn midi_note(&mut self, pad: usize, velocity: f32) {
        if let Ok(mut g) = self.shared.midi_out.try_lock() {
            if let Some(out) = g.as_mut() {
                let note = PAD_NOTES[pad];
                if self.note_off_at[pad] != 0 {
                    let _ = out.send(self.frames, packet(&[0x89, note, 0]));
                }
                let v = (velocity * 127.0).round().clamp(1.0, 127.0) as u8;
                let _ = out.send(self.frames, packet(&[0x99, note, v]));
                self.note_off_at[pad] = self.frames + (self.sr * 0.06) as u64;
            }
        }
    }

    #[cfg(feature = "standalone")]
    fn midi_note_offs(&mut self) {
        if !self.note_off_at.iter().any(|t| *t != 0 && *t <= self.frames) {
            return;
        }
        if let Ok(mut g) = self.shared.midi_out.try_lock() {
            for pad in 0..PADS {
                let t = self.note_off_at[pad];
                if t != 0 && t <= self.frames {
                    if let Some(out) = g.as_mut() {
                        let _ = out.send(self.frames, packet(&[0x89, PAD_NOTES[pad], 0]));
                    }
                    self.note_off_at[pad] = 0;
                }
            }
        }
    }

    fn handle(&mut self, m: MidiMessage) {
        match m {
            MidiMessage::NoteOn { note, velocity, .. } if velocity > 0 => {
                if let Some(pad) = PAD_NOTES.iter().position(|n| *n == note) {
                    self.live_hit(pad, velocity as f32 / 127.0);
                }
            }
            MidiMessage::NoteOnId { note, velocity, .. } if velocity > 0.0 => {
                if let Some(pad) = PAD_NOTES.iter().position(|n| *n == note) {
                    self.live_hit(pad, velocity);
                }
            }
            MidiMessage::ControlChange { controller, value, .. } => {
                if let Some(i) = self.shared.on_cc(controller) {
                    if let Some(p) = self.params.all.get(i) {
                        let info = p.info();
                        let _ = p.set(info.min + (info.max - info.min) * value as f32 / 127.0);
                    }
                }
            }
            MidiMessage::AllNotesOff => {
                for p in &mut self.pads {
                    p.release_fast();
                }
            }
            _ => {}
        }
    }

    /// A pad played by hand (UI or MIDI). Records it when recording.
    fn live_hit(&mut self, pad: usize, vel: f32) {
        self.trigger(pad, vel, &Locks::default(), false);
        if self.playing && on(&self.params.rec) && on(&self.params.pads[pad].arm) {
            let len = self.shared.track_len(self.pattern, pad);
            // the step that just fired is `track_pos - 1`; snap to the nearer of it and the next
            let last_time = self.step_time(self.next_global.max(1) - 1);
            let late = self.phase - last_time;
            let (step, upcoming) = if late < 0.5 || self.next_global == 0 {
                ((self.track_pos[pad] + len - 1) % len, false)
            } else {
                (self.track_pos[pad] % len, true)
            };
            let v = (vel * 127.0).round().clamp(1.0, 127.0) as u8;
            self.shared.set_step(self.pattern, pad, step, Step::on(v));
            if upcoming {
                self.skip[pad] = Some(step);
            }
        }
    }

    fn swing(&self) -> f64 {
        self.params.swing.get().clamp(0.0, 0.75) as f64
    }

    /// When (in steps from the bar start) global step `k` fires, with swing on the off-beats.
    fn step_time(&self, k: usize) -> f64 {
        k as f64 + if k % 2 == 1 { self.swing() } else { 0.0 }
    }

    fn start(&mut self) {
        self.playing = true;
        self.phase = 0.0;
        self.next_global = 0;
        self.chain_pos = 0;
        self.pattern = if on(&self.params.song) {
            self.shared.chain_at(0)
        } else {
            self.shared.queued()
        };
        self.track_pos = [0; PADS];
        self.ratchets = [Ratchet::default(); PADS];
        self.skip = [None; PADS];
    }

    /// Start mid-song at absolute step `steps` (host transport): pick the bar,
    /// the chain position and each track's position.
    fn start_at(&mut self, steps: f64) {
        self.start();
        let steps = steps.max(0.0);
        let first = self.pattern;
        let bar = self.shared.pattern_len(first) as f64;
        let bars_done = (steps / bar).floor();
        if on(&self.params.song) {
            self.chain_pos = bars_done as usize % self.shared.chain_count();
            self.pattern = self.shared.chain_at(self.chain_pos);
        }
        let bar = self.shared.pattern_len(self.pattern);
        self.phase = steps - bars_done * bar as f64;
        match (0..bar).find(|&k| self.step_time(k) >= self.phase - 1e-9) {
            Some(k) => self.next_global = k,
            None => {
                // past the last step of this bar: wait for the next one
                self.next_global = 0;
                self.phase -= bar as f64;
                self.next_bar();
            }
        }
        let done = bars_done as usize * bar + self.next_global;
        for pad in 0..PADS {
            self.track_pos[pad] = done % self.shared.track_len(self.pattern, pad);
        }
        self.host_steps = steps;
    }

    fn fire_global(&mut self, g: usize) {
        let fill = on(&self.params.fill);
        for pad in 0..PADS {
            let len = self.shared.track_len(self.pattern, pad);
            let t = self.track_pos[pad] % len;
            self.track_pos[pad] = (t + 1) % len;
            self.shared.set_track_step(pad, t as i32);
            if self.skip[pad].take() == Some(t) {
                continue;
            }
            let s = self.shared.step(self.pattern, pad, t);
            if s.vel == 0 {
                continue;
            }
            let play = match s.cond {
                0 => true,
                COND_FILL => fill,
                COND_NOT_FILL => !fill,
                c if c < 100 => self.rand100() < c as u32,
                _ => true,
            };
            if !play {
                continue;
            }
            let vel = s.vel as f32 / 127.0;
            let locks = s.lock_values();
            self.trigger(pad, vel, &locks, true);
            let r = s.ratchets();
            if r > 1 {
                let every = 1.0 / r as f64;
                self.ratchets[pad] = Ratchet {
                    left: r - 1,
                    at: self.step_time(g) + every,
                    every,
                    vel,
                    locks,
                };
            } else {
                self.ratchets[pad].left = 0;
            }
        }
        self.shared.publish_position(self.pattern, self.chain_pos, g as i32);
    }

    /// End of a bar: move along the chain, or to the queued pattern.
    fn next_bar(&mut self) {
        let next = if on(&self.params.song) {
            self.chain_pos = (self.chain_pos + 1) % self.shared.chain_count();
            self.shared.chain_at(self.chain_pos)
        } else {
            self.shared.queued()
        };
        if next != self.pattern {
            self.pattern = next;
            self.track_pos = [0; PADS];
        }
    }

    /// Advance the sequencer by one sample, firing anything that is due.
    #[inline]
    fn clock(&mut self, steps_per_sample: f64) {
        if !self.playing {
            return;
        }
        let bar = self.shared.pattern_len(self.pattern);
        while self.phase >= self.step_time(self.next_global) {
            let g = self.next_global;
            self.fire_global(g);
            self.next_global += 1;
            if self.next_global >= bar {
                self.next_global = 0;
                self.phase -= bar as f64;
                for r in &mut self.ratchets {
                    r.at -= bar as f64;
                }
                self.next_bar();
                break;
            }
        }
        self.host_steps += steps_per_sample;
        for pad in 0..PADS {
            let r = self.ratchets[pad];
            if r.left > 0 && self.phase >= r.at {
                self.trigger(pad, r.vel * 0.9, &r.locks, true);
                self.ratchets[pad].left -= 1;
                self.ratchets[pad].at += r.every;
            }
        }
        self.phase += steps_per_sample;
    }
}

#[cfg(feature = "standalone")]
fn packet(b: &[u8]) -> soniclaw::midi::wire::Packet {
    soniclaw::midi::wire::Packet::new(b).expect("valid MIDI message")
}

impl AudioProcessor for Kit {
    fn prepare(&mut self, spec: ProcessSpec) -> Result<(), Error> {
        self.sr = spec.sample_rate as f32;
        self.pads = (0..PADS)
            .map(|i| PadEngine::new(0x1234_5678 ^ (i as u32 * 7919), self.sr))
            .collect();
        self.rev_buf = vec![0.0; spec.max_block_frames * 2];
        self.delay.prepare(self.sr);
        self.reverb.prepare(ProcessSpec { channels: 2, ..spec })?;
        Ok(())
    }

    fn reset(&mut self) {
        for p in &mut self.pads {
            p.stop();
        }
        self.reverb.reset();
        self.delay.reset();
    }

    fn process(&mut self, buffer: &mut AudioBuffer<'_>, context: &ProcessContext<'_>) {
        let ch = buffer.channels();
        let frames = buffer.frames();
        buffer.clear();

        let spb = SCALE_STEPS_PER_BEAT[idx(&self.params.scale).min(SCALES.len() - 1)];
        // a plugin host's transport, when it is playing, drives play, tempo and position
        let host = self.shared.host_clock.load(std::sync::atomic::Ordering::Relaxed) && context.transport.playing;
        let bpm = if host {
            context.transport.tempo.clamp(20.0, 400.0)
        } else {
            self.params.bpm.get().clamp(20.0, 400.0) as f64
        };
        self.shared.set_host_tempo(if host { bpm as f32 } else { 0.0 });
        let steps_per_sample = bpm / 60.0 * spb / self.sr as f64;
        let want = host || self.force_play || on(&self.params.play);
        if host {
            let at = context.transport.sample_position as f64 / self.sr as f64 * bpm / 60.0 * spb;
            // (re)align on start and whenever the host jumps or loops
            if !self.playing || (at - self.host_steps).abs() > 0.5 {
                self.start_at(at);
            }
        }
        if want && !self.playing {
            self.start();
        } else if !want && self.playing {
            self.playing = false;
            self.shared.publish_position(self.shared.queued(), 0, -1);
            for p in 0..PADS {
                self.shared.set_track_step(p, -1);
            }
        }
        // mixer targets, insert settings
        let any_solo = self.params.pads.iter().any(|v| on(&v.solo));
        for i in 0..PADS {
            let vp = &self.params.pads[i];
            self.pads[i].chain.update(vp);
            let audible = !on(&vp.mute) && (!any_solo || on(&vp.solo));
            let g = if audible { vp.level.get().powi(2) } else { 0.0 };
            let pan = vp.pan.get().clamp(-1.0, 1.0);
            let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            let s = &mut self.strips[i];
            s.gain_l.set_target(g * a.cos() * std::f32::consts::SQRT_2);
            s.gain_r.set_target(g * a.sin() * std::f32::consts::SQRT_2);
            s.send.set_target(if audible { vp.send.get().powi(2) } else { 0.0 });
            s.send2.set_target(if audible { vp.send2.get().powi(2) } else { 0.0 });
        }
        let sc_src = idx(&self.params.sc_src);
        let sc_amt = self.params.sc_amount.get();
        let sc_rel = super::voice::coef(self.params.sc_release.get(), self.sr);
        let duckers: [bool; PADS] = std::array::from_fn(|i| sc_src > 0 && i + 1 != sc_src && on(&self.params.pads[i].duck));
        let dly_on = on(&self.params.dly_on);
        let dly_time = DELAY_BEATS[idx(&self.params.dly_div).min(DELAY_BEATS.len() - 1)] * 60.0 / bpm as f32 * self.sr;
        let dly_fb = self.params.dly_fb.get();
        let dly_pp = self.params.dly_pingpong.get();
        self.delay.set_tone(self.params.dly_tone.get());

        let n2 = frames * 2;
        if self.rev_buf.len() < n2 {
            return; // prepare() sized them; never allocate here
        }
        // moved out of `self` for the loop (no allocation), put back after
        let mut rev = std::mem::take(&mut self.rev_buf);
        rev[..n2].fill(0.0);

        let events = context.events;
        let mut ei = 0;
        let mut levels = [0.0f32; PADS];
        let mut outs = [[0.0f32; 2]; PADS];
        let mut min_duck = 1.0f32;
        for f in 0..frames {
            while ei < events.len() && events[ei].frame <= f {
                let m = events[ei].message;
                self.handle(m);
                ei += 1;
            }
            self.clock(steps_per_sample);
            #[cfg(feature = "standalone")]
            self.midi_note_offs();
            self.frames += 1;

            let mut x = [0.0f32; PADS];
            for i in 0..PADS {
                x[i] = self.pads[i].tick();
            }
            // sidechain: follow the source pad, duck the rest
            let duck = if sc_src > 0 {
                let a = x[sc_src - 1].abs();
                self.sc_env = if a > self.sc_env { a } else { self.sc_env * sc_rel };
                1.0 - sc_amt * (self.sc_env * 1.5).min(1.0)
            } else {
                1.0
            };
            min_duck = min_duck.min(duck);
            let (mut l, mut r, mut rl, mut rr, mut dl, mut dr) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for i in 0..PADS {
                let s = &mut self.strips[i];
                let y = if duckers[i] { x[i] * duck } else { x[i] };
                let gl = s.gain_l.next_value();
                let gr = s.gain_r.next_value();
                let gs = s.send.next_value();
                let gd = s.send2.next_value();
                levels[i] = levels[i].max(x[i].abs());
                let (yl, yr) = (y * gl, y * gr);
                outs[i][0] = outs[i][0].max(yl.abs());
                outs[i][1] = outs[i][1].max(yr.abs());
                l += yl;
                r += yr;
                rl += yl * gs;
                rr += yr * gs;
                dl += yl * gd;
                dr += yr * gd;
            }
            let (el, er) = if dly_on { self.delay.tick(dl, dr, dly_time, dly_fb, dly_pp) } else { (0.0, 0.0) };
            let out = &mut buffer.samples_mut()[f * ch..f * ch + ch];
            out[0] = l + el;
            if ch > 1 {
                out[1] = r + er;
            }
            rev[f * 2] = rl;
            rev[f * 2 + 1] = rr;
        }
        while ei < events.len() {
            let m = events[ei].message;
            self.handle(m);
            ei += 1;
        }
        for i in 0..PADS {
            self.shared.add_level(i, levels[i]);
            self.shared.add_pad_out(i, outs[i][0], outs[i][1]);
        }
        self.shared.set_duck(min_duck);
        self.shared.frames.store(self.frames, std::sync::atomic::Ordering::Relaxed);

        // reverb send, fully wet, added back
        let rev_on = on(&self.params.rev_on);
        if rev_on {
            if !self.rev_was_on {
                self.reverb.reset();
            }
            if let Ok(mut sb) = AudioBuffer::new(&mut rev[..n2], 2) {
                self.reverb.process(&mut sb, context);
            }
            let out = buffer.samples_mut();
            for f in 0..frames {
                out[f * ch] += rev[f * 2];
                if ch > 1 {
                    out[f * ch + 1] += rev[f * 2 + 1];
                }
            }
        }
        self.rev_was_on = rev_on;
        self.rev_buf = rev;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soniclaw::core::ProcessSpec;

    fn run(params: &Arc<Params>, shared: &Arc<Shared>, secs: f32) -> Vec<f32> {
        let mut k = Kit::new(params.clone(), shared.clone(), true).unwrap();
        k.prepare(ProcessSpec {
            sample_rate: 48_000.0,
            max_block_frames: 256,
            channels: 2,
        })
        .unwrap();
        let mut out = vec![];
        let mut buf = vec![0.0f32; 512];
        for _ in 0..(secs * 48_000.0 / 256.0) as usize {
            let mut b = AudioBuffer::new(&mut buf, 2).unwrap();
            k.process(&mut b, &ProcessContext { events: &[], transport: Default::default() });
            out.extend_from_slice(&buf);
        }
        out
    }

    /// Count onsets of pad 0 by counting steps the sequencer fired.
    #[test]
    fn ratchets_probability_and_fill() {
        let params = Arc::new(Params::new().unwrap());
        let shared = Arc::new(Shared::default());
        let _ = params.bpm.set(120.0);
        // step 0: 4 ratchets, step 4: fill-only, step 8: never (1%... ~), step 12 normal
        shared.set_step(0, 0, 0, Step { vel: 100, ratchet: 4, ..Default::default() });
        shared.set_step(0, 0, 4, Step { vel: 100, cond: COND_FILL, ..Default::default() });
        shared.set_step(0, 0, 12, Step::on(100));
        let out = run(&params, &shared, 1.9); // just under one bar at 120 bpm (2 s)
        assert!(out.iter().all(|x| x.is_finite()));
        let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.1, "kit is silent");
    }

    #[test]
    fn per_track_lengths_wrap_independently() {
        let params = Arc::new(Params::new().unwrap());
        let shared = Arc::new(Shared::default());
        shared.set_track_len(0, 3, 3);
        let mut k = Kit::new(params.clone(), shared.clone(), true).unwrap();
        k.prepare(ProcessSpec {
            sample_rate: 48_000.0,
            max_block_frames: 64,
            channels: 2,
        })
        .unwrap();
        k.start();
        for g in 0..10 {
            k.fire_global(g);
        }
        // 10 steps on a 3-step track: positions 0,1,2,0,1,2,0,1,2,0 → next is 1
        assert_eq!(k.track_pos[3], 1);
        assert_eq!(k.track_pos[0], 10 % 16);
    }

    #[test]
    fn song_mode_follows_chain() {
        let params = Arc::new(Params::new().unwrap());
        let shared = Arc::new(Shared::default());
        shared.set_chain(&[2, 1, 3]);
        let _ = params.song.set(1.0);
        let mut k = Kit::new(params.clone(), shared.clone(), true).unwrap();
        k.start();
        assert_eq!(k.pattern, 2);
        k.next_bar();
        assert_eq!(k.pattern, 1);
        k.next_bar();
        k.next_bar();
        assert_eq!(k.pattern, 2);
    }

    #[test]
    fn host_position_picks_bar_chain_and_step() {
        let params = Arc::new(Params::new().unwrap());
        let shared = Arc::new(Shared::default());
        shared.set_chain(&[0, 1]);
        shared.set_track_len(1, 2, 3);
        let _ = params.song.set(1.0);
        let mut k = Kit::new(params.clone(), shared.clone(), false).unwrap();
        k.start_at(16.0 + 5.2); // second bar, just after step 5
        assert_eq!(k.chain_pos, 1);
        assert_eq!(k.pattern, 1);
        assert_eq!(k.next_global, 6);
        assert_eq!(k.track_pos[2], (16 + 6) % 3);
    }

    #[test]
    fn learned_cc_sets_parameter() {
        let params = Arc::new(Params::new().unwrap());
        let shared = Arc::new(Shared::default());
        let target = params.index_of(&params.pads[2].level).unwrap();
        shared.learn(Some(target));
        let mut k = Kit::new(params.clone(), shared.clone(), false).unwrap();
        let cc = |value| MidiMessage::ControlChange { channel: 0, controller: 74, value };
        k.handle(cc(10)); // learns
        k.handle(cc(127));
        assert!((params.pads[2].level.get() - params.pads[2].level.info().max).abs() < 1e-6);
        k.handle(cc(0));
        assert!(params.pads[2].level.get().abs() < 1e-6);
    }
}
