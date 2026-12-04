//! Lock-free state shared between the UI and the audio thread.
//!
//! Patterns live here as atomics so the UI can edit steps while the sequencer
//! plays them; telemetry (playheads, levels, peaks) flows back. Samples sit
//! behind a mutex that the audio thread only ever `try_lock`s.

use super::pad::{Locks, Sample};
use crate::params::*;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Step condition: play only while FILL is held.
pub const COND_FILL: u8 = 100;
/// Step condition: play only while FILL is *not* held.
pub const COND_NOT_FILL: u8 = 101;

/// One sequencer step, packed into 64 bits.
///
/// `vel` 0..=127 (0 = off) · `cond` 0 = always, 1..=99 = probability %,
/// [`COND_FILL`], [`COND_NOT_FILL`] · `ratchet` 1..=4 hits per step ·
/// `locks` 0 = none, 1..=255 = locked value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub vel: u8,
    pub cond: u8,
    pub ratchet: u8,
    pub locks: [u8; 4],
}

impl Step {
    pub fn on(vel: u8) -> Self {
        Self {
            vel,
            ..Default::default()
        }
    }
    pub fn pack(self) -> u64 {
        self.vel as u64
            | (self.cond as u64) << 8
            | (self.ratchet as u64) << 16
            | (self.locks[0] as u64) << 24
            | (self.locks[1] as u64) << 32
            | (self.locks[2] as u64) << 40
            | (self.locks[3] as u64) << 48
    }
    pub fn unpack(v: u64) -> Self {
        Self {
            vel: v as u8,
            cond: (v >> 8) as u8,
            ratchet: (v >> 16) as u8,
            locks: [(v >> 24) as u8, (v >> 32) as u8, (v >> 40) as u8, (v >> 48) as u8],
        }
    }
    pub fn ratchets(&self) -> u32 {
        self.ratchet.clamp(1, 4) as u32
    }
    pub fn lock_values(&self) -> Locks {
        Locks(self.locks.map(|l| if l == 0 { None } else { Some((l - 1) as f32 / 254.0) }))
    }
    pub fn lock_byte(v: f32) -> u8 {
        1 + (v.clamp(0.0, 1.0) * 254.0).round() as u8
    }
}

#[cfg(feature = "standalone")]
pub type MidiOut = soniclaw::midi::output::Sender;

pub struct Shared {
    steps: Vec<AtomicU64>,
    pat_len: [AtomicU8; PATTERNS],
    /// 0 = follow the pattern length.
    track_len: [[AtomicU8; PADS]; PATTERNS],
    chain: [AtomicU8; CHAIN_MAX],
    chain_len: AtomicU8,
    /// Pattern chosen in the UI (queued: takes over at the end of the bar).
    queued: AtomicU8,
    // --- audio → UI
    playing_pattern: AtomicU8,
    chain_pos: AtomicU8,
    global_step: AtomicI32,
    track_step: [AtomicI32; PADS],
    levels: [AtomicU32; PADS],
    pad_out: [[AtomicU32; 2]; PADS],
    peak: [AtomicU32; 2],
    duck: AtomicU32,
    /// Sample frames processed since start (MIDI output clock).
    pub frames: AtomicU64,
    // --- samples
    samples: [Mutex<Option<Arc<Sample>>>; PADS],
    // --- MIDI learn: cc → parameter index + 1 (0 = unmapped)
    cc_map: [AtomicU16; 128],
    learn: AtomicI32,
    learned: AtomicI32,
    #[cfg(feature = "standalone")]
    pub midi_out: Mutex<Option<MidiOut>>,
    // --- plugin: follow the host's transport
    /// Set by the plugin: play, tempo and position follow the host when it plays.
    pub host_clock: AtomicBool,
    /// Tempo the sequencer is following from the host (0 = not following).
    host_tempo: AtomicU32,
    // --- names (shared so a plugin can save them with its state)
    names: Mutex<(u32, Vec<String>, String)>,
}

fn max_into(a: &AtomicU32, v: f32) {
    if v > f32::from_bits(a.load(Relaxed)) {
        a.store(v.to_bits(), Relaxed);
    }
}

