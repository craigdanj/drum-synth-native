//! Every user-facing control is a Soniclaw [`Parameter`]: an atomic value the UI
//! writes and the audio thread reads, with no locks.
//!
//! A pad is two synthesis **layers** (each a model with eight macros), an
//! optional **sample** layer, pad-level **shaping** (amp and pitch envelopes,
//! filter, bit-crush, velocity response), **inserts** (EQ, transient shaper,
//! distortion) and its **mixer** channel.

use soniclaw::core::{Error, Parameter, ParameterInfo};
use soniclaw::dsp::{AutomatedEffect, EffectKind};
use std::sync::Arc;

pub type P = Arc<Parameter>;

pub const PADS: usize = 8;
/// Patterns A–D.
pub const PATTERNS: usize = 4;
/// Longest track, in steps.
pub const MAX_STEPS: usize = 32;
/// Steps shown at once in the sequencer.
pub const PAGE: usize = 16;
pub const CHAIN_MAX: usize = 16;

pub const MODELS: [&str; 8] = ["KICK", "SNARE", "CLAP", "HAT", "TOM", "BELL", "RIM", "FM"];
pub const M_KICK: usize = 0;
pub const M_SNARE: usize = 1;
pub const M_CLAP: usize = 2;
pub const M_HAT: usize = 3;
pub const M_TOM: usize = 4;
pub const M_BELL: usize = 5;
pub const M_RIM: usize = 6;
pub const M_FM: usize = 7;

/// Knob captions for `p1, p2, tone, noise, snap` per model.
pub const MODEL_LABELS: [[&str; 5]; 8] = [
    ["SWEEP", "SWP TIME", "SHAPE", "NOISE", "CLICK"],
    ["SWEEP", "BODY", "TONE", "SNARES", "SNAP"],
    ["BURSTS", "SPREAD", "TONE", "AIR", "SNAP"],
    ["RING", "SPREAD", "CUTOFF", "NOISE", "STICK"],
    ["SWEEP", "SWP TIME", "SHAPE", "SKIN", "STICK"],
    ["RATIO", "RING", "TONE", "NOISE", "STICK"],
    ["RING", "BODY", "TONE", "NOISE", "CLICK"],
    ["INDEX", "RATIO", "IDX DECAY", "NOISE", "SWEEP"],
];

/// MIDI note each pad answers to (General MIDI drum map).
pub const PAD_NOTES: [u8; PADS] = [36, 38, 39, 42, 46, 45, 50, 56];

pub const DIST_TYPES: [&str; 3] = ["SOFT", "HARD", "FOLD"];
pub const DELAY_DIVS: [&str; 8] = ["1/32", "1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4", "1/4D"];
/// Delay time per division, in beats.
pub const DELAY_BEATS: [f32; 8] = [0.125, 0.25, 0.375, 1.0 / 3.0, 0.5, 0.75, 1.0, 1.5];
pub const SCALES: [&str; 4] = ["1/16", "1/16T", "1/8", "1/32"];
pub const SCALE_STEPS_PER_BEAT: [f64; 4] = [4.0, 6.0, 2.0, 8.0];

pub const BUS_KINDS: [EffectKind; 2] = [EffectKind::Drive, EffectKind::Compressor];
pub const BUS_PREFIX: [&str; 2] = ["bus.drive", "bus.comp"];

/// One synthesis layer.
pub struct LayerParams {
    pub model: P,
    pub tune: P,
    pub decay: P,
    pub p1: P,
    pub p2: P,
    pub tone: P,
    pub noise: P,
    pub snap: P,
    pub drive: P,
    pub level: P,
}

impl LayerParams {
    /// The eight synthesis macros, in knob order.
    pub fn macros(&self) -> [&P; 8] {
        [
            &self.tune,
            &self.decay,
            &self.p1,
            &self.p2,
            &self.tone,
            &self.noise,
            &self.snap,
            &self.drive,
        ]
    }
}

