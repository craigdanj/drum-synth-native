//! The desktop app: an eframe window around [`App`], with audio devices and MIDI.

use super::settings::Settings;
use super::{install_theme, App, Host};
use crate::audio::Audio;
use crate::dsp::shared::Shared;
use crate::params::Params;
use egui::Ui;
use std::sync::atomic::Ordering;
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
    /// Start on a page / editor tab (screenshots): mixer, layer-b, env, filter, sample, inserts, chance, ratchet, locks.
    pub view: Option<String>,
}

/// The desktop app's side of [`Host`]: audio devices, MIDI ports, MIDI clock.
pub struct StandaloneHost {
    pub audio: Audio,
    devices: Vec<String>,
    midi_ports: Vec<String>,
    midi_out_ports: Vec<String>,
}

impl StandaloneHost {
    pub fn new(audio: Audio) -> Self {
        Self {
            audio,
            devices: Audio::output_devices(),
            midi_ports: Audio::midi_ports(),
            midi_out_ports: Audio::midi_out_ports(),
        }
    }

    /// Reconnect the ports and clock setting saved last time.
    fn restore(&mut self, skip_midi_in: bool) {
        let s = Settings::load();
        self.audio.clock_sync.store(s.clock_sync, Ordering::Relaxed);
        if !skip_midi_in {
            if let Some(i) = s.midi_in.and_then(|n| self.midi_ports.iter().position(|p| *p == n)) {
                let _ = self.audio.connect_midi(Some(i));
            }
        }
        if let Some(i) = s.midi_out.and_then(|n| self.midi_out_ports.iter().position(|p| *p == n)) {
            let _ = self.audio.connect_midi_out(Some(i));
        }
    }
}

impl Host for StandaloneHost {
    fn hit(&mut self, pad: usize, velocity: f32) {
        self.audio.hit(pad, velocity);
    }
    fn panic(&mut self) {
        self.audio.panic();
    }
    fn status(&self) -> String {
        self.audio.status.clone()
    }
    fn clock_sync(&self) -> bool {
        self.audio.clock_sync.load(Ordering::Relaxed)
    }

    fn settings_ui(&mut self, ui: &mut Ui) -> Option<String> {
        let mut msg = None;
        let audio = &mut self.audio;
        ui.label(egui::RichText::new(&audio.status).weak());
        ui.add_space(6.0);
        let current = audio.device.and_then(|i| self.devices.get(i).cloned()).unwrap_or_else(|| "System default".into());
        let mut pick: Option<Option<usize>> = None;
        egui::ComboBox::from_label("Output").selected_text(current).width(260.0).show_ui(ui, |ui| {
            if ui.selectable_label(audio.device.is_none(), "System default").clicked() {
                pick = Some(None);
            }
            for (i, d) in self.devices.iter().enumerate() {
                if ui.selectable_label(audio.device == Some(i), d).clicked() {
                    pick = Some(Some(i));
                }
            }
        });
        if let Some(d) = pick {
            audio.start(d, true);
        }
        let port_combo = |ui: &mut Ui, label: &str, ports: &[String], cur: Option<usize>| -> Option<Option<usize>> {
            let mut pick = None;
            let name = cur.and_then(|i| ports.get(i).cloned()).unwrap_or_else(|| "None".into());
            egui::ComboBox::from_label(label).selected_text(name).width(260.0).show_ui(ui, |ui| {
                if ui.selectable_label(cur.is_none(), "None").clicked() {
                    pick = Some(None);
                }
                for (i, d) in ports.iter().enumerate() {
                    if ui.selectable_label(cur == Some(i), d).clicked() {
                        pick = Some(Some(i));
                    }
                }
            });
            pick
        };
        if let Some(m) = port_combo(ui, "MIDI input", &self.midi_ports, audio.midi_port) {
            msg = Some(match audio.connect_midi(m) {
                Ok(()) => "MIDI input connected".into(),
                Err(e) => format!("MIDI: {e}"),
            });
            let name = m.and_then(|i| self.midi_ports.get(i).cloned());
            Settings::update(|s| s.midi_in = name);
        }
        if let Some(m) = port_combo(ui, "MIDI output", &self.midi_out_ports, audio.midi_out_port) {
            msg = Some(match audio.connect_midi_out(m) {
                Ok(()) => "MIDI output connected: the sequencer plays on channel 10".into(),
                Err(e) => format!("MIDI out: {e}"),
            });
            let name = m.and_then(|i| self.midi_out_ports.get(i).cloned());
            Settings::update(|s| s.midi_out = name);
        }
        let mut sync = audio.clock_sync.load(Ordering::Relaxed);
        if ui.checkbox(&mut sync, "Follow MIDI clock (tempo, start, stop)").changed() {
            audio.clock_sync.store(sync, Ordering::Relaxed);
            Settings::update(|s| s.clock_sync = sync);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Restart audio").clicked() {
                audio.start(audio.device, true);
            }
            if ui.button("Refresh devices").clicked() {
                self.devices = Audio::output_devices();
                self.midi_ports = Audio::midi_ports();
                self.midi_out_ports = Audio::midi_out_ports();
            }
            if ui.button("Panic").clicked() {
                audio.panic();
            }
        });
        msg
    }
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
    let mut host = StandaloneHost::new(audio);
    host.restore(o.midi.is_some());
    // fresh shared state has no names, so App loads a kit (the one asked for, or the first)
    let mut app = App::new(o.params, shared, Box::new(host), Some(o.kit.as_deref().unwrap_or("Analog Classic")));
    app.message = message;
    if let Some(v) = &o.view {
        app.set_view(v);
    }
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
