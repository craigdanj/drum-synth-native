//! App settings that outlive a session: MIDI learn mappings, MIDI ports and
//! clock sync. Stored in `~/.drumforge/settings.json`.

use crate::dsp::shared::Shared;
use crate::params::Params;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct Settings {
    /// CC number → parameter id (ids survive parameter-order changes).
    #[serde(default)]
    pub midi_map: Vec<(u8, String)>,
    #[serde(default)]
    pub clock_sync: bool,
    #[serde(default)]
    pub midi_in: Option<String>,
    #[serde(default)]
    pub midi_out: Option<String>,
}

impl Settings {
    fn path() -> std::path::PathBuf {
        crate::kits::base_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }

    /// Load, change and save (several parts of the app share the file).
    pub fn update(f: impl FnOnce(&mut Self)) {
        let mut s = Self::load();
        f(&mut s);
        s.save();
    }

    /// Restore the MIDI learn mappings.
    pub fn apply_map(&self, params: &Params, shared: &Shared) {
        for (cc, id) in &self.midi_map {
            if let Some(i) = params.find(id).and_then(|p| params.index_of(p)) {
                shared.map_cc(*cc, Some(i));
            }
        }
    }

    /// Save if the learned mappings changed.
    pub fn sync_mappings(&mut self, params: &Params, shared: &Shared) {
        let now: Vec<(u8, String)> = shared
            .mappings()
            .into_iter()
            .filter_map(|(cc, i)| params.all.get(i).map(|p| (cc, p.info().id.to_string())))
            .collect();
        if now != self.midi_map {
            self.midi_map = now.clone();
            Self::update(|s| s.midi_map = now);
        }
    }
}
