//! Kits and sounds.
//!
//! A **kit** is everything: all eight pads' sounds, the mixer, effects, tempo,
//! the four patterns and the chain, plus the paths of any loaded samples. A
//! **sound** is one pad's sound on its own (layers, shaping, inserts), for the
//! sound library. Factory content is built in code; user files are JSON under
//! `~/.drumforge/`.

use crate::dsp::pad::Sample;
use crate::dsp::shared::{PatternData, Shared, Song, Step, TrackData, COND_FILL};
use crate::params::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kit {
    pub name: String,
    #[serde(default)]
    pub category: String,
    /// Pad captions.
    pub pads: Vec<String>,
    /// Parameter id → value. Missing ids take their defaults.
    pub params: BTreeMap<String, f32>,
    /// Patterns and chain.
    #[serde(default)]
    pub song: Option<Song>,
    /// Sample file per pad.
    #[serde(default)]
    pub samples: Vec<Option<String>>,
    /// Version-1 kits: one 16-step pattern of velocities.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pattern: Vec<Vec<u8>>,
}

pub const DEFAULT_PAD_NAMES: [&str; PADS] = [
    "KICK", "SNARE", "CLAP", "CL HAT", "OP HAT", "LO TOM", "HI TOM", "PERC",
];

/// Version-1 kits had one layer, with ids like `pad1.tune` instead of `pad1.a.tune`.
const LEGACY_LAYER: [&str; 9] = ["model", "tune", "decay", "p1", "p2", "tone", "noise", "snap", "drive"];

fn legacy_id(id: &str) -> Option<String> {
    let (pad, rest) = id.split_once(".a.")?;
    LEGACY_LAYER.contains(&rest).then(|| format!("{pad}.{rest}"))
}

/// Capture the current state as a kit.
pub fn capture(params: &Params, shared: &Shared, pads: &[String], name: &str) -> Kit {
    Kit {
        name: name.to_string(),
        category: "User".into(),
        pads: pads.to_vec(),
        params: params.all.iter().map(|p| (p.info().id.to_string(), p.get())).collect(),
        song: Some(shared.song()),
        samples: (0..PADS).map(|i| shared.sample(i).map(|s| s.path.clone())).collect(),
        pattern: vec![],
    }
}

/// What applying a kit produced.
pub struct Applied {
    pub names: Vec<String>,
    /// Samples that could not be loaded.
    pub missing: Vec<String>,
    /// Samples that were replaced. The caller keeps these alive: a hit still
    /// playing on the audio thread may hold one, and the audio thread must never
    /// free memory.
    pub replaced: Vec<Arc<Sample>>,
}

/// Load a kit into the parameters, patterns and sample slots.
pub fn apply(params: &Params, shared: &Shared, kit: &Kit) -> Applied {
    apply_params(params, kit);
    match &kit.song {
        Some(song) => shared.set_song(song),
        None => shared.set_song(&song_from_legacy(&kit.pattern)),
    }
    let mut missing = vec![];
    let mut replaced = vec![];
    for pad in 0..PADS {
        let smp = kit.samples.get(pad).cloned().flatten().and_then(|path| match Sample::load(Path::new(&path)) {
            Ok(s) => Some(Arc::new(s)),
            Err(_) => {
                missing.push(path);
                None
            }
        });
        replaced.extend(shared.set_sample(pad, smp));
    }
    Applied {
        names: (0..PADS)
            .map(|i| kit.pads.get(i).cloned().unwrap_or_else(|| DEFAULT_PAD_NAMES[i].to_string()))
            .collect(),
        missing,
        replaced,
    }
}

/// Just the parameter values of a kit.
pub fn apply_params(params: &Params, kit: &Kit) {
    // effect values a kit doesn't mention fall back to the drum-friendly defaults
    params.reset_fx_defaults();
    for p in &params.all {
        let info = p.info();
        let v = kit
            .params
            .get(info.id)
            .or_else(|| legacy_id(info.id).and_then(|l| kit.params.get(&l)));
        match v {
            Some(v) => {
                let _ = p.set(*v);
            }
            None if !(info.id.starts_with("bus.") || info.id.starts_with("rev.")) || info.id.ends_with(".on") => {
                let _ = p.set(info.default);
            }
            None => {}
        }
    }
    params.pin_reverb_wet();
}