/// Attack / decay / sustain / release, all in seconds except `s` (0..1).
pub struct EnvParams {
    pub a: P,
    pub d: P,
    pub s: P,
    pub r: P,
}

pub struct PadParams {
    pub layers: [LayerParams; 2],
    // --- sample layer
    pub smp_level: P,
    pub smp_tune: P,
    // --- shaping
    pub env_on: P,
    pub env: EnvParams,
    pub pitch_amt: P,
    pub pitch: EnvParams,
    pub hp: P,
    pub lp: P,
    pub res: P,
    pub bits: P,
    pub downsample: P,
    /// How much velocity brightens (as well as louder).
    pub vel_tone: P,
    // --- inserts
    pub eq_low: P,
    pub eq_mid: P,
    pub eq_mid_f: P,
    pub eq_high: P,
    pub ts_attack: P,
    pub ts_sustain: P,
    pub dist: P,
    pub dist_type: P,
    // --- mixer
    pub level: P,
    pub pan: P,
    pub send: P,
    pub send2: P,
    pub mute: P,
    pub solo: P,
    /// 0 = none; pads in the same group cut each other off (open/closed hat).
    pub choke: P,
    /// Record-armed for live recording.
    pub arm: P,
    /// Ducked by the sidechain source.
    pub duck: P,
}

impl PadParams {
    /// Parameters that make up the pad's *sound* (what a sound-library file holds).
    pub fn sound(&self) -> Vec<&P> {
        let mut v = vec![];
        for l in &self.layers {
            v.extend(l.macros());
            v.push(&l.model);
            v.push(&l.level);
        }
        v.extend([
            &self.smp_level,
            &self.smp_tune,
            &self.env_on,
            &self.env.a,
            &self.env.d,
            &self.env.s,
            &self.env.r,
            &self.pitch_amt,
            &self.pitch.a,
            &self.pitch.d,
            &self.pitch.s,
            &self.pitch.r,
            &self.hp,
            &self.lp,
            &self.res,
            &self.bits,
            &self.downsample,
            &self.vel_tone,
            &self.eq_low,
            &self.eq_mid,
            &self.eq_mid_f,
            &self.eq_high,
            &self.ts_attack,
            &self.ts_sustain,
            &self.dist,
            &self.dist_type,
        ]);
        v
    }
}

pub struct Params {
    pub pads: Vec<PadParams>,
    pub volume: P,
    pub bpm: P,
    pub swing: P,
    /// Sequencer running (0/1). Transport state: not saved in kits.
    pub play: P,
    /// Live recording armed. Not saved.
    pub rec: P,
    /// Fill held. Not saved.
    pub fill: P,
    /// Play the pattern chain instead of looping one pattern.
    pub song: P,
    /// Step length: index into [`SCALES`].
    pub scale: P,
    pub bus_on: [P; 2],
    /// Parameters owned by Soniclaw's `AutomatedEffect`s, one list per bus FX.
    pub bus: [Vec<P>; 2],
    pub rev_on: P,
    /// Reverb (send A) parameters; its `mix` is pinned to fully wet.
    pub rev: Vec<P>,
    // delay (send B)
    pub dly_on: P,
    pub dly_div: P,
    pub dly_fb: P,
    pub dly_tone: P,
    pub dly_pingpong: P,
    // sidechain
    /// 0 = off, 1..=8 = source pad.
    pub sc_src: P,
    pub sc_amount: P,
    pub sc_release: P,
    /// Every parameter that belongs in a kit file.
    pub all: Vec<P>,
}

fn mk(id: &str, name: &str, min: f32, max: f32, default: f32, unit: &str) -> Result<P, Error> {
    Ok(Arc::new(Parameter::new(ParameterInfo {
        id,
        name,
        min,
        max,
        default,
        unit,
    })?))
}

struct Reg<'a>(&'a mut Vec<P>);

impl Reg<'_> {
    fn p(&mut self, id: &str, name: &str, min: f32, max: f32, default: f32, unit: &str) -> Result<P, Error> {
        let p = mk(id, name, min, max, default, unit)?;
        self.0.push(p.clone());
        Ok(p)
    }
}