fn si(pat: usize, pad: usize, step: usize) -> usize {
    (pat * PADS + pad) * MAX_STEPS + step
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            steps: (0..PATTERNS * PADS * MAX_STEPS).map(|_| AtomicU64::new(0)).collect(),
            pat_len: std::array::from_fn(|_| AtomicU8::new(16)),
            track_len: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU8::new(0))),
            chain: std::array::from_fn(|_| AtomicU8::new(0)),
            chain_len: AtomicU8::new(1),
            queued: AtomicU8::new(0),
            playing_pattern: AtomicU8::new(0),
            chain_pos: AtomicU8::new(0),
            global_step: AtomicI32::new(-1),
            track_step: std::array::from_fn(|_| AtomicI32::new(-1)),
            levels: std::array::from_fn(|_| AtomicU32::new(0)),
            pad_out: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))),
            peak: std::array::from_fn(|_| AtomicU32::new(0)),
            duck: AtomicU32::new(0),
            frames: AtomicU64::new(0),
            samples: std::array::from_fn(|_| Mutex::new(None)),
            cc_map: std::array::from_fn(|_| AtomicU16::new(0)),
            learn: AtomicI32::new(-1),
            learned: AtomicI32::new(-1),
            #[cfg(feature = "standalone")]
            midi_out: Mutex::new(None),
            host_clock: AtomicBool::new(false),
            host_tempo: AtomicU32::new(0),
            names: Mutex::new((0, vec![], String::new())),
        }
    }
}