/// The values a kit would set, in [`Params::all`] order (for morphing).
pub fn values_of(params: &Params, kit: &Kit) -> Vec<f32> {
    let before = params.values();
    apply_params(params, kit);
    let v = params.values();
    params.set_values(&before);
    v
}

fn song_from_legacy(rows: &[Vec<u8>]) -> Song {
    let mut song = Song::empty();
    for (pad, row) in rows.iter().enumerate().take(PADS) {
        for (s, v) in row.iter().enumerate().take(MAX_STEPS) {
            song.patterns[0].tracks[pad].steps[s] = Step::on(*v).pack();
        }
    }
    song
}

pub fn user_dir() -> PathBuf {
    base_dir().join("kits")
}

pub fn sounds_dir() -> PathBuf {
    base_dir().join("sounds")
}

pub fn base_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".drumforge"))
        .unwrap_or_else(|| PathBuf::from(".drumforge"))
}

fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' })
        .collect()
}

pub fn save(dir: &Path, kit: &Kit) -> Result<PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", safe_name(&kit.name)));
    std::fs::write(&path, serde_json::to_string_pretty(kit)?)?;
    Ok(path)
}

fn read_json_dir<T: for<'de> Deserialize<'de>>(dir: &Path) -> Vec<T> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut paths: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
            .collect();
        paths.sort();
        for p in paths {
            if let Some(k) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<T>(&s).ok()) {
                out.push(k);
            }
        }
    }
    out
}

pub fn load_user(dir: &Path) -> Vec<Kit> {
    let mut v: Vec<Kit> = read_json_dir(dir);
    for k in &mut v {
        k.category = "User".into();
    }
    v
}

// ---------------------------------------------------------------------------
// Sound library
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sound {
    pub name: String,
    /// Grouping in the browser: the layer-A model (KICK, SNARE, ...).
    pub category: String,
    /// Where it came from ("User", or a factory kit's name).
    #[serde(default)]
    pub source: String,
    /// Parameter id without the `padN.` prefix → value.
    pub params: BTreeMap<String, f32>,
    #[serde(default)]
    pub sample: Option<String>,
}

fn strip_pad(id: &str) -> Option<&str> {
    id.strip_prefix("pad").and_then(|r| r.split_once('.')).map(|(_, rest)| rest)
}

pub fn capture_sound(p: &PadParams, sample: Option<&Sample>, name: &str) -> Sound {
    Sound {
        name: name.into(),
        category: MODELS[idx(&p.layers[0].model).min(MODELS.len() - 1)].into(),
        source: "User".into(),
        params: p
            .sound()
            .into_iter()
            .filter_map(|q| strip_pad(q.info().id).map(|k| (k.to_string(), q.get())))
            .collect(),
        sample: sample.map(|s| s.path.clone()),
    }
}

/// Load a sound into a pad (mixer settings are left alone). Returns the sample to install.
pub fn apply_sound(p: &PadParams, s: &Sound) -> Option<Arc<Sample>> {
    for q in p.sound() {
        let info = q.info();
        if let Some(k) = strip_pad(info.id) {
            let v = s.params.get(k).copied().unwrap_or(info.default);
            let _ = q.set(v);
        }
    }
    s.sample.as_ref().and_then(|path| Sample::load(Path::new(path)).ok()).map(Arc::new)
}

pub fn save_sound(s: &Sound) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let dir = sounds_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", safe_name(&s.name)));
    std::fs::write(&path, serde_json::to_string_pretty(s)?)?;
    Ok(path)
}

pub fn load_sounds() -> Vec<Sound> {
    let mut v: Vec<Sound> = read_json_dir(&sounds_dir());
    for s in &mut v {
        s.source = "User".into();
    }
    v
}

