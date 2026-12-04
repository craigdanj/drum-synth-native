//! One synthesized drum hit.
//!
//! A [`DrumVoice`] is started with a [`Settings`] snapshot of its pad's
//! parameters and then produces mono samples until it has decayed away. All
//! state is plain numbers: no allocation, safe on the audio thread.

use crate::params::*;
use std::f32::consts::{PI, TAU};

/// The pad's synthesis macros at the moment of the hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub model: usize,
    pub tune: f32,
    pub decay: f32,
    pub p1: f32,
    pub p2: f32,
    pub tone: f32,
    pub noise: f32,
    pub snap: f32,
    pub drive: f32,
}

impl Settings {
    pub fn from(v: &LayerParams) -> Self {
        Self {
            model: idx(&v.model).min(MODELS.len() - 1),
            tune: v.tune.get(),
            decay: v.decay.get(),
            p1: v.p1.get(),
            p2: v.p2.get(),
            tone: v.tone.get(),
            noise: v.noise.get(),
            snap: v.snap.get(),
            drive: v.drive.get(),
        }
    }
}

/// Topology-preserving state-variable filter (Zavalishin), returns (lp, bp, hp).
#[derive(Clone, Copy, Default)]
pub(crate) struct Svf {
    ic1: f32,
    ic2: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
}

impl Svf {
    pub(crate) fn set(&mut self, fc: f32, q: f32, sr: f32) {
        let g = (PI * fc.clamp(10.0, sr * 0.45) / sr).tan();
        self.k = 1.0 / q.max(0.05);
        self.a1 = 1.0 / (1.0 + g * (g + self.k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }
    #[inline]
    pub(crate) fn tick(&mut self, x: f32) -> (f32, f32, f32) {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, x - self.k * v1 - v2)
    }
    /// Band-pass with unity gain at the centre frequency, whatever the Q.
    #[inline]
    fn bp(&mut self, x: f32) -> f32 {
        let k = self.k;
        self.tick(x).1 * k
    }
}

/// Coefficient for an exponential decay that falls 60 dB in `secs`.
#[inline]
pub(crate) fn coef(secs: f32, sr: f32) -> f32 {
    (-6.907_755 / (secs.max(1e-4) * sr)).exp()
}

/// Map 0..1 onto `lo..hi` exponentially.
#[inline]
pub(crate) fn expmap(x: f32, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(x.clamp(0.0, 1.0))
}

/// Ratios of the six square oscillators in a classic analogue hi-hat/cymbal.
const METAL: [f32; 6] = [1.0, 1.4826, 1.8006, 2.5454, 2.6316, 3.8968];

pub struct DrumVoice {
    s: Settings,
    sr: f32,
    pub active: bool,
    vel: f32,
    t: u32,
    rng: u32,
    // envelopes
    amp: f32,
    amp_c: f32,
    body: f32,
    body_c: f32,
    pitch: f32,
    pitch_c: f32,
    click: f32,
    click_c: f32,
    aux: f32,
    aux_c: f32,
    /// Fast fade used when the voice is re-triggered or choked.
    fade: f32,
    fading: bool,
    fade_c: f32,
    // oscillators and filters
    ph: [f32; 6],
    f0: f32,
    f1: Svf,
    f2: Svf,
    f3: Svf,
    // clap
    burst_len: u32,
    bursts: u32,
    drive_g: f32,
    drive_norm: f32,
}

impl DrumVoice {
    pub fn new(seed: u32) -> Self {
        Self {
            s: Settings {
                model: 0,
                tune: 0.0,
                decay: 0.3,
                p1: 0.5,
                p2: 0.5,
                tone: 0.5,
                noise: 0.0,
                snap: 0.0,
                drive: 0.0,
            },
            sr: 48_000.0,
            active: false,
            vel: 0.0,
            t: 0,
            rng: seed.max(1),
            amp: 0.0,
            amp_c: 0.0,
            body: 0.0,
            body_c: 0.0,
            pitch: 0.0,
            pitch_c: 0.0,
            click: 0.0,
            click_c: 0.0,
            aux: 0.0,
            aux_c: 0.0,
            fade: 1.0,
            fading: false,
            fade_c: 0.0,
            ph: [0.0; 6],
            f0: 100.0,
            f1: Svf::default(),
            f2: Svf::default(),
            f3: Svf::default(),
            burst_len: 1,
            bursts: 1,
            drive_g: 1.0,
            drive_norm: 1.0,
        }
    }

