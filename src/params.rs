//! Every user-facing control is a Soniclaw [`Parameter`]: an atomic value the UI
//! writes and the audio thread reads, with no locks.
//!
//! Each of the eight pads has the same eight synthesis macros (`tune`, `decay`,
//! `p1`, `p2`, `tone`, `noise`, `snap`, `drive`). What `p1`, `p2`, `tone`,
//! `noise` and `snap` do depends on the pad's **model**; [`MODEL_LABELS`] names
//! them for the interface.

use soniclaw::core::{Error, Parameter, ParameterInfo};
use soniclaw::dsp::{AutomatedEffect, EffectKind};
use std::sync::Arc;

pub type P = Arc<Parameter>;

pub const PADS: usize = 8;
pub const STEPS: usize = 16;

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

pub const BUS_FX: [&str; 2] = ["DRIVE", "COMP"];
pub const BUS_KINDS: [EffectKind; 2] = [EffectKind::Drive, EffectKind::Compressor];
pub const BUS_PREFIX: [&str; 2] = ["bus.drive", "bus.comp"];

pub struct VoiceParams {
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
    pub pan: P,
    pub send: P,
    pub mute: P,
    pub solo: P,
    /// 0 = none; pads in the same group cut each other off (open/closed hat).
    pub choke: P,
}

impl VoiceParams {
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

pub struct Params {
    pub voices: Vec<VoiceParams>,
    pub volume: P,
    pub bpm: P,
    pub swing: P,
    /// Sequencer running (0/1).
    pub play: P,
    pub bus_on: [P; 2],
    /// Parameters owned by Soniclaw's `AutomatedEffect`s, one list per bus FX.
    pub bus: [Vec<P>; 2],
    pub rev_on: P,
    /// Reverb (send) parameters; its `mix` is pinned to fully wet.
    pub rev: Vec<P>,
    /// Every parameter that belongs in a kit file.
    pub all: Vec<P>,
}

fn p(
    all: &mut Vec<P>,
    id: &str,
    name: &str,
    min: f32,
    max: f32,
    default: f32,
    unit: &str,
) -> Result<P, Error> {
    let p = Arc::new(Parameter::new(ParameterInfo {
        id,
        name,
        min,
        max,
        default,
        unit,
    })?);
    all.push(p.clone());
    Ok(p)
}

/// Default model per pad.
pub const DEFAULT_MODELS: [usize; PADS] = [M_KICK, M_SNARE, M_CLAP, M_HAT, M_HAT, M_TOM, M_TOM, M_BELL];

impl Params {
    pub fn new() -> Result<Self, Error> {
        let mut all = vec![];
        let a = &mut all;
        let mut voices = Vec::with_capacity(PADS);
        for i in 0..PADS {
            let k = |s: &str| format!("pad{}.{s}", i + 1);
            voices.push(VoiceParams {
                model: p(a, &k("model"), "Model", 0.0, (MODELS.len() - 1) as f32, DEFAULT_MODELS[i] as f32, "")?,
                tune: p(a, &k("tune"), "Tune", -24.0, 24.0, 0.0, "st")?,
                decay: p(a, &k("decay"), "Decay", 0.02, 4.0, 0.4, "s")?,
                p1: p(a, &k("p1"), "Macro A", 0.0, 1.0, 0.5, "")?,
                p2: p(a, &k("p2"), "Macro B", 0.0, 1.0, 0.5, "")?,
                tone: p(a, &k("tone"), "Tone", 0.0, 1.0, 0.5, "")?,
                noise: p(a, &k("noise"), "Noise", 0.0, 1.0, 0.3, "")?,
                snap: p(a, &k("snap"), "Snap", 0.0, 1.0, 0.4, "")?,
                drive: p(a, &k("drive"), "Drive", 0.0, 1.0, 0.0, "")?,
                level: p(a, &k("level"), "Level", 0.0, 1.0, 0.8, "")?,
                pan: p(a, &k("pan"), "Pan", -1.0, 1.0, 0.0, "")?,
                send: p(a, &k("send"), "Reverb send", 0.0, 1.0, 0.0, "")?,
                mute: p(a, &k("mute"), "Mute", 0.0, 1.0, 0.0, "")?,
                solo: p(a, &k("solo"), "Solo", 0.0, 1.0, 0.0, "")?,
                choke: p(a, &k("choke"), "Choke group", 0.0, 4.0, 0.0, "")?,
            });
        }
        let volume = p(a, "master.volume", "Volume", 0.0, 1.0, 0.8, "")?;
        let bpm = p(a, "seq.bpm", "Tempo", 40.0, 240.0, 120.0, "bpm")?;
        let swing = p(a, "seq.swing", "Swing", 0.0, 0.75, 0.0, "")?;
        // play is transport state, not part of a kit
        let play = Arc::new(Parameter::new(ParameterInfo {
            id: "seq.play",
            name: "Play",
            min: 0.0,
            max: 1.0,
            default: 0.0,
            unit: "",
        })?);
        let bus_on = [
            p(a, "bus.drive.on", "Drive on", 0.0, 1.0, 0.0, "")?,
            p(a, "bus.comp.on", "Compressor on", 0.0, 1.0, 1.0, "")?,
        ];
        let mut bus: [Vec<P>; 2] = [vec![], vec![]];
        for i in 0..2 {
            let fx = AutomatedEffect::new(BUS_KINDS[i], BUS_PREFIX[i])?;
            bus[i] = fx.parameters().to_vec();
            all.extend(bus[i].iter().cloned());
        }
        let rev_on = p(&mut all, "rev.on", "Reverb on", 0.0, 1.0, 1.0, "")?;
        let rev = AutomatedEffect::new(EffectKind::FdnReverb, "rev")?.parameters().to_vec();
        all.extend(rev.iter().cloned());
        let params = Self {
            voices,
            volume,
            bpm,
            swing,
            play,
            bus_on,
            bus,
            rev_on,
            rev,
            all,
        };
        params.reset_fx_defaults();
        Ok(params)
    }

    /// Look up a parameter by its id.
    pub fn find(&self, id: &str) -> Option<&P> {
        self.all.iter().find(|p| p.info().id == id)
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
}

pub fn idx(p: &P) -> usize {
    p.get().round().max(0.0) as usize
}

pub fn on(p: &P) -> bool {
    p.get() > 0.5
}