/// A full copy of the sequencer state (kits, undo, copy/paste).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Song {
    pub patterns: Vec<PatternData>,
    #[serde(default)]
    pub chain: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PatternData {
    pub length: u8,
    pub tracks: Vec<TrackData>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackData {
    /// 0 = follow the pattern length.
    #[serde(default)]
    pub length: u8,
    /// Packed [`Step`]s.
    pub steps: Vec<u64>,
}

impl TrackData {
    pub fn empty() -> Self {
        Self {
            length: 0,
            steps: vec![0; MAX_STEPS],
        }
    }
}

impl PatternData {
    pub fn empty() -> Self {
        Self {
            length: 16,
            tracks: (0..PADS).map(|_| TrackData::empty()).collect(),
        }
    }
}

impl Song {
    pub fn empty() -> Self {
        Self {
            patterns: (0..PATTERNS).map(|_| PatternData::empty()).collect(),
            chain: vec![0],
        }
    }
}

impl Shared {
    // ---------------------------------------------------------------- steps
    pub fn step(&self, pat: usize, pad: usize, step: usize) -> Step {
        Step::unpack(self.steps[si(pat, pad, step)].load(Relaxed))
    }
    pub fn set_step(&self, pat: usize, pad: usize, step: usize, s: Step) {
        self.steps[si(pat, pad, step)].store(s.pack(), Relaxed);
    }
    pub fn pattern_len(&self, pat: usize) -> usize {
        self.pat_len[pat].load(Relaxed).clamp(1, MAX_STEPS as u8) as usize
    }
    pub fn set_pattern_len(&self, pat: usize, len: usize) {
        self.pat_len[pat].store(len.clamp(1, MAX_STEPS) as u8, Relaxed);
    }
    /// The track's own length setting (0 = follow the pattern).
    pub fn track_len_setting(&self, pat: usize, pad: usize) -> usize {
        self.track_len[pat][pad].load(Relaxed) as usize
    }
    pub fn set_track_len(&self, pat: usize, pad: usize, len: usize) {
        self.track_len[pat][pad].store(len.min(MAX_STEPS) as u8, Relaxed);
    }
    /// Effective track length.
    pub fn track_len(&self, pat: usize, pad: usize) -> usize {
        match self.track_len_setting(pat, pad) {
            0 => self.pattern_len(pat),
            n => n,
        }
    }

    pub fn clear_pattern(&self, pat: usize) {
        for pad in 0..PADS {
            self.clear_track(pat, pad);
        }
    }
    pub fn clear_track(&self, pat: usize, pad: usize) {
        for s in 0..MAX_STEPS {
            self.set_step(pat, pad, s, Step::default());
        }
    }

    // ------------------------------------------------------- whole-song copies
    pub fn pattern_data(&self, pat: usize) -> PatternData {
        PatternData {
            length: self.pattern_len(pat) as u8,
            tracks: (0..PADS).map(|pad| self.track_data(pat, pad)).collect(),
        }
    }
    pub fn track_data(&self, pat: usize, pad: usize) -> TrackData {
        TrackData {
            length: self.track_len_setting(pat, pad) as u8,
            steps: (0..MAX_STEPS).map(|s| self.steps[si(pat, pad, s)].load(Relaxed)).collect(),
        }
    }
    pub fn set_pattern_data(&self, pat: usize, d: &PatternData) {
        self.set_pattern_len(pat, d.length as usize);
        for pad in 0..PADS {
            match d.tracks.get(pad) {
                Some(t) => self.set_track_data(pat, pad, t),
                None => {
                    self.clear_track(pat, pad);
                    self.set_track_len(pat, pad, 0);
                }
            }
        }
    }
    pub fn set_track_data(&self, pat: usize, pad: usize, t: &TrackData) {
        self.set_track_len(pat, pad, t.length as usize);
        for s in 0..MAX_STEPS {
            self.steps[si(pat, pad, s)].store(t.steps.get(s).copied().unwrap_or(0), Relaxed);
        }
    }
    pub fn song(&self) -> Song {
        Song {
            patterns: (0..PATTERNS).map(|p| self.pattern_data(p)).collect(),
            chain: self.chain(),
        }
    }
    pub fn set_song(&self, s: &Song) {
        for p in 0..PATTERNS {
            match s.patterns.get(p) {
                Some(d) => self.set_pattern_data(p, d),
                None => self.set_pattern_data(p, &PatternData::empty()),
            }
        }
        self.set_chain(if s.chain.is_empty() { &[0] } else { &s.chain });
    }

    // ---------------------------------------------------------------- chain
    pub fn chain(&self) -> Vec<u8> {
        let n = self.chain_count();
        (0..n).map(|i| self.chain[i].load(Relaxed).min(PATTERNS as u8 - 1)).collect()
    }
    pub fn set_chain(&self, c: &[u8]) {
        let n = c.len().clamp(1, CHAIN_MAX);
        for i in 0..CHAIN_MAX {
            self.chain[i].store(c.get(i).copied().unwrap_or(0).min(PATTERNS as u8 - 1), Relaxed);
        }
        self.chain_len.store(n as u8, Relaxed);
    }
    pub fn chain_at(&self, i: usize) -> usize {
        let n = self.chain_count();
        self.chain[i % n].load(Relaxed).min(PATTERNS as u8 - 1) as usize
    }
    pub fn chain_count(&self) -> usize {
        self.chain_len.load(Relaxed).clamp(1, CHAIN_MAX as u8) as usize
    }

    // ------------------------------------------------------ pattern selection
    pub fn queued(&self) -> usize {
        (self.queued.load(Relaxed) as usize).min(PATTERNS - 1)
    }
    pub fn set_queued(&self, p: usize) {
        self.queued.store(p.min(PATTERNS - 1) as u8, Relaxed);
    }
    pub fn playing_pattern(&self) -> usize {
        (self.playing_pattern.load(Relaxed) as usize).min(PATTERNS - 1)
    }
    pub fn chain_pos(&self) -> usize {
        self.chain_pos.load(Relaxed) as usize
    }

    // ---------------------------------------------------------- audio side
    pub(crate) fn publish_position(&self, pattern: usize, chain_pos: usize, global: i32) {
        self.playing_pattern.store(pattern as u8, Relaxed);
        self.chain_pos.store(chain_pos as u8, Relaxed);
        self.global_step.store(global, Relaxed);
    }
    pub(crate) fn set_track_step(&self, pad: usize, s: i32) {
        self.track_step[pad].store(s, Relaxed);
    }
    pub(crate) fn add_level(&self, pad: usize, v: f32) {
        max_into(&self.levels[pad], v)
    }
    pub(crate) fn add_pad_out(&self, pad: usize, l: f32, r: f32) {
        max_into(&self.pad_out[pad][0], l);
        max_into(&self.pad_out[pad][1], r);
    }
    pub(crate) fn add_peak(&self, l: f32, r: f32) {
        max_into(&self.peak[0], l);
        max_into(&self.peak[1], r);
    }
    pub(crate) fn set_duck(&self, g: f32) {
        max_into(&self.duck, 1.0 - g)
    }
    /// The pad's sample, if one is loaded and the UI isn't swapping it this instant.
    pub(crate) fn try_sample(&self, pad: usize) -> Option<Arc<Sample>> {
        self.samples[pad].try_lock().ok().and_then(|s| s.clone())
    }

    // ------------------------------------------------------------- UI side
    pub fn global_step(&self) -> i32 {
        self.global_step.load(Relaxed)
    }
    pub fn track_step(&self, pad: usize) -> i32 {
        self.track_step[pad].load(Relaxed)
    }
    pub fn take_level(&self, pad: usize) -> f32 {
        f32::from_bits(self.levels[pad].swap(0, Relaxed))
    }
    pub fn take_pad_out(&self, pad: usize) -> (f32, f32) {
        (
            f32::from_bits(self.pad_out[pad][0].swap(0, Relaxed)),
            f32::from_bits(self.pad_out[pad][1].swap(0, Relaxed)),
        )
    }
    pub fn take_peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak[0].swap(0, Relaxed)),
            f32::from_bits(self.peak[1].swap(0, Relaxed)),
        )
    }
    /// Deepest sidechain gain reduction since the last call (0..1).
    pub fn take_duck(&self) -> f32 {
        f32::from_bits(self.duck.swap(0, Relaxed))
    }
    /// Install or remove a pad's sample. Returns the previous one so the caller
    /// (not the audio thread) frees it.
    pub fn set_sample(&self, pad: usize, s: Option<Arc<Sample>>) -> Option<Arc<Sample>> {
        let mut g = self.samples[pad].lock().unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *g, s)
    }
    pub fn sample(&self, pad: usize) -> Option<Arc<Sample>> {
        self.samples[pad].lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // ---------------------------------------------------------- host tempo
    pub(crate) fn set_host_tempo(&self, bpm: f32) {
        self.host_tempo.store(bpm.to_bits(), Relaxed);
    }
    /// The host tempo being followed, if the sequencer is following a host right now.
    pub fn host_tempo(&self) -> Option<f32> {
        let t = f32::from_bits(self.host_tempo.load(Relaxed));
        (t > 0.0).then_some(t)
    }

    // --------------------------------------------------------------- names
    /// Pad names and kit name, with a version that changes on every set.
    pub fn names(&self) -> (u32, Vec<String>, String) {
        self.names.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn names_version(&self) -> u32 {
        self.names.lock().unwrap_or_else(|e| e.into_inner()).0
    }
    pub fn set_names(&self, pads: &[String], kit: &str) {
        let mut g = self.names.lock().unwrap_or_else(|e| e.into_inner());
        if g.1 != pads || g.2 != kit {
            g.0 = g.0.wrapping_add(1);
            g.1 = pads.to_vec();
            g.2 = kit.to_string();
        }
    }

    // ------------------------------------------------------------ MIDI learn
    /// Arm learning for parameter `index`; the next CC received maps to it.
    pub fn learn(&self, index: Option<usize>) {
        self.learn.store(index.map(|i| i as i32).unwrap_or(-1), Relaxed);
    }
    pub fn learning(&self) -> Option<usize> {
        let v = self.learn.load(Relaxed);
        (v >= 0).then_some(v as usize)
    }
    /// The parameter index most recently learned (for the UI's message).
    pub fn take_learned(&self) -> Option<usize> {
        let v = self.learned.swap(-1, Relaxed);
        (v >= 0).then_some(v as usize)
    }
    pub fn cc_target(&self, cc: u8) -> Option<usize> {
        match self.cc_map[cc as usize & 127].load(Relaxed) {
            0 => None,
            n => Some(n as usize - 1),
        }
    }
    pub fn map_cc(&self, cc: u8, index: Option<usize>) {
        self.cc_map[cc as usize & 127].store(index.map(|i| i as u16 + 1).unwrap_or(0), Relaxed);
    }
    /// Remove every mapping to parameter `index`.
    pub fn unmap(&self, index: usize) {
        for m in &self.cc_map {
            if m.load(Relaxed) as usize == index + 1 {
                m.store(0, Relaxed);
            }
        }
    }
    pub fn cc_for(&self, index: usize) -> Option<u8> {
        self.cc_map.iter().position(|m| m.load(Relaxed) as usize == index + 1).map(|c| c as u8)
    }
    pub fn mappings(&self) -> Vec<(u8, usize)> {
        (0..128u8).filter_map(|c| self.cc_target(c).map(|i| (c, i))).collect()
    }
    /// Audio/MIDI side: a CC arrived. Returns the target to set, if any.
    pub(crate) fn on_cc(&self, cc: u8) -> Option<usize> {
        let l = self.learn.swap(-1, Relaxed);
        if l >= 0 {
            // one controller per parameter
            self.unmap(l as usize);
            self.map_cc(cc, Some(l as usize));
            self.learned.store(l, Relaxed);
            return None;
        }
        self.cc_target(cc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_packing_round_trips() {
        let s = Step {
            vel: 101,
            cond: COND_FILL,
            ratchet: 3,
            locks: [0, 1, 128, 255],
        };
        assert_eq!(Step::unpack(s.pack()), s);
        let l = s.lock_values();
        assert_eq!(l.0[0], None);
        assert_eq!(l.0[1], Some(0.0));
        assert_eq!(l.0[3], Some(1.0));
    }

    #[test]
    fn song_round_trips() {
        let sh = Shared::default();
        sh.set_step(2, 5, 31, Step::on(90));
        sh.set_track_len(2, 5, 12);
        sh.set_pattern_len(1, 24);
        sh.set_chain(&[0, 0, 1, 2]);
        let song = sh.song();
        let other = Shared::default();
        other.set_song(&song);
        assert_eq!(other.song(), song);
        assert_eq!(other.track_len(2, 5), 12);
        assert_eq!(other.track_len(2, 4), 16);
    }

    #[test]
    fn learn_maps_next_cc() {
        let sh = Shared::default();
        sh.learn(Some(7));
        assert_eq!(sh.on_cc(21), None);
        assert_eq!(sh.on_cc(21), Some(7));
        assert_eq!(sh.cc_for(7), Some(21));
        assert_eq!(sh.take_learned(), Some(7));
    }
}