    #[inline]
    fn noise(&mut self) -> f32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Start a hit.
    pub fn trigger(&mut self, s: Settings, velocity: f32, sr: f32) {
        self.s = s;
        self.sr = sr;
        self.active = true;
        self.vel = velocity.clamp(0.0, 1.0);
        self.t = 0;
        self.fade = 1.0;
        self.fading = false;
        self.fade_c = coef(0.012, sr);
        self.ph = [0.0; 6];
        self.f1 = Svf::default();
        self.f2 = Svf::default();
        self.f3 = Svf::default();
        let tune = 2f32.powf(s.tune / 12.0);
        self.amp = 1.0;
        self.amp_c = coef(s.decay, sr);
        self.pitch = 1.0;
        self.click = 1.0;
        self.aux = 1.0;
        self.drive_g = 1.0 + s.drive * 7.0;
        self.drive_norm = 1.0 / self.drive_g.tanh();
        // per-model set-up
        match s.model {
            M_KICK => {
                self.f0 = 48.0 * tune;
                self.pitch_c = coef(expmap(s.p2, 0.008, 0.4), sr);
                self.click_c = coef(0.006, sr);
                self.aux_c = coef(0.06 + s.decay * 0.1, sr);
                self.f1.set(4500.0, 0.7, sr); // click colour
                self.f2.set(1800.0, 0.6, sr); // noise lp
            }
            M_SNARE => {
                self.f0 = 185.0 * tune;
                self.pitch_c = coef(0.03, sr);
                self.body = 1.0;
                self.body_c = coef(s.decay * (0.08 + 0.6 * s.p2), sr);
                self.click_c = coef(0.012, sr);
                self.f1.set(expmap(s.tone, 900.0, 6000.0), 0.6, sr); // snares hp
                self.f2.set(expmap(s.tone, 4000.0, 16000.0), 0.6, sr); // snares lp
                self.f3.set(3200.0, 0.7, sr); // snap hp
            }
            M_CLAP => {
                self.f0 = 1.0;
                self.bursts = 1 + (s.p1 * 5.0).round() as u32;
                self.burst_len = (expmap(s.p2, 0.004, 0.022) * sr) as u32;
                self.click_c = coef(0.022, sr); // burst envelope
                self.f1.set(expmap(s.tone, 700.0, 3200.0) * tune, 1.6, sr);
                self.f2.set(5000.0, 0.7, sr); // air hp
            }
            M_HAT => {
                self.f0 = 320.0 * tune;
                self.click_c = coef(0.004, sr);
                let fc = expmap(s.tone, 4000.0, 14000.0);
                self.f1.set(fc, 0.6 + s.p1 * 5.0, sr); // band-pass
                self.f2.set(fc * 0.7, 0.7, sr); // high-pass
            }
            M_TOM => {
                self.f0 = 110.0 * tune;
                self.pitch_c = coef(expmap(s.p2, 0.02, 0.5), sr);
                self.click_c = coef(0.008, sr);
                self.aux_c = coef(0.08 + s.decay * 0.15, sr);
                self.f1.set(2200.0, 0.8, sr); // skin noise lp
                self.f2.set(3500.0, 0.7, sr); // stick hp
            }
            M_BELL => {
                self.f0 = 540.0 * tune;
                self.click_c = coef(0.006, sr);
                self.body = 1.0;
                self.body_c = coef(s.decay * 0.25, sr); // bright attack part
                self.f1.set(expmap(s.tone, 800.0, 6000.0), 0.8 + s.p2 * 10.0, sr);
                self.f2.set(5000.0, 0.7, sr);
            }
            M_RIM => {
                self.f0 = 1700.0 * tune;
                self.click_c = coef(0.0025, sr);
                self.body = 1.0;
                self.body_c = coef(s.decay * 0.6, sr);
                self.f1.set(expmap(s.tone, 900.0, 5000.0) * tune, 1.0 + s.p1 * 24.0, sr);
                self.f2.set(6000.0, 0.7, sr);
            }
            _ => {
                // FM
                self.f0 = 200.0 * tune;
                self.pitch_c = coef(0.02, sr);
                self.body = 1.0;
                self.body_c = coef(expmap(1.0 - s.tone, 0.01, 1.5), sr); // index decay
                self.f2.set(3000.0, 0.7, sr);
            }
        }
    }

    /// Fade out quickly (re-trigger or choke).
    pub fn release_fast(&mut self) {
        if self.active {
            self.fading = true;
        }
    }

