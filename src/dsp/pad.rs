//! One pad's sound engine: up to two synthesized layers plus a sample layer per
//! hit, shaped by amp and pitch envelopes, then the pad's insert chain
//! (filter → bit-crush → distortion → EQ → transient shaper).
//!
//! Used by the live kit and by the offline renderer (previews, WAV export),
//! so what you hear is exactly what gets exported. Allocation-free.

use super::voice::{coef, DrumVoice, Settings, Svf};
use crate::params::*;
use std::f32::consts::PI;
use std::sync::Arc;

/// A loaded sample, mono, at its own rate.
pub struct Sample {
    pub name: String,
    pub path: String,
    pub data: Vec<f32>,
    pub sr: f32,
}

impl Sample {
    /// Load a WAV file (any channel count; mixed to mono, peak-normalised).
    pub fn load(path: &std::path::Path) -> Result<Self, Box<dyn std::error::Error>> {
        let f = soniclaw::io::read_wav(path)?;
        let ch = f.channels.max(1) as usize;
        let mut data: Vec<f32> = f.samples.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
        let peak = data.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        if peak > 1e-6 {
            data.iter_mut().for_each(|x| *x *= 0.95 / peak);
        }
        if data.is_empty() {
            return Err("the file has no audio".into());
        }
        Ok(Self {
            name: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            path: path.to_string_lossy().into_owned(),
            data,
            sr: f.sample_rate as f32,
        })
    }
}

/// Per-step parameter locks, each normalised 0..1 (`None` = use the pad's value).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Locks(pub [Option<f32>; 4]);

pub const LOCK_NAMES: [&str; 4] = ["PITCH", "DECAY", "CUTOFF", "LEVEL"];

impl Locks {
    /// Semitone offset.
    pub fn pitch(v: f32) -> f32 {
        (v - 0.5) * 48.0
    }
    /// Decay multiplier.
    pub fn decay(v: f32) -> f32 {
        4f32.powf((v - 0.5) * 2.0)
    }
    /// Low-pass cutoff in Hz.
    pub fn cutoff(v: f32) -> f32 {
        40.0 * 500f32.powf(v)
    }
    /// Velocity multiplier.
    pub fn level(v: f32) -> f32 {
        v * 1.25
    }
    pub fn describe(i: usize, v: f32) -> String {
        match i {
            0 => format!("{:+.0}", Self::pitch(v)),
            1 => format!("×{:.1}", Self::decay(v)),
            2 => {
                let f = Self::cutoff(v);
                if f >= 1000.0 {
                    format!("{:.1}k", f / 1000.0)
                } else {
                    format!("{f:.0}")
                }
            }
            _ => format!("{:.0}%", Self::level(v) * 100.0),
        }
    }
}

/// Attack → decay to sustain → release, triggered (no note-off: release starts
/// as soon as the decay stage ends).
#[derive(Clone, Copy, Default)]
pub struct Env {
    a_inc: f32,
    d_c: f32,
    d_n: u32,
    s: f32,
    r_c: f32,
    stage: u8,
    n: u32,
    pub v: f32,
}

impl Env {
    pub fn start(&mut self, a: f32, d: f32, s: f32, r: f32, sr: f32) {
        self.a_inc = if a > 1e-4 { 1.0 / (a * sr) } else { 2.0 };
        self.d_c = coef(d * 0.5, sr);
        self.d_n = (d * sr) as u32;
        self.s = s.clamp(0.0, 1.0);
        self.r_c = coef(r, sr);
        self.stage = 0;
        self.n = 0;
        self.v = 0.0;
    }
    #[inline]
    pub fn tick(&mut self) -> f32 {
        match self.stage {
            0 => {
                self.v += self.a_inc;
                if self.v >= 1.0 {
                    self.v = 1.0;
                    self.stage = 1;
                }
            }
            1 => {
                self.v = self.s + (self.v - self.s) * self.d_c;
                self.n += 1;
                if self.n >= self.d_n {
                    self.stage = 2;
                }
            }
            _ => self.v *= self.r_c,
        }
        self.v
    }
    pub fn done(&self) -> bool {
        self.stage == 2 && self.v < 1e-4
    }
}

