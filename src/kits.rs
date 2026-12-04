//! Kits: the sound of all eight pads, the mixer, effects, tempo and the
//! pattern. Factory kits are built in code; user kits are JSON files in
//! `~/.drumforge/kits`.

use crate::dsp::shared::Shared;
use crate::params::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kit {
    pub name: String,
    #[serde(default)]
    pub category: String,
    /// Pad captions.
    pub pads: Vec<String>,
    /// Parameter id → value. Missing ids take their defaults.
    pub params: BTreeMap<String, f32>,
    /// `pattern[pad][step]` velocity 0..=127.
    pub pattern: Vec<Vec<u8>>,
}

pub const DEFAULT_PAD_NAMES: [&str; PADS] = [
    "KICK", "SNARE", "CLAP", "CL HAT", "OP HAT", "LO TOM", "HI TOM", "PERC",
];

/// Capture the current state as a kit.
pub fn capture(params: &Params, shared: &Shared, pads: &[String], name: &str) -> Kit {
    Kit {
        name: name.to_string(),
        category: "User".into(),
        pads: pads.to_vec(),
        params: params
            .all
            .iter()
            .map(|p| (p.info().id.to_string(), p.get()))
            .collect(),
        pattern: shared.pattern(),
    }
}

/// Load a kit into the parameters and the pattern; returns the pad names.
pub fn apply(params: &Params, shared: &Shared, kit: &Kit) -> Vec<String> {
    // effect values a kit doesn't mention fall back to the drum-friendly defaults
    params.reset_fx_defaults();
    for p in &params.all {
        let info = p.info();
        match kit.params.get(info.id) {
            Some(v) => {
                let _ = p.set(*v);
            }
            None if !(info.id.starts_with("bus.") || info.id.starts_with("rev."))
                || info.id.ends_with(".on") =>
            {
                let _ = p.set(info.default);
            }
            None => {}
        }
    }
    params.pin_reverb_wet();
    shared.set_pattern(&kit.pattern);
    (0..PADS)
        .map(|i| {
            kit.pads
                .get(i)
                .cloned()
                .unwrap_or_else(|| DEFAULT_PAD_NAMES[i].to_string())
        })
        .collect()
}

pub fn user_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".drumforge").join("kits"))
        .unwrap_or_else(|| PathBuf::from("kits"))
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

pub fn load_user(dir: &Path) -> Vec<Kit> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut paths: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
            .collect();
        paths.sort();
        for p in paths {
            if let Some(mut k) = std::fs::read_to_string(&p)
                .ok()
                .and_then(|s| serde_json::from_str::<Kit>(&s).ok())
            {
                k.category = "User".into();
                out.push(k);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Factory kits
// ---------------------------------------------------------------------------

/// One pad's sound: model, tune, decay, p1, p2, tone, noise, snap, drive.
type Sound = (usize, f32, f32, f32, f32, f32, f32, f32, f32);
/// Mixer: level, pan, reverb send, choke group.
type Mix = (f32, f32, f32, f32);

struct Builder {
    kit: Kit,
}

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
                pattern: vec![vec![0; STEPS]; PADS],
            },
        }
    }
    fn set(mut self, id: &str, v: f32) -> Self {
        self.kit.params.insert(id.into(), v);
        self
    }
    fn pad(mut self, i: usize, name: &str, s: Sound, m: Mix, steps: &str) -> Self {
        let k = |x: &str| format!("pad{}.{x}", i + 1);
        let (model, tune, decay, p1, p2, tone, noise, snap, drive) = s;
        for (id, v) in [
            ("model", model as f32),
            ("tune", tune),
            ("decay", decay),
            ("p1", p1),
            ("p2", p2),
            ("tone", tone),
            ("noise", noise),
            ("snap", snap),
            ("drive", drive),
            ("level", m.0),
            ("pan", m.1),
            ("send", m.2),
            ("choke", m.3),
        ] {
            self.kit.params.insert(k(id), v);
        }
        self.kit.pads[i] = name.into();
        self.kit.pattern[i] = parse_steps(steps);
        self
    }
    fn fx(self, drive: bool, comp: bool, rev_secs: f32) -> Self {
        self.set("bus.drive.on", drive as u8 as f32)
            .set("bus.comp.on", comp as u8 as f32)
            .set("rev.rt60", rev_secs)
    }
}