/// Every pad of every factory kit, as a library of sounds.
pub fn factory_sounds() -> Vec<Sound> {
    let params = Params::new().expect("parameters");
    let mut out = vec![];
    for k in factory() {
        if k.name == "Init" {
            continue;
        }
        apply_params(&params, &k);
        for (i, p) in params.pads.iter().enumerate() {
            let mut s = capture_sound(p, None, &k.pads[i]);
            s.source = k.name.clone();
            out.push(s);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Factory kits
// ---------------------------------------------------------------------------

/// One pad's sound: model, tune, decay, p1, p2, tone, noise, snap, drive.
type Sound9 = (usize, f32, f32, f32, f32, f32, f32, f32, f32);
/// Mixer: level, pan, reverb send, choke group.
type Mix = (f32, f32, f32, f32);

struct Builder {
    kit: Kit,
}

const SOUND_KEYS: [&str; 9] = ["model", "tune", "decay", "p1", "p2", "tone", "noise", "snap", "drive"];

impl Builder {
    fn new(name: &str, category: &str, bpm: f32, swing: f32) -> Self {
        let mut params = BTreeMap::new();
        params.insert("seq.bpm".into(), bpm);
        params.insert("seq.swing".into(), swing);
        Self {
            kit: Kit {
                name: name.into(),
                category: category.into(),
                pads: DEFAULT_PAD_NAMES.iter().map(|s| s.to_string()).collect(),
                params,
                song: Some(Song::empty()),
                samples: vec![],
                pattern: vec![],
            },
        }
    }
    fn set(mut self, id: &str, v: f32) -> Self {
        self.kit.params.insert(id.into(), v);
        self
    }
    fn pad(mut self, i: usize, name: &str, s: Sound9, m: Mix, steps: &str) -> Self {
        let (model, tune, decay, p1, p2, tone, noise, snap, drive) = s;
        for (k, v) in SOUND_KEYS.iter().zip([model as f32, tune, decay, p1, p2, tone, noise, snap, drive]) {
            self.kit.params.insert(format!("pad{}.a.{k}", i + 1), v);
        }
        for (k, v) in [("level", m.0), ("pan", m.1), ("send", m.2), ("choke", m.3)] {
            self.kit.params.insert(format!("pad{}.{k}", i + 1), v);
        }
        self.kit.pads[i] = name.into();
        let song = self.kit.song.as_mut().expect("song");
        song.patterns[0].tracks[i] = parse_steps(steps);
        self
    }
    /// A second layer on pad `i`.
    fn layer_b(mut self, i: usize, s: Sound9, level: f32) -> Self {
        let (model, tune, decay, p1, p2, tone, noise, snap, drive) = s;
        for (k, v) in SOUND_KEYS.iter().zip([model as f32, tune, decay, p1, p2, tone, noise, snap, drive]) {
            self.kit.params.insert(format!("pad{}.b.{k}", i + 1), v);
        }
        self.kit.params.insert(format!("pad{}.b.level", i + 1), level);
        self
    }
    fn fx(self, drive: bool, comp: bool, rev_secs: f32) -> Self {
        self.set("bus.drive.on", drive as u8 as f32)
            .set("bus.comp.on", comp as u8 as f32)
            .set("rev.rt60", rev_secs)
    }
    /// Pattern B = pattern A with a snare/tom fill on the last bar quarter; chain A A A B.
    fn with_fill(mut self, fill_pad: usize, fill: &str) -> Self {
        let song = self.kit.song.as_mut().expect("song");
        let mut b = song.patterns[0].clone();
        let f = parse_steps(fill);
        for s in 12..16 {
            if f.steps[s] != 0 {
                b.tracks[fill_pad].steps[s] = f.steps[s];
            }
        }
        song.patterns[1] = b;
        song.chain = vec![0, 0, 0, 1];
        self
    }
    fn done(self) -> Kit {
        self.kit
    }
}

/// `X` accent, `x` normal, `o` ghost, `r`/`R` 2/3-hit ratchet, `?` 50 %,
/// `f` fill-only; anything else off. Spaces are ignored.
fn parse_steps(s: &str) -> TrackData {
    let mut t = TrackData::empty();
    for (i, c) in s.chars().filter(|c| !c.is_whitespace()).take(MAX_STEPS).enumerate() {
        let st = match c {
            'X' => Step::on(127),
            'x' => Step::on(100),
            'o' => Step::on(55),
            'r' => Step { vel: 90, ratchet: 2, ..Default::default() },
            'R' => Step { vel: 90, ratchet: 3, ..Default::default() },
            '?' => Step { vel: 90, cond: 50, ..Default::default() },
            'f' => Step { vel: 110, cond: COND_FILL, ..Default::default() },
            _ => Step::default(),
        };
        t.steps[i] = st.pack();
    }
    t
}

pub fn factory() -> Vec<Kit> {
    vec![
        Builder::new("Analog Classic", "Electro", 108.0, 0.0)
            .fx(false, true, 1.4)
            .pad(0, "BOOM", (M_KICK, 0.0, 1.1, 0.32, 0.45, 0.1, 0.0, 0.25, 0.1), (0.9, 0.0, 0.0, 0.0), "X... ..x. X... ....")
            .pad(1, "SNARE", (M_SNARE, 0.0, 0.32, 0.2, 0.35, 0.55, 0.6, 0.35, 0.0), (0.72, 0.0, 0.15, 0.0), ".... X... .... X...")
            .pad(2, "CLAP", (M_CLAP, 0.0, 0.35, 0.6, 0.45, 0.45, 0.2, 0.5, 0.0), (0.6, 0.1, 0.25, 0.0), ".... .... .... x...")
            .pad(3, "CL HAT", (M_HAT, 0.0, 0.05, 0.3, 0.5, 0.6, 0.1, 0.3, 0.0), (0.5, 0.25, 0.0, 1.0), "x.x. x.xo x.x. x.x?")
            .pad(4, "OP HAT", (M_HAT, 0.0, 0.42, 0.3, 0.5, 0.6, 0.1, 0.3, 0.0), (0.45, 0.25, 0.1, 1.0), ".... .... .... ..x.")
            .pad(5, "LO TOM", (M_TOM, -3.0, 0.5, 0.25, 0.4, 0.1, 0.1, 0.2, 0.0), (0.6, -0.35, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 5.0, 0.4, 0.25, 0.4, 0.1, 0.1, 0.2, 0.0), (0.55, 0.35, 0.15, 0.0), ".... .... .... ....")
            .pad(7, "COWBELL", (M_BELL, 0.0, 0.35, 0.48, 0.3, 0.45, 0.0, 0.2, 0.0), (0.42, -0.2, 0.1, 0.0), "..x. .... .... ....")
            .with_fill(5, ".... .... .... x.xx")
            .done(),
        Builder::new("Tight House", "House", 124.0, 0.1)
            .fx(true, true, 1.0)
            .set("bus.drive.mix", 0.25)
            .set("sc.src", 1.0)
            .set("sc.amount", 0.35)
            .pad(0, "KICK", (M_KICK, 1.0, 0.42, 0.42, 0.25, 0.45, 0.05, 0.7, 0.15), (0.92, 0.0, 0.0, 0.0), "X... X... X... X...")
            .pad(1, "SNARE", (M_SNARE, 2.0, 0.26, 0.25, 0.3, 0.7, 0.7, 0.55, 0.1), (0.55, 0.0, 0.2, 0.0), ".... .... .... ffff")
            .pad(2, "CLAP", (M_CLAP, 0.0, 0.3, 0.6, 0.35, 0.55, 0.3, 0.6, 0.0), (0.7, 0.0, 0.25, 0.0), ".... X... .... X...")
            .pad(3, "CL HAT", (M_HAT, 3.0, 0.045, 0.2, 0.6, 0.75, 0.35, 0.4, 0.0), (0.42, 0.2, 0.0, 1.0), "xoxo xoxo xoxo xoxo")
            .pad(4, "OP HAT", (M_HAT, 3.0, 0.3, 0.2, 0.6, 0.75, 0.35, 0.3, 0.0), (0.5, -0.15, 0.1, 1.0), "..x. ..x. ..x. ..x.")
            .pad(5, "LO TOM", (M_TOM, 0.0, 0.35, 0.3, 0.3, 0.3, 0.15, 0.4, 0.0), (0.5, -0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "RIM", (M_RIM, 0.0, 0.08, 0.5, 0.3, 0.5, 0.1, 0.5, 0.0), (0.45, 0.3, 0.2, 0.0), ".... ...x .... .x..")
            .pad(7, "SHAKER", (M_HAT, 9.0, 0.09, 0.0, 0.2, 0.9, 1.0, 0.0, 0.0), (0.3, 0.4, 0.0, 0.0), "..o. .o.o ..o. .o.o")
            .set("pad7.send2", 0.3)
            .with_fill(1, ".... .... .... xxRx")
            .done(),
        Builder::new("Lo-Fi Dusty", "Hip Hop", 86.0, 0.32)
            .fx(true, true, 0.8)
            .set("bus.drive.drive", 6.0)
            .set("bus.drive.mix", 0.45)
            .set("pad2.bits", 9.0)
            .set("pad2.downsample", 3.0)
            .set("pad4.lp", 7000.0)
            .pad(0, "KICK", (M_KICK, -2.0, 0.5, 0.3, 0.35, 0.6, 0.25, 0.3, 0.45), (0.85, 0.0, 0.0, 0.0), "X... ...x ..X. ....")
            .pad(1, "SNARE", (M_SNARE, -3.0, 0.38, 0.15, 0.7, 0.3, 0.45, 0.25, 0.4), (0.75, 0.0, 0.2, 0.0), ".... X... .... X..o")
            .pad(2, "RIM", (M_RIM, -4.0, 0.12, 0.6, 0.6, 0.35, 0.2, 0.4, 0.2), (0.4, 0.2, 0.1, 0.0), ".... .... ..o. ....")
            .pad(3, "CL HAT", (M_HAT, -5.0, 0.06, 0.4, 0.4, 0.3, 0.6, 0.2, 0.3), (0.38, -0.2, 0.0, 1.0), "x.xo x.x. x.xo x.x?")
            .pad(4, "OP HAT", (M_HAT, -5.0, 0.5, 0.4, 0.4, 0.3, 0.6, 0.2, 0.3), (0.35, -0.2, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "LO TOM", (M_TOM, -5.0, 0.45, 0.15, 0.3, 0.3, 0.3, 0.2, 0.3), (0.5, -0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 2.0, 0.35, 0.15, 0.3, 0.3, 0.3, 0.2, 0.3), (0.5, 0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(7, "TICK", (M_FM, 12.0, 0.06, 0.4, 0.7, 0.8, 0.0, 0.1, 0.0), (0.3, 0.45, 0.2, 0.0), ".... ..o. .... ..o.")
            .with_fill(6, ".... .... .... .xx.")
            .done(),
        Builder::new("Trap Boom", "Trap", 140.0, 0.0)
            .fx(false, true, 1.6)
            .set("pad1.penv.amt", 7.0)
            .set("pad1.penv.d", 0.03)
            .pad(0, "808", (M_KICK, -5.0, 1.8, 0.28, 0.5, 0.3, 0.0, 0.35, 0.3), (0.9, 0.0, 0.0, 0.0), "X... .... ..X. ..x.")
            .layer_b(0, (M_RIM, 6.0, 0.03, 0.2, 0.0, 0.7, 0.2, 0.8, 0.0), 0.25)
            .pad(1, "SNARE", (M_SNARE, 3.0, 0.28, 0.3, 0.25, 0.7, 0.75, 0.6, 0.15), (0.7, 0.0, 0.25, 0.0), ".... .... X... ....")
            .layer_b(1, (M_CLAP, 2.0, 0.3, 0.6, 0.45, 0.6, 0.3, 0.6, 0.0), 0.6)
            .pad(2, "CLAP", (M_CLAP, 2.0, 0.35, 0.7, 0.5, 0.55, 0.3, 0.6, 0.0), (0.6, 0.0, 0.3, 0.0), ".... .... .... ....")
            .pad(3, "CL HAT", (M_HAT, 4.0, 0.04, 0.3, 0.55, 0.8, 0.3, 0.4, 0.0), (0.42, 0.15, 0.0, 1.0), "x.x. x.r. x.x. xRxr")
            .pad(4, "OP HAT", (M_HAT, 4.0, 0.35, 0.3, 0.55, 0.8, 0.3, 0.3, 0.0), (0.4, -0.15, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "LO TOM", (M_TOM, -2.0, 0.5, 0.4, 0.35, 0.2, 0.1, 0.3, 0.0), (0.5, -0.3, 0.2, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 4.0, 0.4, 0.4, 0.35, 0.2, 0.1, 0.3, 0.0), (0.5, 0.3, 0.2, 0.0), ".... .... .... ....")
            .pad(7, "PERC", (M_RIM, 5.0, 0.15, 0.7, 0.2, 0.6, 0.1, 0.4, 0.0), (0.35, 0.4, 0.3, 0.0), "...x .... .... .x..")
            .set("pad8.send2", 0.35)
            .with_fill(1, ".... .... .... ..RR")
            .done(),
        Builder::new("Industrial", "Techno", 132.0, 0.0)
            .fx(true, true, 2.4)
            .set("bus.drive.drive", 9.0)
            .set("bus.drive.mix", 0.5)
            .set("pad1.dist", 0.35)
            .set("pad1.dist.type", 2.0)
            .set("pad2.ts.attack", 0.7)
            .pad(0, "KICK", (M_KICK, -1.0, 0.55, 0.5, 0.2, 0.85, 0.4, 0.8, 0.7), (0.85, 0.0, 0.05, 0.0), "X... X... X... X..x")
            .pad(1, "SNARE", (M_SNARE, -6.0, 0.45, 0.4, 0.3, 0.2, 0.85, 0.7, 0.8), (0.6, 0.0, 0.35, 0.0), ".... X... .... X...")
            .pad(2, "CLANG", (M_BELL, -7.0, 0.6, 0.83, 0.7, 0.4, 0.3, 0.6, 0.5), (0.4, -0.4, 0.35, 0.0), ".... ...x .... ....")
            .pad(3, "CL HAT", (M_HAT, -2.0, 0.07, 0.8, 0.9, 0.55, 0.2, 0.5, 0.4), (0.45, 0.3, 0.05, 1.0), "..x. ..x. ..x. ..x.")
            .pad(4, "RIDE", (M_HAT, -6.0, 1.2, 0.9, 0.95, 0.45, 0.1, 0.4, 0.2), (0.32, -0.3, 0.15, 1.0), "x.x. x.x. x.x. x.x.")
            .pad(5, "ZAP", (M_FM, -12.0, 0.3, 0.6, 0.35, 0.6, 0.0, 0.8, 0.3), (0.5, -0.3, 0.2, 0.0), ".... .... ..x. ....")
            .pad(6, "METAL", (M_FM, 7.0, 0.25, 0.9, 0.93, 0.5, 0.1, 0.2, 0.4), (0.35, 0.35, 0.3, 0.0), "...x .... .x.. ...x")
            .pad(7, "NOISE", (M_CLAP, -4.0, 0.6, 0.0, 0.3, 0.3, 1.0, 0.2, 0.6), (0.3, 0.0, 0.4, 0.0), ".... .... .... ....")
            .set("pad7.send2", 0.4)
            .with_fill(7, ".... .... .... x.x.")
            .done(),
        Builder::new("Electro Zap", "Electro", 128.0, 0.05)
            .fx(false, true, 1.2)
            .set("dly.div", 3.0)
            .pad(0, "KICK", (M_KICK, 0.0, 0.6, 0.55, 0.3, 0.25, 0.0, 0.5, 0.2), (0.88, 0.0, 0.0, 0.0), "X... ..X. ..X. ....")
            .pad(1, "SNARE", (M_SNARE, 4.0, 0.25, 0.35, 0.3, 0.75, 0.65, 0.55, 0.1), (0.65, 0.0, 0.2, 0.0), ".... X... .... X...")
            .pad(2, "ZAP", (M_FM, 0.0, 0.22, 0.45, 0.2, 0.7, 0.0, 0.95, 0.0), (0.55, 0.3, 0.3, 0.0), ".... .... .x.. ...x")
            .pad(3, "CL HAT", (M_HAT, 6.0, 0.035, 0.2, 0.5, 0.9, 0.2, 0.3, 0.0), (0.4, 0.2, 0.0, 1.0), "xxxx xxxx xxxx xxxx")
            .pad(4, "OP HAT", (M_HAT, 6.0, 0.25, 0.2, 0.5, 0.9, 0.2, 0.3, 0.0), (0.4, -0.2, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "BLIP", (M_FM, 12.0, 0.1, 0.3, 0.5, 0.9, 0.0, 0.6, 0.0), (0.4, -0.35, 0.3, 0.0), "..x. .... x... ..x.")
            .pad(6, "LASER", (M_FM, 7.0, 0.35, 0.8, 0.6, 0.4, 0.0, 1.0, 0.1), (0.35, 0.4, 0.35, 0.0), ".... .... .... ..x.")
            .pad(7, "COWBELL", (M_BELL, 2.0, 0.3, 0.48, 0.25, 0.5, 0.0, 0.2, 0.0), (0.38, 0.2, 0.15, 0.0), ".x.. .... .x.. ....")
            .set("pad6.send2", 0.45)
            .set("pad7.send2", 0.35)
            .with_fill(5, ".... .... .... xxxx")
            .done(),
        Builder::new("Minimal Clicks", "Techno", 124.0, 0.12)
            .fx(false, true, 2.0)
            .pad(0, "KICK", (M_KICK, 2.0, 0.28, 0.4, 0.15, 0.2, 0.0, 0.6, 0.1), (0.85, 0.0, 0.0, 0.0), "X... X... X... X...")
            .pad(1, "RIM", (M_RIM, 2.0, 0.06, 0.8, 0.2, 0.6, 0.0, 0.6, 0.0), (0.45, 0.25, 0.35, 0.0), "...x ..x. .x.. x..o")
            .pad(2, "CLAP", (M_CLAP, 3.0, 0.2, 0.4, 0.2, 0.7, 0.1, 0.5, 0.0), (0.5, -0.1, 0.4, 0.0), ".... x... .... x...")
            .pad(3, "TICK", (M_HAT, 8.0, 0.02, 0.5, 0.7, 0.95, 0.0, 0.6, 0.0), (0.4, 0.35, 0.0, 1.0), "..x. ..x. ..x. ..xo")
            .pad(4, "HAT", (M_HAT, 4.0, 0.18, 0.5, 0.7, 0.85, 0.4, 0.3, 0.0), (0.3, -0.3, 0.2, 1.0), ".... ..o. .... ....")
            .pad(5, "BLIP", (M_FM, 19.0, 0.05, 0.2, 0.3, 0.95, 0.0, 0.3, 0.0), (0.35, -0.4, 0.4, 0.0), ".o.. .... ...o ....")
            .pad(6, "WOOD", (M_RIM, -7.0, 0.1, 0.4, 0.5, 0.3, 0.0, 0.3, 0.0), (0.4, 0.4, 0.3, 0.0), ".... ...o .... ..o.")
            .pad(7, "BELL", (M_BELL, 12.0, 0.6, 0.62, 0.8, 0.7, 0.0, 0.2, 0.0), (0.25, 0.0, 0.5, 0.0), ".... .... ..o. ....")
            .set("pad2.send2", 0.4)
            .set("pad6.send2", 0.3)
            .done(),
        Builder::new("Init", "Basic", 120.0, 0.0)
            .fx(false, true, 1.2)
            .pad(0, "KICK", (M_KICK, 0.0, 0.5, 0.35, 0.35, 0.2, 0.0, 0.4, 0.0), (0.85, 0.0, 0.0, 0.0), "")
            .pad(1, "SNARE", (M_SNARE, 0.0, 0.3, 0.25, 0.4, 0.5, 0.6, 0.4, 0.0), (0.7, 0.0, 0.0, 0.0), "")
            .pad(2, "CLAP", (M_CLAP, 0.0, 0.3, 0.6, 0.4, 0.5, 0.2, 0.5, 0.0), (0.65, 0.0, 0.0, 0.0), "")
            .pad(3, "CL HAT", (M_HAT, 0.0, 0.05, 0.3, 0.5, 0.6, 0.2, 0.3, 0.0), (0.45, 0.0, 0.0, 1.0), "")
            .pad(4, "OP HAT", (M_HAT, 0.0, 0.4, 0.3, 0.5, 0.6, 0.2, 0.3, 0.0), (0.45, 0.0, 0.0, 1.0), "")
            .pad(5, "LO TOM", (M_TOM, -3.0, 0.45, 0.3, 0.4, 0.2, 0.1, 0.3, 0.0), (0.6, 0.0, 0.0, 0.0), "")
            .pad(6, "HI TOM", (M_TOM, 4.0, 0.4, 0.3, 0.4, 0.2, 0.1, 0.3, 0.0), (0.6, 0.0, 0.0, 0.0), "")
            .pad(7, "PERC", (M_BELL, 0.0, 0.35, 0.48, 0.3, 0.5, 0.0, 0.3, 0.0), (0.5, 0.0, 0.0, 0.0), "")
            .done(),
    ]
}

/// Pattern data used by tests and the MIDI exporter.
pub fn pattern_of(kit: &Kit, p: usize) -> PatternData {
    kit.song
        .as_ref()
        .and_then(|s| s.patterns.get(p).cloned())
        .unwrap_or_else(|| song_from_legacy(&kit.pattern).patterns[0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_kits_use_real_parameter_ids() {
        let params = Params::new().unwrap();
        for k in factory() {
            for id in k.params.keys() {
                assert!(params.find(id).is_some(), "{}: unknown id {id}", k.name);
            }
        }
    }

    #[test]
    fn capture_then_apply_round_trips() {
        let params = Params::new().unwrap();
        let shared = Shared::default();
        let kits = factory();
        apply(&params, &shared, &kits[1]);
        let names = kits[1].pads.clone();
        let snap = capture(&params, &shared, &names, "copy");
        apply(&params, &shared, &kits[0]);
        apply(&params, &shared, &snap);
        assert_eq!(shared.song(), *kits[1].song.as_ref().unwrap());
        assert!((params.bpm.get() - 124.0).abs() < 1e-3);
    }

    #[test]
    fn version_one_kits_still_load() {
        let json = r#"{"name":"old","pads":["K"],"params":{"pad1.tune":5.0,"pad1.model":3.0,"pad1.level":0.5},
                      "pattern":[[127,0,0,0,100]]}"#;
        let kit: Kit = serde_json::from_str(json).unwrap();
        let params = Params::new().unwrap();
        let shared = Shared::default();
        apply(&params, &shared, &kit);
        assert_eq!(params.pads[0].layers[0].tune.get(), 5.0);
        assert_eq!(idx(&params.pads[0].layers[0].model), M_HAT);
        assert_eq!(params.pads[0].level.get(), 0.5);
        assert_eq!(shared.step(0, 0, 4).vel, 100);
    }

    #[test]
    fn sounds_round_trip_between_pads() {
        let params = Params::new().unwrap();
        let _ = params.pads[2].layers[0].tune.set(-7.0);
        let _ = params.pads[2].lp.set(900.0);
        let s = capture_sound(&params.pads[2], None, "x");
        apply_sound(&params.pads[5], &s);
        assert_eq!(params.pads[5].layers[0].tune.get(), -7.0);
        assert_eq!(params.pads[5].lp.get(), 900.0);
        assert!(!factory_sounds().is_empty());
    }
}