/// Everything a hit needs, read from the parameters at trigger time.
#[derive(Clone, Copy)]
pub struct HitSettings {
    pub layers: [Settings; 2],
    pub layer_level: [f32; 2],
    pub smp_level: f32,
    pub smp_semis: f32,
    pub env_on: bool,
    pub env: [f32; 4],
    pub pitch_amt: f32,
    pub penv: [f32; 4],
    pub vel: f32,
    pub hp: f32,
    pub lp: f32,
    pub res: f32,
}

impl HitSettings {
    pub fn from(p: &PadParams, vel: f32, locks: &Locks) -> Self {
        let vel_tone = p.vel_tone.get();
        let bright = (vel.min(1.0) - 1.0) * vel_tone; // 0 at full velocity, negative when soft
        let mut layers = [Settings::from(&p.layers[0]), Settings::from(&p.layers[1])];
        let semis = locks.0[0].map(Locks::pitch).unwrap_or(0.0);
        let dscale = locks.0[1].map(Locks::decay).unwrap_or(1.0);
        for l in &mut layers {
            l.tone = (l.tone + bright * 0.6).clamp(0.0, 1.0);
            l.tune += semis;
            l.decay = (l.decay * dscale).clamp(0.01, 8.0);
        }
        let mut lp = locks.0[2].map(Locks::cutoff).unwrap_or(p.lp.get());
        lp *= 2f32.powf(bright * 5.0);
        let vel = (vel * locks.0[3].map(Locks::level).unwrap_or(1.0)).clamp(0.0, 1.25);
        Self {
            layers,
            layer_level: [p.layers[0].level.get(), p.layers[1].level.get()],
            smp_level: p.smp_level.get(),
            smp_semis: p.smp_tune.get() + semis,
            env_on: on(&p.env_on),
            env: [p.env.a.get(), p.env.d.get() * dscale, p.env.s.get(), p.env.r.get() * dscale],
            pitch_amt: p.pitch_amt.get(),
            penv: [p.pitch.a.get(), p.pitch.d.get(), p.pitch.s.get(), p.pitch.r.get()],
            vel,
            hp: p.hp.get(),
            lp,
            res: p.res.get(),
        }
    }
}

/// One hit: two synthesis layers, the sample, and the envelopes.
pub struct Hit {
    layers: [DrumVoice; 2],
    lvl: [f32; 2],
    smp: Option<Arc<Sample>>,
    smp_pos: f64,
    smp_inc: f64,
    smp_lvl: f32,
    env: Env,
    env_on: bool,
    penv: Env,
    pamt: f32,
    vel: f32,
    pub active: bool,
    fade: f32,
    fading: bool,
    fade_c: f32,
}

impl Hit {
    pub fn new(seed: u32) -> Self {
        Self {
            layers: [DrumVoice::new(seed), DrumVoice::new(seed.wrapping_mul(2_654_435_761).max(1))],
            lvl: [1.0, 0.0],
            smp: None,
            smp_pos: 0.0,
            smp_inc: 1.0,
            smp_lvl: 0.0,
            env: Env::default(),
            env_on: false,
            penv: Env::default(),
            pamt: 0.0,
            vel: 0.0,
            active: false,
            fade: 1.0,
            fading: false,
            fade_c: 1.0,
        }
    }

    pub fn trigger(&mut self, h: &HitSettings, sample: Option<Arc<Sample>>, sr: f32) {
        for (i, l) in self.layers.iter_mut().enumerate() {
            if h.layer_level[i] > 0.0 {
                l.trigger(h.layers[i], 1.0, sr);
            } else {
                l.active = false;
            }
        }
        self.lvl = h.layer_level;
        self.smp_lvl = if sample.is_some() { h.smp_level } else { 0.0 };
        if let Some(s) = &sample {
            self.smp_inc = (s.sr / sr) as f64 * 2f64.powf(h.smp_semis as f64 / 12.0);
        }
        self.smp = sample;
        self.smp_pos = 0.0;
        self.env_on = h.env_on;
        let [a, d, s, r] = h.env;
        self.env.start(a, d, s, r, sr);
        let [a, d, s, r] = h.penv;
        self.penv.start(a, d, s, r, sr);
        self.pamt = h.pitch_amt;
        self.vel = h.vel;
        self.active = true;
        self.fade = 1.0;
        self.fading = false;
        self.fade_c = coef(0.012, sr);
    }

