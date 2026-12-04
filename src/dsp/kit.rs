//! The drum kit: eight pads of synthesized voices, a 16-step sequencer that
//! runs on the audio clock, the per-pad mixer and the reverb send.

use super::shared::Shared;
use super::voice::{DrumVoice, Settings};
use crate::params::*;
use soniclaw::core::{
    AudioBuffer, AudioProcessor, Error, MidiMessage, ProcessContext, ProcessSpec, SmoothedValue,
};
use soniclaw::dsp::{AutomatedEffect, EffectKind};
use std::sync::Arc;

/// Each pad has two voices so a re-trigger can fade the old hit out instead of cutting it.
struct Pad {
    voices: [DrumVoice; 2],
    next: usize,
    gain_l: SmoothedValue,
    gain_r: SmoothedValue,
    send: SmoothedValue,
}

pub struct Kit {
    params: Arc<Params>,
    shared: Arc<Shared>,
    pads: Vec<Pad>,
    sr: f32,
    send_buf: Vec<f32>,
    reverb: AutomatedEffect,
    rev_was_on: bool,
    // sequencer
    playing: bool,
    /// Position in steps since step 0 of the bar.
    phase: f64,
    next_step: usize,
    /// Run the sequencer regardless of the play parameter (offline rendering).
    force_play: bool,
}

impl Kit {
    pub fn new(params: Arc<Params>, shared: Arc<Shared>, force_play: bool) -> Result<Self, Error> {
        let mut reverb = AutomatedEffect::new(EffectKind::FdnReverb, "rev")?;
        reverb.reuse_parameters(&params.rev)?;
        let pads = (0..PADS)
            .map(|i| Pad {
                voices: [DrumVoice::new(0x1234_5678 ^ (i as u32 * 7919)), DrumVoice::new(0x8765_4321 ^ (i as u32 * 104_729))],
                next: 0,
                gain_l: SmoothedValue::new(0.0, 480),
                gain_r: SmoothedValue::new(0.0, 480),
                send: SmoothedValue::new(0.0, 480),
            })
            .collect();
        Ok(Self {
            params,
            shared,
            pads,
            sr: 48_000.0,
            send_buf: vec![],
            reverb,
            rev_was_on: false,
            playing: false,
            phase: 0.0,
            next_step: 0,
            force_play,
        })
    }

    fn trigger(&mut self, pad: usize, velocity: f32) {
        let settings = Settings::from(&self.params.voices[pad]);
        // choke: cut other pads in the same group
        let group = idx(&self.params.voices[pad].choke);
        if group > 0 {
            for (o, op) in self.pads.iter_mut().enumerate() {
                if o != pad && idx(&self.params.voices[o].choke) == group {
                    for v in &mut op.voices {
                        v.release_fast();
                    }
                }
            }
        }
        let p = &mut self.pads[pad];
        let cur = 1 - p.next;
        p.voices[cur].release_fast();
        p.voices[p.next].trigger(settings, velocity, self.sr);
        p.next = cur;
    }

    fn handle(&mut self, m: MidiMessage) {
        match m {
            MidiMessage::NoteOn { note, velocity, .. } if velocity > 0 => {
                if let Some(pad) = PAD_NOTES.iter().position(|n| *n == note) {
                    self.trigger(pad, velocity as f32 / 127.0);
                }
            }
            MidiMessage::NoteOnId { note, velocity, .. } if velocity > 0.0 => {
                if let Some(pad) = PAD_NOTES.iter().position(|n| *n == note) {
                    self.trigger(pad, velocity);
                }
            }
            MidiMessage::AllNotesOff => {
                for p in &mut self.pads {
                    for v in &mut p.voices {
                        v.release_fast();
                    }
                }
            }
            _ => {}
        }
    }

    /// When (in steps from the bar start) step `k` fires, with swing on the off-beats.
    fn step_time(&self, k: usize, swing: f64) -> f64 {
        k as f64 + if k % 2 == 1 { swing } else { 0.0 }
    }

    fn fire_step(&mut self, step: usize) {
        self.shared.set_playhead(step as i32);
        for pad in 0..PADS {
            let v = self.shared.step_vel(pad, step);
            if v > 0 {
                self.trigger(pad, v as f32 / 127.0);
            }
        }
    }