/// Default model per pad.
pub const DEFAULT_MODELS: [usize; PADS] = [M_KICK, M_SNARE, M_CLAP, M_HAT, M_HAT, M_TOM, M_TOM, M_BELL];

fn layer(r: &mut Reg, pad: usize, l: &str, model: usize, level: f32) -> Result<LayerParams, Error> {
    let k = |s: &str| format!("pad{}.{l}.{s}", pad + 1);
    Ok(LayerParams {
        model: r.p(&k("model"), "Model", 0.0, (MODELS.len() - 1) as f32, model as f32, "")?,
        tune: r.p(&k("tune"), "Tune", -24.0, 24.0, 0.0, "st")?,
        decay: r.p(&k("decay"), "Decay", 0.02, 4.0, 0.4, "s")?,
        p1: r.p(&k("p1"), "Macro A", 0.0, 1.0, 0.5, "")?,
        p2: r.p(&k("p2"), "Macro B", 0.0, 1.0, 0.5, "")?,
        tone: r.p(&k("tone"), "Tone", 0.0, 1.0, 0.5, "")?,
        noise: r.p(&k("noise"), "Noise", 0.0, 1.0, 0.3, "")?,
        snap: r.p(&k("snap"), "Snap", 0.0, 1.0, 0.4, "")?,
        drive: r.p(&k("drive"), "Drive", 0.0, 1.0, 0.0, "")?,
        level: r.p(&k("level"), "Layer level", 0.0, 1.0, level, "")?,
    })
}

#[allow(clippy::too_many_arguments)]
fn env(r: &mut Reg, pad: usize, e: &str, a: f32, d: f32, s: f32, rel: f32) -> Result<EnvParams, Error> {
    let k = |x: &str| format!("pad{}.{e}.{x}", pad + 1);
    Ok(EnvParams {
        a: r.p(&k("a"), "Attack", 0.0, 0.5, a, "s")?,
        d: r.p(&k("d"), "Decay", 0.001, 2.0, d, "s")?,
        s: r.p(&k("s"), "Sustain", 0.0, 1.0, s, "")?,
        r: r.p(&k("r"), "Release", 0.005, 6.0, rel, "s")?,
    })
}

