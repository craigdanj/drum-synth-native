//! The desktop app: an eframe window around [`App`], with audio devices and MIDI.

use super::{install_theme, App};
use crate::audio::Audio;
use crate::dsp::shared::Shared;
use crate::params::Params;
use std::sync::Arc;

pub struct Options {
    pub params: Arc<Params>,
    pub device: Option<usize>,
    pub midi: Option<usize>,
    pub no_audio: bool,
    /// Save a PPM screenshot after a few frames and quit.
    pub screenshot: Option<String>,
    pub kit: Option<String>,
    /// Start the sequencer straight away.
    pub play: bool,
    /// Select this pad (1–8) at start-up.
    pub pad: Option<usize>,
}

struct Window {
    app: App,
    screenshot: Option<String>,
}

pub fn run(o: Options) -> Result<(), Box<dyn std::error::Error>> {
    let shared = Arc::new(Shared::default());
    let mut audio = Audio::new(o.params.clone(), shared.clone());
    audio.start(o.device, !o.no_audio);
    let mut message = String::new();
    if o.midi.is_some() {
        if let Err(e) = audio.connect_midi(o.midi) {
            message = format!("MIDI: {e}");
        }
    }
    let mut app = App::new(o.params, shared, audio, o.kit.as_deref());
    app.message = message;
    if let Some(p) = o.pad {
        app.selected = p.clamp(1, crate::params::PADS) - 1;
    }
    if o.play {
        app.set_playing(true);
    }
    let win = Window {
        app,
        screenshot: o.screenshot,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([super::WIDTH, super::HEIGHT])
            .with_min_inner_size([1320.0, 860.0])
            .with_title("Drumforge"),
        ..Default::default()
    };
    eframe::run_native(
        "Drumforge",
        options,
        Box::new(|cc| {
            install_theme(&cc.egui_ctx);
            Ok(Box::new(win))
        }),
    )?;
    Ok(())
}

impl eframe::App for Window {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.show(root);
        if let Some(path) = &self.screenshot {
            if self.app.frame == 45 {
                let path = path.clone();
                root.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                    move |img| {
                        let [w, h] = img.resolution();
                        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                        for px in img.pixels() {
                            out.extend_from_slice(&[px.r(), px.g(), px.b()]);
                        }
                        let _ = std::fs::write(&path, out);
                        std::process::exit(0);
                    },
                )));
            }
        }
    }
}
