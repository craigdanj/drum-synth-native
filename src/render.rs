//! Offline rendering: single hits and pattern loops to WAV, no audio hardware needed.

use crate::dsp::voice::{render_hit, Settings};
use crate::dsp::{build_engine, shared::Shared};
use crate::params::{Params, STEPS};
use soniclaw::core::ProcessSpec;
use std::sync::Arc;

pub const SR: u32 = 48_000;

/// One hit of pad `pad` at full velocity, mono.
pub fn render_pad(params: &Params, pad: usize) -> Vec<f32> {
    let s = Settings::from(&params.voices[pad]);
    let mut out = render_hit(s, 1.0, SR as f32, 8.0);
    // exported one-shots are normalised to -0.3 dBFS; pad level only matters in the mix
    normalise(&mut out, 0.966);
    out
}

pub fn normalise(x: &mut [f32], target: f32) {
    let peak = x.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 1e-6 {
        let g = target / peak;
        x.iter_mut().for_each(|s| *s *= g);
    }
}

/// `bars` loops of the current pattern through the full mix, plus the reverb tail.
/// Interleaved stereo.
pub fn render_loop(
    params: &Arc<Params>,
    pattern: &[Vec<u8>],
    bars: usize,
) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
    let shared = Arc::new(Shared::default());
    shared.set_pattern(pattern);
    let mut engine = build_engine(params, &shared, None, true)?;
    engine.prepare(ProcessSpec {
        sample_rate: SR as f64,
        max_block_frames: 256,
        channels: 2,
    })?;
    let bpm = params.bpm.get() as f64;
    let bar_secs = 60.0 / bpm * STEPS as f64 / 4.0;
    let total = (bar_secs * bars as f64 * SR as f64) as usize;
    let mut out = vec![0.0f32; total * 2];
    let mut pos = 0;
    while pos < total {
        let n = 256.min(total - pos);
        engine.process(&mut out[pos * 2..(pos + n) * 2], &[])?;
        pos += n;
    }
    Ok(out)
}

pub fn write_wav(path: &std::path::Path, channels: u16, samples: &[f32]) -> Result<(), Box<dyn std::error::Error>> {
    soniclaw::io::write_wav(path, SR, channels, samples)?;
    Ok(())
}