impl Params {
    pub fn new() -> Result<Self, Error> {
        let mut all = vec![];
        let mut r = Reg(&mut all);
        let mut pads = Vec::with_capacity(PADS);
        for i in 0..PADS {
            let k = |s: &str| format!("pad{}.{s}", i + 1);
            let la = layer(&mut r, i, "a", DEFAULT_MODELS[i], 1.0)?;
            let lb = layer(&mut r, i, "b", if i == 0 { M_CLAP } else { M_KICK }, 0.0)?;
            let envp = env(&mut r, i, "env", 0.0, 0.08, 0.6, 0.6)?;
            let pitchp = env(&mut r, i, "penv", 0.0, 0.06, 0.0, 0.1)?;
            pads.push(PadParams {
                layers: [la, lb],
                smp_level: r.p(&k("smp.level"), "Sample level", 0.0, 1.0, 0.8, "")?,
                smp_tune: r.p(&k("smp.tune"), "Sample tune", -24.0, 24.0, 0.0, "st")?,
                env_on: r.p(&k("env.on"), "Amp envelope on", 0.0, 1.0, 0.0, "")?,
                env: envp,
                pitch_amt: r.p(&k("penv.amt"), "Pitch envelope", -48.0, 48.0, 0.0, "st")?,
                pitch: pitchp,
                hp: r.p(&k("hp"), "High-pass", 20.0, 20_000.0, 20.0, "Hz")?,
                lp: r.p(&k("lp"), "Low-pass", 20.0, 20_000.0, 20_000.0, "Hz")?,
                res: r.p(&k("res"), "Resonance", 0.0, 1.0, 0.1, "")?,
                bits: r.p(&k("bits"), "Bit depth", 2.0, 16.0, 16.0, "bits")?,
                downsample: r.p(&k("downsample"), "Downsample", 1.0, 32.0, 1.0, "x")?,
                vel_tone: r.p(&k("vel_tone"), "Velocity to tone", 0.0, 1.0, 0.3, "")?,
                eq_low: r.p(&k("eq.low"), "EQ low", -15.0, 15.0, 0.0, "dB")?,
                eq_mid: r.p(&k("eq.mid"), "EQ mid", -15.0, 15.0, 0.0, "dB")?,
                eq_mid_f: r.p(&k("eq.mid_f"), "EQ mid freq", 150.0, 8000.0, 1000.0, "Hz")?,
                eq_high: r.p(&k("eq.high"), "EQ high", -15.0, 15.0, 0.0, "dB")?,
                ts_attack: r.p(&k("ts.attack"), "Transient attack", -1.0, 1.0, 0.0, "")?,
                ts_sustain: r.p(&k("ts.sustain"), "Transient sustain", -1.0, 1.0, 0.0, "")?,
                dist: r.p(&k("dist"), "Distortion", 0.0, 1.0, 0.0, "")?,
                dist_type: r.p(&k("dist.type"), "Distortion type", 0.0, (DIST_TYPES.len() - 1) as f32, 0.0, "")?,
                level: r.p(&k("level"), "Level", 0.0, 1.4125, 0.8, "")?, // gain = level², so +6 dB at the top
                pan: r.p(&k("pan"), "Pan", -1.0, 1.0, 0.0, "")?,
                send: r.p(&k("send"), "Reverb send", 0.0, 1.0, 0.0, "")?,
                send2: r.p(&k("send2"), "Delay send", 0.0, 1.0, 0.0, "")?,
                mute: r.p(&k("mute"), "Mute", 0.0, 1.0, 0.0, "")?,
                solo: r.p(&k("solo"), "Solo", 0.0, 1.0, 0.0, "")?,
                choke: r.p(&k("choke"), "Choke group", 0.0, 4.0, 0.0, "")?,
                arm: r.p(&k("arm"), "Record arm", 0.0, 1.0, 1.0, "")?,
                duck: r.p(&k("duck"), "Sidechain duck", 0.0, 1.0, if i == 0 { 0.0 } else { 1.0 }, "")?,
            });
        }
        let volume = r.p("master.volume", "Volume", 0.0, 1.0, 0.8, "")?;
        let bpm = r.p("seq.bpm", "Tempo", 40.0, 240.0, 120.0, "bpm")?;
        let swing = r.p("seq.swing", "Swing", 0.0, 0.75, 0.0, "")?;
        let song = r.p("seq.song", "Song mode", 0.0, 1.0, 0.0, "")?;
        let scale = r.p("seq.scale", "Step length", 0.0, (SCALES.len() - 1) as f32, 0.0, "")?;
        // transport state is not part of a kit
        let play = mk("seq.play", "Play", 0.0, 1.0, 0.0, "")?;
        let rec = mk("seq.rec", "Record", 0.0, 1.0, 0.0, "")?;
        let fill = mk("seq.fill", "Fill", 0.0, 1.0, 0.0, "")?;
        let bus_on = [
            r.p("bus.drive.on", "Drive on", 0.0, 1.0, 0.0, "")?,
            r.p("bus.comp.on", "Compressor on", 0.0, 1.0, 1.0, "")?,
        ];
        let mut bus: [Vec<P>; 2] = [vec![], vec![]];
        for i in 0..2 {
            let fx = AutomatedEffect::new(BUS_KINDS[i], BUS_PREFIX[i])?;
            bus[i] = fx.parameters().to_vec();
            r.0.extend(bus[i].iter().cloned());
        }
        let rev_on = r.p("rev.on", "Reverb on", 0.0, 1.0, 1.0, "")?;
        let rev = AutomatedEffect::new(EffectKind::FdnReverb, "rev")?.parameters().to_vec();
        r.0.extend(rev.iter().cloned());
        let dly_on = r.p("dly.on", "Delay on", 0.0, 1.0, 1.0, "")?;
        let dly_div = r.p("dly.div", "Delay time", 0.0, (DELAY_DIVS.len() - 1) as f32, 5.0, "")?;
        let dly_fb = r.p("dly.fb", "Delay feedback", 0.0, 0.92, 0.4, "")?;
        let dly_tone = r.p("dly.tone", "Delay tone", 300.0, 16_000.0, 4000.0, "Hz")?;
        let dly_pingpong = r.p("dly.pingpong", "Ping-pong", 0.0, 1.0, 0.7, "")?;
        let sc_src = r.p("sc.src", "Sidechain source", 0.0, PADS as f32, 0.0, "")?;
        let sc_amount = r.p("sc.amount", "Sidechain amount", 0.0, 1.0, 0.5, "")?;
        let sc_release = r.p("sc.release", "Sidechain release", 0.02, 0.8, 0.15, "s")?;
        let params = Self {
            pads,
            volume,
            bpm,
            swing,
            play,
            rec,
            fill,
            song,
            scale,
            bus_on,
            bus,
            rev_on,
            rev,
            dly_on,
            dly_div,
            dly_fb,
            dly_tone,
            dly_pingpong,
            sc_src,
            sc_amount,
            sc_release,
            all,
        };
        params.reset_fx_defaults();
        Ok(params)
    }

