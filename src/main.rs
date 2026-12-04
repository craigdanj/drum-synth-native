//! Drumforge — an eight-voice synthesized drum machine.
//! Audio: Soniclaw. UI: crug.

use drumforge::{audio, kits, params, render, ui};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1).cloned())
    };
    if args.iter().any(|a| a == "--list-devices") {
        for (i, n) in audio::Audio::output_devices().iter().enumerate() {
            println!("Audio {i}: {n}");
        }
        for (i, n) in audio::Audio::midi_ports().iter().enumerate() {
            println!("MIDI {i}: {n}");
        }
        return Ok(());
    }
    let params = Arc::new(params::Params::new()?);
    if let Some(path) = arg("--render") {
        // drumforge --render loop.wav|song.mid [--kit "Tight House"] [--bars 4] [--song]
        let all = kits::factory();
        let name = arg("--kit");
        let kit = match &name {
            Some(n) => all
                .iter()
                .find(|k| k.name.eq_ignore_ascii_case(n))
                .ok_or_else(|| format!("unknown kit {n:?}"))?,
            None => &all[0],
        };
        let shared = drumforge::dsp::shared::Shared::default();
        kits::apply(&params, &shared, kit);
        if args.iter().any(|a| a == "--song") {
            let _ = params.song.set(1.0);
        }
        let bars = arg("--bars").and_then(|b| b.parse().ok()).unwrap_or(4);
        if path.ends_with(".mid") {
            std::fs::write(&path, render::midi_file(&params, &shared, bars))?;
            println!("Wrote MIDI for {:?} to {path}", kit.name);
            return Ok(());
        }
        let audio = render::render_loop(&params, &shared, bars, None, 2.0)?;
        render::write_wav(std::path::Path::new(&path), 2, &audio)?;
        let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        println!(
            "Rendered {:?} to {path} ({:.1} s, peak {:.2})",
            kit.name,
            audio.len() as f32 / (2 * render::SR) as f32,
            peak
        );
        return Ok(());
    }
    ui::standalone::run(ui::standalone::Options {
        params,
        device: arg("--device").and_then(|s| s.parse().ok()),
        midi: arg("--midi").and_then(|s| s.parse().ok()),
        no_audio: args.iter().any(|a| a == "--no-audio"),
        screenshot: arg("--screenshot"),
        kit: arg("--kit"),
        play: args.iter().any(|a| a == "--play"),
        pad: arg("--pad").and_then(|s| s.parse().ok()),
        view: arg("--view"),
    })
}