    /// Advance the sequencer by one sample, firing any step that is due.
    #[inline]
    fn clock(&mut self, steps_per_sample: f64, swing: f64) {
        if !self.playing {
            return;
        }
        while self.phase >= self.step_time(self.next_step, swing) {
            let s = self.next_step;
            self.fire_step(s);
            self.next_step += 1;
            if self.next_step >= STEPS {
                self.next_step = 0;
                self.phase -= STEPS as f64;
            }
        }
        self.phase += steps_per_sample;
    }
}

impl AudioProcessor for Kit {
    fn prepare(&mut self, spec: ProcessSpec) -> Result<(), Error> {
        self.sr = spec.sample_rate as f32;
        self.send_buf = vec![0.0; spec.max_block_frames * spec.channels.max(2)];
        self.reverb.prepare(ProcessSpec {
            channels: 2,
            ..spec
        })?;
        Ok(())
    }

    fn reset(&mut self) {
        for p in &mut self.pads {
            for v in &mut p.voices {
                v.active = false;
            }
        }
        self.reverb.reset();
    }

    fn process(&mut self, buffer: &mut AudioBuffer<'_>, context: &ProcessContext<'_>) {
        let ch = buffer.channels();
        let frames = buffer.frames();
        buffer.clear();

        // transport edge
        let want = self.force_play || on(&self.params.play);
        if want && !self.playing {
            self.playing = true;
            self.phase = 0.0;
            self.next_step = 0;
        } else if !want && self.playing {
            self.playing = false;
            self.shared.set_playhead(-1);
        }
        let bpm = self.params.bpm.get().clamp(20.0, 400.0) as f64;
        let steps_per_sample = bpm / 60.0 * 4.0 / self.sr as f64;
        let swing = self.params.swing.get().clamp(0.0, 0.75) as f64;

        // mixer targets
        let any_solo = self.params.voices.iter().any(|v| on(&v.solo));
        for (i, p) in self.pads.iter_mut().enumerate() {
            let vp = &self.params.voices[i];
            let audible = !on(&vp.mute) && (!any_solo || on(&vp.solo));
            let g = if audible { vp.level.get().powi(2) } else { 0.0 };
            let pan = vp.pan.get().clamp(-1.0, 1.0);
            let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            p.gain_l.set_target(g * a.cos() * std::f32::consts::SQRT_2);
            p.gain_r.set_target(g * a.sin() * std::f32::consts::SQRT_2);
            p.send.set_target(if audible { vp.send.get().powi(2) } else { 0.0 });
        }

        let send_len = frames * 2;
        if self.send_buf.len() < send_len {
            // prepare() sized it; never allocate here
            return;
        }
        // taken out of `self` for the loop (no allocation: the Vec is moved, then put back)
        let mut send = std::mem::take(&mut self.send_buf);
        send[..send_len].fill(0.0);

        let events = context.events;
        let mut ei = 0;
        let mut levels = [0.0f32; PADS];
        for f in 0..frames {
            while ei < events.len() && events[ei].frame <= f {
                let m = events[ei].message;
                self.handle(m);
                ei += 1;
            }
            self.clock(steps_per_sample, swing);
            let (mut l, mut r, mut sl, mut sr_) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for (i, p) in self.pads.iter_mut().enumerate() {
                let x = p.voices[0].tick() + p.voices[1].tick();
                let gl = p.gain_l.next_value();
                let gr = p.gain_r.next_value();
                let gs = p.send.next_value();
                levels[i] = levels[i].max(x.abs());
                l += x * gl;
                r += x * gr;
                sl += x * gl * gs;
                sr_ += x * gr * gs;
            }
            let out = &mut buffer.samples_mut()[f * ch..f * ch + ch];
            out[0] = l;
            if ch > 1 {
                out[1] = r;
            }
            send[f * 2] = sl;
            send[f * 2 + 1] = sr_;
        }
        while ei < events.len() {
            let m = events[ei].message;
            self.handle(m);
            ei += 1;
        }
        self.send_buf = send;
        for (i, l) in levels.iter().enumerate() {
            self.shared.add_level(i, *l);
        }

        // reverb send, fully wet, added back
        let rev_on = on(&self.params.rev_on);
        if rev_on {
            if !self.rev_was_on {
                self.reverb.reset();
            }
            if let Ok(mut sb) = AudioBuffer::new(&mut self.send_buf[..send_len], 2) {
                self.reverb.process(&mut sb, context);
            }
            let out = buffer.samples_mut();
            for f in 0..frames {
                out[f * ch] += self.send_buf[f * 2];
                if ch > 1 {
                    out[f * ch + 1] += self.send_buf[f * 2 + 1];
                }
            }
        }
        self.rev_was_on = rev_on;
    }
}