/// `X` accent, `x` normal, `o` ghost, anything else off. Spaces are ignored.
fn parse_steps(s: &str) -> Vec<u8> {
    let mut v: Vec<u8> = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            'X' => 127,
            'x' => 100,
            'o' => 55,
            _ => 0,
        })
        .collect();
    v.resize(STEPS, 0);
    v
}

pub fn factory() -> Vec<Kit> {
    vec![
        Builder::new("Analog Classic", "Electro", 108.0, 0.0)
            .fx(false, true, 1.4)
            .pad(0, "BOOM", (M_KICK, 0.0, 1.1, 0.32, 0.45, 0.1, 0.0, 0.25, 0.1), (0.9, 0.0, 0.0, 0.0), "X... ..x. X... ....")
            .pad(1, "SNARE", (M_SNARE, 0.0, 0.32, 0.2, 0.35, 0.55, 0.6, 0.35, 0.0), (0.72, 0.0, 0.15, 0.0), ".... X... .... X...")
            .pad(2, "CLAP", (M_CLAP, 0.0, 0.35, 0.6, 0.45, 0.45, 0.2, 0.5, 0.0), (0.6, 0.1, 0.25, 0.0), ".... .... .... x...")
            .pad(3, "CL HAT", (M_HAT, 0.0, 0.05, 0.3, 0.5, 0.6, 0.1, 0.3, 0.0), (0.5, 0.25, 0.0, 1.0), "x.x. x.xo x.x. x.x.")
            .pad(4, "OP HAT", (M_HAT, 0.0, 0.42, 0.3, 0.5, 0.6, 0.1, 0.3, 0.0), (0.45, 0.25, 0.1, 1.0), ".... .... .... ..x.")
            .pad(5, "LO TOM", (M_TOM, -3.0, 0.5, 0.25, 0.4, 0.1, 0.1, 0.2, 0.0), (0.6, -0.35, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 5.0, 0.4, 0.25, 0.4, 0.1, 0.1, 0.2, 0.0), (0.55, 0.35, 0.15, 0.0), ".... .... .... ....")
            .pad(7, "COWBELL", (M_BELL, 0.0, 0.35, 0.48, 0.3, 0.45, 0.0, 0.2, 0.0), (0.42, -0.2, 0.1, 0.0), "..x. .... .... ....")
            .kit,
        Builder::new("Tight House", "House", 124.0, 0.1)
            .fx(true, true, 1.0)
            .set("bus.drive.mix", 0.25)
            .pad(0, "KICK", (M_KICK, 1.0, 0.42, 0.42, 0.25, 0.45, 0.05, 0.7, 0.15), (0.92, 0.0, 0.0, 0.0), "X... X... X... X...")
            .pad(1, "SNARE", (M_SNARE, 2.0, 0.26, 0.25, 0.3, 0.7, 0.7, 0.55, 0.1), (0.55, 0.0, 0.2, 0.0), ".... .... .... ....")
            .pad(2, "CLAP", (M_CLAP, 0.0, 0.3, 0.6, 0.35, 0.55, 0.3, 0.6, 0.0), (0.7, 0.0, 0.25, 0.0), ".... X... .... X...")
            .pad(3, "CL HAT", (M_HAT, 3.0, 0.045, 0.2, 0.6, 0.75, 0.35, 0.4, 0.0), (0.42, 0.2, 0.0, 1.0), "xoxo xoxo xoxo xoxo")
            .pad(4, "OP HAT", (M_HAT, 3.0, 0.3, 0.2, 0.6, 0.75, 0.35, 0.3, 0.0), (0.5, -0.15, 0.1, 1.0), "..x. ..x. ..x. ..x.")
            .pad(5, "LO TOM", (M_TOM, 0.0, 0.35, 0.3, 0.3, 0.3, 0.15, 0.4, 0.0), (0.5, -0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "RIM", (M_RIM, 0.0, 0.08, 0.5, 0.3, 0.5, 0.1, 0.5, 0.0), (0.45, 0.3, 0.2, 0.0), ".... ...x .... .x..")
            .pad(7, "SHAKER", (M_HAT, 9.0, 0.09, 0.0, 0.2, 0.9, 1.0, 0.0, 0.0), (0.3, 0.4, 0.0, 0.0), "..o. .o.o ..o. .o.o")
            .kit,
        Builder::new("Lo-Fi Dusty", "Hip Hop", 86.0, 0.32)
            .fx(true, true, 0.8)
            .set("bus.drive.drive", 6.0)
            .set("bus.drive.mix", 0.45)
            .pad(0, "KICK", (M_KICK, -2.0, 0.5, 0.3, 0.35, 0.6, 0.25, 0.3, 0.45), (0.85, 0.0, 0.0, 0.0), "X... ...x ..X. ....")
            .pad(1, "SNARE", (M_SNARE, -3.0, 0.38, 0.15, 0.7, 0.3, 0.45, 0.25, 0.4), (0.75, 0.0, 0.2, 0.0), ".... X... .... X..o")
            .pad(2, "RIM", (M_RIM, -4.0, 0.12, 0.6, 0.6, 0.35, 0.2, 0.4, 0.2), (0.4, 0.2, 0.1, 0.0), ".... .... ..o. ....")
            .pad(3, "CL HAT", (M_HAT, -5.0, 0.06, 0.4, 0.4, 0.3, 0.6, 0.2, 0.3), (0.38, -0.2, 0.0, 1.0), "x.xo x.x. x.xo x.x.")
            .pad(4, "OP HAT", (M_HAT, -5.0, 0.5, 0.4, 0.4, 0.3, 0.6, 0.2, 0.3), (0.35, -0.2, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "LO TOM", (M_TOM, -5.0, 0.45, 0.15, 0.3, 0.3, 0.3, 0.2, 0.3), (0.5, -0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 2.0, 0.35, 0.15, 0.3, 0.3, 0.3, 0.2, 0.3), (0.5, 0.3, 0.15, 0.0), ".... .... .... ....")
            .pad(7, "TICK", (M_FM, 12.0, 0.06, 0.4, 0.7, 0.8, 0.0, 0.1, 0.0), (0.3, 0.45, 0.2, 0.0), ".... ..o. .... ..o.")
            .kit,
        Builder::new("Trap Boom", "Trap", 140.0, 0.0)
            .fx(false, true, 1.6)
            .pad(0, "808", (M_KICK, -5.0, 1.8, 0.28, 0.5, 0.3, 0.0, 0.35, 0.3), (0.9, 0.0, 0.0, 0.0), "X... .... ..X. ..x.")
            .pad(1, "SNARE", (M_SNARE, 3.0, 0.28, 0.3, 0.25, 0.7, 0.75, 0.6, 0.15), (0.7, 0.0, 0.25, 0.0), ".... .... X... ....")
            .pad(2, "CLAP", (M_CLAP, 2.0, 0.35, 0.7, 0.5, 0.55, 0.3, 0.6, 0.0), (0.6, 0.0, 0.3, 0.0), ".... .... X... ....")
            .pad(3, "CL HAT", (M_HAT, 4.0, 0.04, 0.3, 0.55, 0.8, 0.3, 0.4, 0.0), (0.42, 0.15, 0.0, 1.0), "x.x. xxx. x.x. xoxx")
            .pad(4, "OP HAT", (M_HAT, 4.0, 0.35, 0.3, 0.55, 0.8, 0.3, 0.3, 0.0), (0.4, -0.15, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "LO TOM", (M_TOM, -2.0, 0.5, 0.4, 0.35, 0.2, 0.1, 0.3, 0.0), (0.5, -0.3, 0.2, 0.0), ".... .... .... ....")
            .pad(6, "HI TOM", (M_TOM, 4.0, 0.4, 0.4, 0.35, 0.2, 0.1, 0.3, 0.0), (0.5, 0.3, 0.2, 0.0), ".... .... .... ....")
            .pad(7, "PERC", (M_RIM, 5.0, 0.15, 0.7, 0.2, 0.6, 0.1, 0.4, 0.0), (0.35, 0.4, 0.3, 0.0), "...x .... .... .x..")
            .kit,
        Builder::new("Industrial", "Techno", 132.0, 0.0)
            .fx(true, true, 2.4)
            .set("bus.drive.drive", 9.0)
            .set("bus.drive.mix", 0.5)
            .pad(0, "KICK", (M_KICK, -1.0, 0.55, 0.5, 0.2, 0.85, 0.4, 0.8, 0.7), (0.85, 0.0, 0.05, 0.0), "X... X... X... X..x")
            .pad(1, "SNARE", (M_SNARE, -6.0, 0.45, 0.4, 0.3, 0.2, 0.85, 0.7, 0.8), (0.6, 0.0, 0.35, 0.0), ".... X... .... X...")
            .pad(2, "CLANG", (M_BELL, -7.0, 0.6, 0.83, 0.7, 0.4, 0.3, 0.6, 0.5), (0.4, -0.4, 0.35, 0.0), ".... ...x .... ....")
            .pad(3, "CL HAT", (M_HAT, -2.0, 0.07, 0.8, 0.9, 0.55, 0.2, 0.5, 0.4), (0.45, 0.3, 0.05, 1.0), "..x. ..x. ..x. ..x.")
            .pad(4, "RIDE", (M_HAT, -6.0, 1.2, 0.9, 0.95, 0.45, 0.1, 0.4, 0.2), (0.32, -0.3, 0.15, 1.0), "x.x. x.x. x.x. x.x.")
            .pad(5, "ZAP", (M_FM, -12.0, 0.3, 0.6, 0.35, 0.6, 0.0, 0.8, 0.3), (0.5, -0.3, 0.2, 0.0), ".... .... ..x. ....")
            .pad(6, "METAL", (M_FM, 7.0, 0.25, 0.9, 0.93, 0.5, 0.1, 0.2, 0.4), (0.35, 0.35, 0.3, 0.0), "...x .... .x.. ...x")
            .pad(7, "NOISE", (M_CLAP, -4.0, 0.6, 0.0, 0.3, 0.3, 1.0, 0.2, 0.6), (0.3, 0.0, 0.4, 0.0), ".... .... .... ....")
            .kit,
        Builder::new("Electro Zap", "Electro", 128.0, 0.05)
            .fx(false, true, 1.2)
            .pad(0, "KICK", (M_KICK, 0.0, 0.6, 0.55, 0.3, 0.25, 0.0, 0.5, 0.2), (0.88, 0.0, 0.0, 0.0), "X... ..X. ..X. ....")
            .pad(1, "SNARE", (M_SNARE, 4.0, 0.25, 0.35, 0.3, 0.75, 0.65, 0.55, 0.1), (0.65, 0.0, 0.2, 0.0), ".... X... .... X...")
            .pad(2, "ZAP", (M_FM, 0.0, 0.22, 0.45, 0.2, 0.7, 0.0, 0.95, 0.0), (0.55, 0.3, 0.3, 0.0), ".... .... .x.. ...x")
            .pad(3, "CL HAT", (M_HAT, 6.0, 0.035, 0.2, 0.5, 0.9, 0.2, 0.3, 0.0), (0.4, 0.2, 0.0, 1.0), "xxxx xxxx xxxx xxxx")
            .pad(4, "OP HAT", (M_HAT, 6.0, 0.25, 0.2, 0.5, 0.9, 0.2, 0.3, 0.0), (0.4, -0.2, 0.1, 1.0), ".... .... .... ....")
            .pad(5, "BLIP", (M_FM, 12.0, 0.1, 0.3, 0.5, 0.9, 0.0, 0.6, 0.0), (0.4, -0.35, 0.3, 0.0), "..x. .... x... ..x.")
            .pad(6, "LASER", (M_FM, 7.0, 0.35, 0.8, 0.6, 0.4, 0.0, 1.0, 0.1), (0.35, 0.4, 0.35, 0.0), ".... .... .... ..x.")
            .pad(7, "COWBELL", (M_BELL, 2.0, 0.3, 0.48, 0.25, 0.5, 0.0, 0.2, 0.0), (0.38, 0.2, 0.15, 0.0), ".x.. .... .x.. ....")
            .kit,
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
            .kit,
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
            .kit,
    ]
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
            assert_eq!(k.pattern.len(), PADS);
        }
    }

    #[test]
    fn capture_then_apply_round_trips() {
        let params = Params::new().unwrap();
        let shared = Shared::default();
        let kits = factory();
        apply(&params, &shared, &kits[1]);
        let names: Vec<String> = kits[1].pads.clone();
        let snap = capture(&params, &shared, &names, "copy");
        apply(&params, &shared, &kits[0]);
        apply(&params, &shared, &snap);
        assert_eq!(shared.pattern(), kits[1].pattern);
        assert!((params.bpm.get() - 124.0).abs() < 1e-3);
    }
}
