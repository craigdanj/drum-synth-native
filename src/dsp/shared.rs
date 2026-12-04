//! Lock-free state shared between the UI and the audio thread.
//!
//! The pattern lives here as atomics so the UI can edit steps while the
//! sequencer plays them; telemetry (playhead, pad levels, peaks) flows back.

use crate::params::{PADS, STEPS};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering::Relaxed};

pub struct Shared {
    /// `pattern[pad][step]` = velocity 0..=127 (0 = off).
    pattern: [[AtomicU8; STEPS]; PADS],
    step: AtomicI32,
    levels: [AtomicU32; PADS],
    peak: [AtomicU32; 2],
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            pattern: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU8::new(0))),
            step: AtomicI32::new(-1),
            levels: std::array::from_fn(|_| AtomicU32::new(0)),
            peak: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

fn max_into(a: &AtomicU32, v: f32) {
    if v > f32::from_bits(a.load(Relaxed)) {
        a.store(v.to_bits(), Relaxed);
    }
}

impl Shared {
    // --- pattern (both sides)
    pub fn step_vel(&self, pad: usize, step: usize) -> u8 {
        self.pattern[pad][step].load(Relaxed)
    }
    pub fn set_step(&self, pad: usize, step: usize, vel: u8) {
        self.pattern[pad][step].store(vel.min(127), Relaxed);
    }
    pub fn pattern(&self) -> Vec<Vec<u8>> {
        (0..PADS)
            .map(|p| (0..STEPS).map(|s| self.step_vel(p, s)).collect())
            .collect()
    }
    pub fn set_pattern(&self, rows: &[Vec<u8>]) {
        for p in 0..PADS {
            for s in 0..STEPS {
                let v = rows.get(p).and_then(|r| r.get(s)).copied().unwrap_or(0);
                self.set_step(p, s, v);
            }
        }
    }
    pub fn clear_pattern(&self) {
        self.set_pattern(&[]);
    }

    // --- audio side
    pub fn set_playhead(&self, s: i32) {
        self.step.store(s, Relaxed)
    }
    pub fn add_level(&self, pad: usize, v: f32) {
        max_into(&self.levels[pad], v)
    }
    pub fn add_peak(&self, l: f32, r: f32) {
        max_into(&self.peak[0], l);
        max_into(&self.peak[1], r);
    }

    // --- UI side
    pub fn playhead(&self) -> i32 {
        self.step.load(Relaxed)
    }
    pub fn take_level(&self, pad: usize) -> f32 {
        f32::from_bits(self.levels[pad].swap(0, Relaxed))
    }
    pub fn take_peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak[0].swap(0, Relaxed)),
            f32::from_bits(self.peak[1].swap(0, Relaxed)),
        )
    }
}