    pub fn release_fast(&mut self) {
        if self.active {
            self.fading = true;
        }
    }

    pub fn stop(&mut self) {
        self.active = false;
        for l in &mut self.layers {
            l.active = false;
        }
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let pm = if self.pamt != 0.0 {
            let e = self.penv.tick();
            2f32.powf(self.pamt * e / 12.0)
        } else {
            1.0
        };
        let mut x = 0.0;
        for i in 0..2 {
            if self.layers[i].active {
                x += self.layers[i].tick(pm) * self.lvl[i];
            }
        }
        let mut smp_alive = false;
        if self.smp_lvl > 0.0 {
            if let Some(s) = &self.smp {
                let i = self.smp_pos as usize;
                if i + 1 < s.data.len() {
                    let f = (self.smp_pos - i as f64) as f32;
                    x += (s.data[i] + (s.data[i + 1] - s.data[i]) * f) * self.smp_lvl;
                    self.smp_pos += self.smp_inc * pm as f64;
                    smp_alive = true;
                }
            }
        }
        let mut alive = smp_alive || self.layers.iter().any(|l| l.active);
        if self.env_on {
            x *= self.env.tick();
            if self.env.done() {
                alive = false;
            }
        }
        if self.fading {
            self.fade *= self.fade_c;
            if self.fade < 1e-4 {
                alive = false;
            }
        }
        if !alive {
            self.stop();
        }
        x * self.vel * self.fade
    }
}

/// RBJ biquad (transposed direct form II).
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn set(&mut self, kind: u8, f: f32, gain_db: f32, q: f32, sr: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = 2.0 * PI * f.clamp(10.0, sr * 0.45) / sr;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            0 => {
                // low shelf
                let sq = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cs + sq),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                    a * ((a + 1.0) - (a - 1.0) * cs - sq),
                    (a + 1.0) + (a - 1.0) * cs + sq,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                    (a + 1.0) + (a - 1.0) * cs - sq,
                )
            }
            1 => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
            _ => {
                // high shelf
                let sq = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cs + sq),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                    a * ((a + 1.0) + (a - 1.0) * cs - sq),
                    (a + 1.0) - (a - 1.0) * cs + sq,
                    2.0 * ((a - 1.0) - (a + 1.0) * cs),
                    (a + 1.0) - (a - 1.0) * cs - sq,
                )
            }
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Insert settings, refreshed once per block.
#[derive(Clone, Copy, PartialEq, Default)]
struct InsertSettings {
    bits: f32,
    ds: f32,
    dist: f32,
    dist_type: usize,
    eq: [f32; 4],
    ts: [f32; 2],
}

/// The pad's persistent processing chain.
pub struct PadChain {
    sr: f32,
    hp: Svf,
    lp: Svf,
    filter_on: (bool, bool),
    crush_hold: f32,
    crush_n: f32,
    ins: InsertSettings,
    eq: [Biquad; 3],
    eq_on: bool,
    ts_fast: f32,
    ts_slow: f32,
    ts_cf: [f32; 2],
    ts_cs: [f32; 2],
}

impl PadChain {
    pub fn new(sr: f32) -> Self {
        let mut c = Self {
            sr,
            hp: Svf::default(),
            lp: Svf::default(),
            filter_on: (false, false),
            crush_hold: 0.0,
            crush_n: 0.0,
            ins: InsertSettings {
                bits: 16.0,
                ds: 1.0,
                ..Default::default()
            },
            eq: [Biquad::default(); 3],
            eq_on: false,
            ts_fast: 0.0,
            ts_slow: 0.0,
            ts_cf: [0.0; 2],
            ts_cs: [0.0; 2],
        };
        c.ts_cf = [coef(0.002, sr), coef(0.08, sr)];
        c.ts_cs = [coef(0.03, sr), coef(0.12, sr)];
        c
    }