    /// Look up a parameter by its id.
    pub fn find(&self, id: &str) -> Option<&P> {
        self.all.iter().find(|p| p.info().id == id)
    }

    /// Index of a parameter in [`Params::all`].
    pub fn index_of(&self, p: &P) -> Option<usize> {
        self.all.iter().position(|q| Arc::ptr_eq(q, p))
    }

    /// A bus/reverb parameter by its short name (`"drive"`, `"threshold_db"`, ...).
    pub fn fx(list: &[P], short: &str) -> Option<P> {
        list.iter()
            .find(|p| p.info().id.rsplit('.').next() == Some(short))
            .cloned()
    }

    /// Drum-friendly defaults for the bus effects, and the reverb pinned wet.
    pub fn reset_fx_defaults(&self) {
        let set = |list: &[P], k: &str, v: f32| {
            if let Some(p) = Self::fx(list, k) {
                let _ = p.set(v);
            }
        };
        set(&self.bus[0], "drive", 3.0);
        set(&self.bus[0], "mix", 0.35);
        set(&self.bus[1], "threshold_db", -14.0);
        set(&self.bus[1], "ratio", 3.0);
        set(&self.bus[1], "attack_ms", 12.0);
        set(&self.bus[1], "release_ms", 140.0);
        set(&self.bus[1], "makeup_db", 3.0);
        set(&self.rev, "rt60", 1.2);
        self.pin_reverb_wet();
    }

    pub fn pin_reverb_wet(&self) {
        if let Some(p) = Self::fx(&self.rev, "mix") {
            let _ = p.set(1.0);
        }
    }

    /// All values, in [`Params::all`] order.
    pub fn values(&self) -> Vec<f32> {
        self.all.iter().map(|p| p.get()).collect()
    }

    pub fn set_values(&self, v: &[f32]) {
        for (p, x) in self.all.iter().zip(v) {
            let _ = p.set(*x);
        }
    }
}

/// Parameters that switch rather than glide (used by kit morphing and "vary").
pub fn is_discrete(id: &str) -> bool {
    [
        ".model", ".on", ".type", "choke", ".mute", ".solo", ".arm", ".duck", "dly.div", "sc.src", "seq.scale",
        "seq.song",
    ]
    .iter()
    .any(|s| id.ends_with(s) || id.contains(s))
}

pub fn idx(p: &P) -> usize {
    p.get().round().max(0.0) as usize
}

pub fn on(p: &P) -> bool {
    p.get() > 0.5
}
