//! Drumforge — an eight-voice synthesized drum machine.
//! Audio: Soniclaw. UI: crug.
//!
//! The library holds the drum engine, sequencer, parameters, kits and (with the
//! `gui` feature) the interface. The `drumforge` binary is the desktop app.

#![allow(clippy::needless_range_loop)]

#[cfg(feature = "standalone")]
pub mod audio;
pub mod dsp;
pub mod kits;
pub mod params;
pub mod render;
#[cfg(feature = "standalone")]
pub mod ui;