    /// New filter settings for a hit.
    pub fn set_filter(&mut self, h: &HitSettings) {
        let q = 0.5 + h.res * h.res * 9.0;
        self.filter_on = (h.hp > 21.0, h.lp < 19_500.0);
        if self.filter_on.0 {
            self.hp.set(h.hp, q, self.sr);
        }
        if self.filter_on.1 {
            self.lp.set(h.lp, q, self.sr);
        }
    }

    /// Read the insert parameters (call once per block).
    pub fn update(&mut self, p: &PadParams) {
        let s = InsertSettings {
            bits: p.bits.get(),
            ds: p.downsample.get(),
            dist: p.dist.get(),
            dist_type: idx(&p.dist_type),
            eq: [p.eq_low.get(), p.eq_mid.get(), p.eq_mid_f.get(), p.eq_high.get()],
            ts: [p.ts_attack.get(), p.ts_sustain.get()],
        };
        if s.eq != self.ins.eq {
            self.eq[0].set(0, 110.0, s.eq[0], 0.7, self.sr);
            self.eq[1].set(1, s.eq[2], s.eq[1], 0.9, self.sr);
            self.eq[2].set(2, 6000.0, s.eq[3], 0.7, self.sr);
            self.eq_on = s.eq[0].abs() > 0.05 || s.eq[1].abs() > 0.05 || s.eq[3].abs() > 0.05;
        }
        self.ins = s;
    }

    #[inline]
    pub fn tick(&mut self, mut x: f32) -> f32 {
        if self.filter_on.0 {
            x = self.hp.tick(x).2;
        }
        if self.filter_on.1 {
            x = self.lp.tick(x).0;
        }
        let s = self.ins;
        if s.ds > 1.01 {
            self.crush_n += 1.0;
            if self.crush_n >= s.ds {
                self.crush_n -= s.ds;
                self.crush_hold = x;
            }
            x = self.crush_hold;
        }
        if s.bits < 15.9 {
            let q = 2f32.powf(s.bits - 1.0);
            x = (x * q).round() / q;
        }
        if s.dist > 0.001 {
            let g = 1.0 + s.dist * 14.0;
            let y = x * g;
            x = match s.dist_type {
                0 => y.tanh() / g.tanh().max(0.5),
                1 => y.clamp(-1.0, 1.0) / (1.0 + s.dist),
                _ => (y * 0.5 * PI).sin() * (1.0 - s.dist * 0.3),
            };
        }
        if self.eq_on {
            for b in &mut self.eq {
                x = b.tick(x);
            }
        }
        if s.ts[0].abs() > 0.01 || s.ts[1].abs() > 0.01 {
            let a = x.abs();
            let follow = |e: &mut f32, c: [f32; 2]| {
                let k = if a > *e { c[0] } else { c[1] };
                *e = a + (*e - a) * k;
            };
            follow(&mut self.ts_fast, self.ts_cf);
            follow(&mut self.ts_slow, self.ts_cs);
            let att = ((self.ts_fast - self.ts_slow).max(0.0) / (self.ts_fast + 1e-5)).min(1.0);
            let sus = ((self.ts_slow - self.ts_fast).max(0.0) / (self.ts_slow + 1e-5)).min(1.0);
            let g = (1.0 + s.ts[0] * 2.0 * att).clamp(0.1, 3.0) * (1.0 + s.ts[1] * 1.5 * sus).clamp(0.1, 2.5);
            x *= g;
        }
        x
    }
}

/// A pad: two alternating hits (so a re-trigger fades the old one out) and the chain.
pub struct PadEngine {
    pub hits: [Hit; 2],
    next: usize,
    pub chain: PadChain,
}

impl PadEngine {
    pub fn new(seed: u32, sr: f32) -> Self {
        Self {
            hits: [Hit::new(seed), Hit::new(seed ^ 0x5bd1_e995)],
            next: 0,
            chain: PadChain::new(sr),
        }
    }