    /// Next mono sample (already scaled by velocity).
    #[inline]
    /// `pm` multiplies every oscillator frequency (pitch envelope, locks).
    pub fn tick(&mut self, pm: f32) -> f32 {
        if !self.active {
            return 0.0;
        }
        let sr = self.sr;
        let f0 = self.f0 * pm;
        let s = self.s;
        // 0.3 ms attack ramp so nothing starts with a step
        let ramp = (self.t as f32 / (0.0003 * sr)).min(1.0);
        let x = match s.model {
            M_KICK => {
                let f = f0 * 2f32.powf(s.p1 * 48.0 * self.pitch / 12.0);
                self.ph[0] = (self.ph[0] + f / sr).fract();
                let sine = (TAU * self.ph[0]).sin();
                let k = 1.0 + s.tone * 5.0;
                let body = sine + s.tone * ((sine * k).tanh() / k.tanh() - sine);
                let n = self.noise();
                let click = self.f1.tick(n).1 * self.click * s.snap * 1.0
                    + if self.t < (0.0006 * sr) as u32 { s.snap * 0.4 } else { 0.0 };
                let nz = self.f2.tick(n).0 * self.aux * s.noise * 0.8;
                self.pitch *= self.pitch_c;
                self.click *= self.click_c;
                self.aux *= self.aux_c;
                (body * 0.95 + nz) * self.amp + click
            }
            M_SNARE => {
                let f = f0 * 2f32.powf(s.p1 * 24.0 * self.pitch / 12.0);
                self.ph[0] = (self.ph[0] + f / sr).fract();
                self.ph[1] = (self.ph[1] + f * 1.62 / sr).fract();
                let body = (0.65 * (TAU * self.ph[0]).sin() + 0.35 * (TAU * self.ph[1]).sin()) * self.body;
                let n = self.noise();
                let hp = self.f1.tick(n).2;
                let sn = self.f2.tick(hp).0;
                let snap = self.f3.tick(n).2 * self.click * s.snap;
                self.pitch *= self.pitch_c;
                self.body *= self.body_c;
                self.click *= self.click_c;
                (body * (1.0 - s.noise * 0.6) * 0.9 + sn * s.noise * 1.4 * self.amp + snap) * 0.8
            }
            M_CLAP => {
                let n = self.noise();
                let start_last = self.burst_len * (self.bursts - 1);
                let env = if self.t < start_last {
                    let k = self.t % self.burst_len;
                    let first = if self.t < self.burst_len { 0.6 + s.snap * 0.8 } else { 1.0 };
                    (-(k as f32) / (0.0025 * sr)).exp() * first
                } else {
                    self.amp
                };
                if self.t >= start_last {
                    self.amp *= self.amp_c;
                }
                let bp = self.f1.bp(n);
                let air = self.f2.tick(n).2 * s.noise * 0.6;
                (bp * 2.4 + air) * env
            }
            M_HAT => {
                let spread = 0.6 + s.p2 * 0.8;
                let mut m = 0.0;
                for (i, r) in METAL.iter().enumerate() {
                    let ratio = 1.0 + (r - 1.0) * spread;
                    self.ph[i] = (self.ph[i] + f0 * ratio / sr).fract();
                    m += if self.ph[i] < 0.5 { 1.0 } else { -1.0 };
                }
                let n = self.noise();
                let src = m / 6.0 * (1.0 - s.noise) + n * s.noise;
                let bp = self.f1.bp(src);
                let out = self.f2.tick(bp).2;
                let stick = n * self.click * s.snap * 0.5;
                self.click *= self.click_c;
                (out * 3.8 + stick) * self.amp
            }
            M_TOM => {
                let f = f0 * 2f32.powf(s.p1 * 24.0 * self.pitch / 12.0);
                self.ph[0] = (self.ph[0] + f / sr).fract();
                let sine = (TAU * self.ph[0]).sin();
                let k = 1.0 + s.tone * 4.0;
                let body = sine + s.tone * ((sine * k).tanh() / k.tanh() - sine);
                let n = self.noise();
                let skin = self.f1.tick(n).0 * self.aux * s.noise * 0.9;
                let stick = self.f2.tick(n).2 * self.click * s.snap;
                self.pitch *= self.pitch_c;
                self.aux *= self.aux_c;
                self.click *= self.click_c;
                (body * 0.9 + skin) * self.amp + stick
            }
            M_BELL => {
                let ratio = 1.2 + s.p1 * 0.8;
                self.ph[0] = (self.ph[0] + f0 / sr).fract();
                self.ph[1] = (self.ph[1] + f0 * ratio / sr).fract();
                let sq = |p: f32| if p < 0.5 { 1.0 } else { -1.0 };
                let n = self.noise();
                let src = (sq(self.ph[0]) + sq(self.ph[1])) * 0.5 * (1.0 - s.noise * 0.7) + n * s.noise * 0.7;
                let bp = self.f1.bp(src);
                let stick = self.f2.tick(n).2 * self.click * s.snap;
                self.click *= self.click_c;
                let env = self.amp * 0.6 + self.body * 0.4;
                self.body *= self.body_c;
                bp * 3.6 * env + stick
            }
            M_RIM => {
                self.ph[0] = (self.ph[0] + f0 / sr).fract();
                self.ph[1] = (self.ph[1] + f0 * 0.28 / sr).fract();
                let n = self.noise();
                let exc = if self.t < (0.0008 * sr) as u32 { 1.0 } else { 0.0 } + n * s.noise * 0.3;
                let ring = self.f1.tick(exc).1 * (0.65 + s.p1 * 0.2);
                let body = (TAU * self.ph[1]).sin() * s.p2 * self.body;
                let click = self.f2.tick(n).2 * self.click * s.snap;
                self.click *= self.click_c;
                self.body *= self.body_c;
                (ring + body * 0.8) * self.amp + click
            }
            _ => {
                // FM: sine carrier, sine modulator, decaying index, pitch sweep
                let f = f0 * 2f32.powf(s.snap * 36.0 * self.pitch / 12.0);
                let ratio = expmap(s.p2, 0.5, 8.0);
                self.ph[1] = (self.ph[1] + f * ratio / sr).fract();
                let index = s.p1 * 10.0 * self.body;
                self.ph[0] = (self.ph[0] + f / sr).fract();
                let y = (TAU * self.ph[0] + index * (TAU * self.ph[1]).sin()).sin();
                let w = self.noise();
                let n = self.f2.tick(w).2 * s.noise * 0.6;
                self.pitch *= self.pitch_c;
                self.body *= self.body_c;
                (y * 0.9 + n) * self.amp
            }
        };
        if s.model != M_CLAP {
            self.amp *= self.amp_c;
        }
        self.t = self.t.saturating_add(1);
        let mut y = x * ramp;
        if s.drive > 0.0 {
            y = (y * self.drive_g).tanh() * self.drive_norm;
        }
        if self.fading {
            self.fade *= self.fade_c;
        }
        // finished once everything has decayed (or the fade is done)
        let click = self.click * s.snap;
        let tail = match s.model {
            M_KICK | M_TOM => self.amp.max(click).max(self.aux * s.noise),
            M_SNARE | M_BELL => self.amp.max(self.body).max(click),
            M_RIM => self.amp.max(self.body * s.p2).max(click),
            M_HAT => self.amp.max(click),
            _ => self.amp, // clap, FM
        };
        let clap_busy = s.model == M_CLAP && self.t < self.burst_len * self.bursts;
        if (tail < 1e-4 && !clap_busy && self.t > 64) || self.fade < 1e-4 {
            self.active = false;
        }
        y * self.vel * self.fade
    }
}

/// Render one hit offline (for the waveform view and WAV export).
pub fn render_hit(s: Settings, velocity: f32, sr: f32, max_secs: f32) -> Vec<f32> {
    let mut v = DrumVoice::new(0x9E37_79B9);
    v.trigger(s, velocity, sr);
    let max = (max_secs * sr) as usize;
    let mut out = Vec::with_capacity((sr * 0.5) as usize);
    while v.active && out.len() < max {
        out.push(v.tick(1.0));
    }
    // short fade so a truncated tail never clicks
    let n = out.len().min(64);
    let len = out.len();
    for i in 0..n {
        out[len - n + i] *= 1.0 - i as f32 / n as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(model: usize) -> Settings {
        Settings {
            model,
            tune: 0.0,
            decay: 0.5,
            p1: 0.5,
            p2: 0.5,
            tone: 0.5,
            noise: 0.5,
            snap: 0.5,
            drive: 0.3,
        }
    }

    #[test]
    fn every_model_sounds_ends_and_stays_bounded() {
        for m in 0..MODELS.len() {
            let out = render_hit(settings(m), 1.0, 48_000.0, 6.0);
            let peak = out.iter().fold(0.0f32, |a, x| a.max(x.abs()));
            assert!(out.iter().all(|x| x.is_finite()), "{} produced NaN", MODELS[m]);
            assert!(peak > 0.05, "{} is silent (peak {peak})", MODELS[m]);
            assert!(peak < 2.5, "{} too loud (peak {peak})", MODELS[m]);
            assert!(out.len() < 48_000 * 6, "{} never finished", MODELS[m]);
        }
    }

    #[test]
    fn fast_release_finishes_quickly() {
        let mut v = DrumVoice::new(1);
        let mut s = settings(M_KICK);
        s.decay = 4.0;
        v.trigger(s, 1.0, 48_000.0);
        for _ in 0..100 {
            v.tick(1.0);
        }
        v.release_fast();
        let mut n = 0;
        while v.active && n < 48_000 {
            v.tick(1.0);
            n += 1;
        }
        assert!(n < 2_400, "fade took {n} samples");
    }
}
