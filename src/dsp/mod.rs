//! Audio graph: `Kit (pads + sequencer + sends) → Drive → Compressor → Master`.
//! The bus effects are Soniclaw `AutomatedEffect`s sharing the app's parameters.

pub mod delay;
pub mod kit;
pub mod pad;
pub mod shared;
pub mod voice;

use crate::params::{on, Params, P, BUS_KINDS, BUS_PREFIX};
use shared::Shared;
use soniclaw::core::{
    AudioBuffer, AudioProcessor, Error, ProcessContext, ProcessSpec, SmoothedValue,
};
use soniclaw::dsp::AutomatedEffect;
use soniclaw::engine::Engine;
use std::sync::Arc;

/// Stereo frames copied to the UI for the scope.
pub type TapProducer = rtrb::Producer<[f32; 2]>;
pub type TapConsumer = rtrb::Consumer<[f32; 2]>;

/// A bus effect that can be switched in and out without rebuilding the graph.
struct BusSlot {
    fx: AutomatedEffect,
    on: P,
    was_on: bool,
}

impl AudioProcessor for BusSlot {
    fn prepare(&mut self, spec: ProcessSpec) -> Result<(), Error> {
        self.fx.prepare(spec)
    }
    fn reset(&mut self) {
        self.fx.reset();
    }
    fn process(&mut self, buffer: &mut AudioBuffer<'_>, context: &ProcessContext<'_>) {
        let is_on = on(&self.on);
        if is_on {
            if !self.was_on {
                self.fx.reset();
            }
            self.fx.process(buffer, context);
        }
        self.was_on = is_on;
    }
    fn latency_frames(&self) -> usize {
        self.fx.latency_frames()
    }
}

/// Volume, safety clip, peak metering and the UI tap.
struct Master {
    volume: P,
    smooth: SmoothedValue,
    shared: Arc<Shared>,
    tap: Option<TapProducer>,
}

impl AudioProcessor for Master {
    fn prepare(&mut self, spec: ProcessSpec) -> Result<(), Error> {
        self.smooth = SmoothedValue::new(self.volume.get(), (spec.sample_rate * 0.02) as usize);
        Ok(())
    }
    fn reset(&mut self) {}
    fn process(&mut self, buffer: &mut AudioBuffer<'_>, _: &ProcessContext<'_>) {
        let ch = buffer.channels();
        let v = self.volume.get();
        self.smooth.set_target(v * v);
        let (mut pl, mut pr) = (0.0f32, 0.0f32);
        for f in buffer.samples_mut().chunks_exact_mut(ch) {
            let g = self.smooth.next_value();
            for s in f.iter_mut() {
                // gentle soft-clip above ~-3 dBFS so stacked hits can't hard-clip harshly
                let x = *s * g;
                *s = if x.abs() < 0.7 {
                    x
                } else {
                    x.signum() * (0.7 + 0.3 * ((x.abs() - 0.7) / 0.3).tanh())
                };
            }
            let (l, r) = (f[0], f[ch.min(2) - 1]);
            pl = pl.max(l.abs());
            pr = pr.max(r.abs());
            if let Some(t) = &mut self.tap {
                let _ = t.push([l, r]);
            }
        }
        self.shared.add_peak(pl, pr);
    }
}

/// Build a fresh, unprepared engine. Effects reuse the app's parameter handles
/// so state survives device restarts.
pub fn build_engine(
    params: &Arc<Params>,
    shared: &Arc<Shared>,
    tap: Option<TapProducer>,
    force_play: bool,
) -> Result<Engine, Error> {
    let mut engine = Engine::default();
    engine.push(kit::Kit::new(params.clone(), shared.clone(), force_play)?);
    for i in 0..2 {
        let mut fx = AutomatedEffect::new(BUS_KINDS[i], BUS_PREFIX[i])?;
        fx.reuse_parameters(&params.bus[i])?;
        engine.push(BusSlot {
            fx,
            on: params.bus_on[i].clone(),
            was_on: false,
        });
    }
    engine.push(Master {
        volume: params.volume.clone(),
        smooth: SmoothedValue::new(0.5, 960),
        shared: shared.clone(),
        tap,
    });
    Ok(engine)
}