    pub fn trigger(&mut self, h: &HitSettings, sample: Option<Arc<Sample>>, sr: f32) {
        let cur = 1 - self.next;
        self.hits[cur].release_fast();
        self.hits[self.next].trigger(h, sample, sr);
        self.chain.set_filter(h);
        self.next = cur;
    }

    pub fn release_fast(&mut self) {
        for h in &mut self.hits {
            h.release_fast();
        }
    }

    pub fn stop(&mut self) {
        for h in &mut self.hits {
            h.stop();
        }
    }

    pub fn active(&self) -> bool {
        self.hits.iter().any(|h| h.active)
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        let x = self.hits[0].tick() + self.hits[1].tick();
        self.chain.tick(x)
    }
}

/// Render one hit of a pad offline, through its insert chain (no mixer).
pub fn render_pad_hit(p: &PadParams, sample: Option<Arc<Sample>>, vel: f32, sr: f32, max_secs: f32) -> Vec<f32> {
    let mut e = PadEngine::new(0x9E37_79B9, sr);
    e.chain.update(p);
    let h = HitSettings::from(p, vel, &Locks::default());
    e.trigger(&h, sample, sr);
    let max = (max_secs * sr) as usize;
    let mut out = Vec::with_capacity((sr * 0.5) as usize);
    let mut quiet = 0;
    while out.len() < max {
        let y = e.tick();
        out.push(y);
        // keep going briefly after the hit ends so filter/EQ tails are kept
        if !e.active() {
            quiet = if y.abs() < 1e-4 { quiet + 1 } else { 0 };
            if quiet > (0.01 * sr) as usize {
                break;
            }
        }
    }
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

    #[test]
    fn env_shapes_and_ends() {
        let mut e = Env::default();
        e.start(0.01, 0.05, 0.5, 0.1, 48_000.0);
        let mut peak = 0.0f32;
        let mut n = 0;
        while !e.done() && n < 48_000 {
            peak = peak.max(e.tick());
            n += 1;
        }
        assert!((peak - 1.0).abs() < 1e-3);
        assert!(n > 48_000 / 100 && n < 48_000 / 2, "{n}");
    }

    #[test]
    fn layered_shaped_pad_is_bounded_and_finishes() {
        let p = Params::new().unwrap();
        let pad = &p.pads[0];
        let _ = pad.layers[1].level.set(0.7);
        let _ = pad.env_on.set(1.0);
        let _ = pad.pitch_amt.set(12.0);
        let _ = pad.lp.set(3000.0);
        let _ = pad.res.set(0.6);
        let _ = pad.bits.set(6.0);
        let _ = pad.downsample.set(4.0);
        let _ = pad.dist.set(0.6);
        let _ = pad.eq_low.set(6.0);
        let _ = pad.ts_attack.set(1.0);
        for t in 0..3 {
            let _ = pad.dist_type.set(t as f32);
            let out = render_pad_hit(pad, None, 1.0, 48_000.0, 6.0);
            let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(out.iter().all(|x| x.is_finite()));
            assert!(peak > 0.05 && peak < 4.0, "peak {peak}");
            assert!(out.len() < 48_000 * 6);
        }
    }

    #[test]
    fn sample_layer_plays_and_follows_tune() {
        let p = Params::new().unwrap();
        let pad = &p.pads[1];
        let _ = pad.layers[0].level.set(0.0);
        let smp = Arc::new(Sample {
            name: "t".into(),
            path: String::new(),
            data: (0..4800).map(|i| (i as f32 * 0.05).sin()).collect(),
            sr: 48_000.0,
        });
        let a = render_pad_hit(pad, Some(smp.clone()), 1.0, 48_000.0, 2.0);
        let _ = pad.smp_tune.set(12.0);
        let b = render_pad_hit(pad, Some(smp), 1.0, 48_000.0, 2.0);
        assert!(a.len() > 4000 && b.len() < a.len() * 6 / 10, "{} {}", a.len(), b.len());
    }
}
