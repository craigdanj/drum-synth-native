//! Drumforge's interface, built with crug on egui.
//!
//! Two pages under one top bar:
//! * **PATTERN** — voice editor and pads, then the sequencer with the song chain.
//! * **MIXER** — channel strips, returns, sidechain, bus and master.

pub mod controls;
pub mod mixer;
pub mod seq;
pub mod settings;
pub mod standalone;
pub mod voice;

use crate::audio::Audio;
use crate::dsp::pad::Sample;
use crate::dsp::shared::{Shared, Song};
use crate::kits::{self, Kit, Sound};
use crate::params::*;
use crate::render;
use crug::prelude::*;
use egui::{Align, Color32, Key, Layout, Ui, Vec2};
use std::sync::Arc;

/// Design size of the interface in points.
pub const WIDTH: f32 = 1440.0;
pub const HEIGHT: f32 = 900.0;

/// One colour per pad.
pub const PAD_COLORS: [Color32; PADS] = [
    Color32::from_rgb(255, 128, 64),
    Color32::from_rgb(255, 196, 80),
    Color32::from_rgb(240, 110, 190),
    Color32::from_rgb(80, 210, 220),
    Color32::from_rgb(90, 170, 255),
    Color32::from_rgb(150, 120, 255),
    Color32::from_rgb(120, 220, 140),
    Color32::from_rgb(230, 230, 120),
];
pub const FX_COL: Color32 = Color32::from_rgb(110, 150, 255);

/// Keys 1–8 hit the pads.
const PAD_KEYS: [Key; PADS] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
];

pub fn install_theme(ctx: &egui::Context) {
    let theme = Theme::skeuomorphic().with_palette(Palette::graphite());
    theme.apply_to_egui(ctx);
    crug::set_theme(ctx, theme);
}

/// Everything undo/redo restores.
#[derive(Clone, PartialEq)]
struct State {
    values: Vec<f32>,
    song: Song,
    names: Vec<String>,
}

#[derive(Default)]
pub struct Windows {
    pub settings: bool,
    pub save_kit: bool,
    pub kits: bool,
    pub library: bool,
    pub save_sound: bool,
    pub export: bool,
    pub morph: bool,
}

struct Morph {
    target: usize,
    from: Vec<f32>,
    to: Vec<f32>,
    amount: f32,
}

pub struct App {
    pub params: Arc<Params>,
    pub shared: Arc<Shared>,
    pub audio: Audio,
    ctx: Option<egui::Context>,
    devices: Vec<String>,
    midi_ports: Vec<String>,
    midi_out_ports: Vec<String>,
    kits: Vec<Kit>,
    kit: usize,
    sounds: Vec<Sound>,
    sound_filter: String,
    pub pad_names: Vec<String>,
    pub selected: usize,
    pub page: usize,
    view: usize,
    voice_tab: usize,
    seq_mode: usize,
    clip: Option<seq::Clip>,
    lit: [f32; PADS],
    preview: voice::Preview,
    /// When the selected pad was last hit (for the waveform playhead).
    hit_at: Option<f64>,
    peak: [f32; 2],
    hold: [f32; 2],
    strip_levels: [[f32; 2]; PADS],
    duck: f32,
    pub windows: Windows,
    save_name: String,
    export_bars: f32,
    morph: Option<Morph>,
    undo: Vec<State>,
    redo: Vec<State>,
    current: Option<State>,
    /// Replaced samples, kept alive so the audio thread never frees one.
    graveyard: Vec<Arc<Sample>>,
    settings: settings::Settings,
    /// FILL held this frame (key or button).
    fill_held: bool,
    pub message: String,
    pub frame: u64,
    rng: u32,
}

impl App {
    pub fn new(params: Arc<Params>, shared: Arc<Shared>, audio: Audio, kit: Option<&str>) -> Self {
        let mut kits = kits::factory();
        kits.extend(kits::load_user(&kits::user_dir()));
        let kit_i = kit
            .and_then(|n| kits.iter().position(|k| k.name.eq_ignore_ascii_case(n)))
            .unwrap_or(0);
        let applied = kits::apply(&params, &shared, &kits[kit_i]);
        let mut sounds = kits::factory_sounds();
        sounds.extend(kits::load_sounds());
        let settings = settings::Settings::load();
        settings.apply(&params, &shared, &audio);
        Self {
            params,
            shared,
            audio,
            ctx: None,
            devices: Audio::output_devices(),
            midi_ports: Audio::midi_ports(),
            midi_out_ports: Audio::midi_out_ports(),
            kits,
            kit: kit_i,
            sounds,
            sound_filter: String::new(),
            pad_names: applied.names,
            selected: 0,
            page: 0,
            view: 0,
            voice_tab: 0,
            seq_mode: 0,
            clip: None,
            lit: [0.0; PADS],
            preview: voice::Preview::default(),
            hit_at: None,
            peak: [0.0; 2],
            hold: [0.0; 2],
            strip_levels: [[0.0; 2]; PADS],
            duck: 0.0,
            windows: Windows::default(),
            save_name: String::new(),
            export_bars: 4.0,
            morph: None,
            undo: vec![],
            redo: vec![],
            current: None,
            graveyard: applied.replaced,
            settings,
            fill_held: false,
            message: String::new(),
            frame: 0,
            rng: 0x2545_F491
                ^ std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.subsec_nanos())
                    .unwrap_or(7),
        }
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x as f32 / u32::MAX as f32
    }

    pub fn settings_midi_in(&self) -> Option<usize> {
        let n = self.settings.midi_in.as_ref()?;
        self.midi_ports.iter().position(|p| p == n)
    }

    pub fn settings_midi_out(&self) -> Option<usize> {
        let n = self.settings.midi_out.as_ref()?;
        self.midi_out_ports.iter().position(|p| p == n)
    }

    /// Jump to a page or editor tab by name (start-up option).
    pub fn set_view(&mut self, v: &str) {
        match v {
            "mixer" => self.view = 1,
            "layer-b" => self.voice_tab = 1,
            "env" => self.voice_tab = 2,
            "filter" => self.voice_tab = 3,
            "sample" => self.voice_tab = 4,
            "inserts" => self.voice_tab = 5,
            "chance" => self.seq_mode = 1,
            "ratchet" => self.seq_mode = 2,
            "locks" => self.seq_mode = 3,
            _ => {}
        }
    }

    pub(crate) fn retire(&mut self, s: Option<Arc<Sample>>) {
        self.graveyard.extend(s);
    }

    pub fn hit(&mut self, ctx: &egui::Context, pad: usize, velocity: f32) {
        self.audio.hit(pad, velocity);
        if pad == self.selected {
            self.hit_at = Some(ctx.input(|i| i.time));
        }
    }

    fn load_kit(&mut self, i: usize) {
        if let Some(k) = self.kits.get(i) {
            self.audio.panic();
            let a = kits::apply(&self.params, &self.shared, k);
            self.graveyard.extend(a.replaced);
            self.pad_names = a.names;
            self.kit = i;
            self.morph = None;
            self.message = if a.missing.is_empty() {
                format!("Loaded {}", k.name)
            } else {
                format!("Loaded {} · missing samples: {}", k.name, a.missing.join(", "))
            };
        }
    }

    pub fn set_playing(&mut self, play: bool) {
        let _ = self.params.play.set(play as u8 as f32);
    }

    // -------------------------------------------------------------- undo
    fn capture_state(&self) -> State {
        State {
            values: self.params.values(),
            song: self.shared.song(),
            names: self.pad_names.clone(),
        }
    }

    fn restore(&mut self, s: &State) {
        self.params.set_values(&s.values);
        self.shared.set_song(&s.song);
        self.pad_names = s.names.clone();
    }

    /// Record a new undo step whenever the state settles on something new.
    fn track_undo(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.any_down()) {
            return; // wait for the gesture to finish
        }
        let now = self.capture_state();
        match &self.current {
            Some(c) if *c == now => {}
            Some(c) => {
                self.undo.push(c.clone());
                if self.undo.len() > 200 {
                    self.undo.remove(0);
                }
                self.redo.clear();
                self.current = Some(now);
            }
            None => self.current = Some(now),
        }
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let now = self.capture_state();
            self.redo.push(now);
            self.restore(&prev);
            self.current = Some(prev);
            self.message = "Undo".into();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let now = self.capture_state();
            self.undo.push(now);
            self.restore(&next);
            self.current = Some(next);
            self.message = "Redo".into();
        }
    }

    // ------------------------------------------------------------- input
    fn keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let (hits, space, fill, rec, tab, undo, redo) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            (
                PAD_KEYS.map(|k| !typing && i.key_pressed(k)),
                !typing && i.key_pressed(Key::Space),
                !typing && i.key_down(Key::F),
                !typing && !cmd && i.key_pressed(Key::R),
                !typing && i.key_pressed(Key::Tab),
                cmd && !i.modifiers.shift && i.key_pressed(Key::Z),
                cmd && ((i.modifiers.shift && i.key_pressed(Key::Z)) || i.key_pressed(Key::Y)),
            )
        });
        for (p, h) in hits.into_iter().enumerate() {
            if h {
                self.selected = p;
                self.hit(ctx, p, 0.9);
            }
        }
        if space {
            let playing = on(&self.params.play);
            self.set_playing(!playing);
        }
        if fill {
            self.fill_held = true;
        }
        if rec {
            let r = on(&self.params.rec);
            let _ = self.params.rec.set(!r as u8 as f32);
        }
        if tab {
            self.view = 1 - self.view;
        }
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
    }

    // ------------------------------------------------------- sound tools
    /// Randomise the selected pad's layer A within ranges that suit its model.
    fn randomize(&mut self) {
        let model = idx(&self.params.pads[self.selected].layers[0].model);
        let (dlo, dhi): (f32, f32) = match model {
            M_KICK => (0.25, 1.4),
            M_SNARE | M_CLAP => (0.12, 0.6),
            M_HAT => (0.03, 0.6),
            M_TOM => (0.2, 0.9),
            M_RIM => (0.04, 0.2),
            _ => (0.08, 0.8),
        };
        let r: Vec<f32> = (0..9).map(|_| self.rand()).collect();
        let l = &self.params.pads[self.selected].layers[0];
        let _ = l.tune.set((r[0] - 0.5) * 14.0);
        let _ = l.decay.set(dlo * (dhi / dlo).powf(r[1]));
        let _ = l.p1.set(r[2]);
        let _ = l.p2.set(r[3]);
        let _ = l.tone.set(r[4]);
        let _ = l.noise.set(r[5] * if model == M_KICK { 0.4 } else { 1.0 });
        let _ = l.snap.set(r[6]);
        let _ = l.drive.set((r[7] - 0.4).max(0.0) * 1.2);
        self.message = format!("Randomised {}", self.pad_names[self.selected]);
    }

    /// Nudge every continuous sound parameter of the selected pad by up to ±8 % of its range.
    fn vary(&mut self) {
        let params = self.params.clone();
        for p in params.pads[self.selected].sound() {
            let info = p.info();
            if is_discrete(info.id) || p.get() == info.default && info.id.contains(".b.") {
                continue;
            }
            // leave switched-off things off (a silent layer B, a flat EQ band...)
            if (info.id.ends_with(".level") || info.id.contains("penv.amt")) && p.get() == 0.0 {
                continue;
            }
            let span = info.max - info.min;
            let r = self.rand();
            let _ = p.set(p.get() + (r - 0.5) * 0.16 * span);
        }
        self.message = format!("Varied {}", self.pad_names[self.selected]);
    }

    // ----------------------------------------------------------- exports
    fn export_pad(&mut self) {
        let name = self.pad_names[self.selected].clone();
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_file_name(format!("{}.wav", name.to_lowercase().replace(' ', "-")))
            .set_title("Export drum hit")
            .save_file()
        else {
            return;
        };
        let audio = render::render_pad(&self.params, &self.shared, self.selected);
        self.message = match render::write_wav(&path, 1, &audio) {
            Ok(()) => format!("Exported {} ({:.2} s) to {}", name, audio.len() as f32 / render::SR as f32, path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    fn kit_name(&self) -> String {
        self.kits.get(self.kit).map(|k| k.name.clone()).unwrap_or_else(|| "Drumforge".into())
    }

    fn export_all_pads(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Export all hits to folder").pick_folder() else {
            return;
        };
        let kit = self.kit_name();
        let mut n = 0;
        for p in 0..PADS {
            let audio = render::render_pad(&self.params, &self.shared, p);
            let file = dir.join(format!("{} - {:02} {}.wav", kit, p + 1, self.pad_names[p].to_lowercase()));
            if render::write_wav(&file, 1, &audio).is_ok() {
                n += 1;
            }
        }
        self.message = format!("Exported {n} hits to {}", dir.display());
    }

    fn export_loop(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_file_name(format!("{} loop.wav", self.kit_name()))
            .set_title("Export loop")
            .save_file()
        else {
            return;
        };
        let bars = self.export_bars as usize;
        let result = render::render_loop(&self.params, &self.shared, bars, None, 2.0)
            .and_then(|a| render::write_wav(&path, 2, &a).map(|_| a.len()));
        self.message = match result {
            Ok(n) => format!("Exported {:.1} s to {}", n as f32 / (2 * render::SR) as f32, path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    fn export_stems(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Export stems to folder").pick_folder() else {
            return;
        };
        let kit = self.kit_name();
        let bars = self.export_bars as usize;
        let mut n = 0;
        let mut err = None;
        for p in 0..PADS {
            match render::render_loop(&self.params, &self.shared, bars, Some(p), 2.0) {
                Ok(a) => {
                    let file = dir.join(format!("{} stem {:02} {}.wav", kit, p + 1, self.pad_names[p].to_lowercase()));
                    match render::write_wav(&file, 2, &a) {
                        Ok(()) => n += 1,
                        Err(e) => err = Some(e.to_string()),
                    }
                }
                Err(e) => err = Some(e.to_string()),
            }
        }
        self.message = match err {
            None => format!("Exported {n} stems to {}", dir.display()),
            Some(e) => format!("Exported {n} stems; error: {e}"),
        };
    }

    fn export_midi(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("MIDI file", &["mid"])
            .set_file_name(format!("{}.mid", self.kit_name()))
            .set_title("Export pattern as MIDI")
            .save_file()
        else {
            return;
        };
        let data = render::midi_file(&self.params, &self.shared, (self.export_bars as usize).max(1));
        self.message = match std::fs::write(&path, data) {
            Ok(()) => format!("Exported MIDI to {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    // ------------------------------------------------------------ meters
    fn update_meters(&mut self, dt: f32) {
        let fall = (-dt * 7.0).exp();
        for p in 0..PADS {
            let l = self.shared.take_level(p);
            self.lit[p] = (self.lit[p] * fall).max((l * 1.4).min(1.0));
            if self.lit[p] < 0.02 {
                self.lit[p] = 0.0;
            }
        }
        let (l, r) = self.shared.take_peaks();
        for (i, v) in [l, r].into_iter().enumerate() {
            self.peak[i] = (self.peak[i] * fall).max(v.min(1.0));
            self.hold[i] = (self.hold[i] - dt * 0.4).max(self.peak[i]);
        }
        self.update_strip_meters(dt);
    }

    // ----------------------------------------------------------- top bar
    fn top_bar(&mut self, ui: &mut Ui) {
        let theme = crug::theme(ui.ctx());
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            let font = egui::FontId::proportional(28.0);
            let mut x = ui.cursor().left();
            let y = ui.cursor().center().y + 2.0;
            for (txt, c) in [("DRUMF", theme.palette.text), ("O", PAD_COLORS[0]), ("RGE", theme.palette.text)] {
                let r = crug::paint::engraved_text(ui.painter(), egui::pos2(x, y), egui::Align2::LEFT_CENTER, txt, font.clone(), c, true);
                x = r.right() + 1.0;
            }
            ui.add_space(x - ui.cursor().left() + 18.0);

            // transport
            let mut p = on(&self.params.play);
            if ui
                .add(IconButton::toggle(&mut p, Icon::Play).diameter(34.0).accent(Accent::GREEN).tooltip("Play / stop (Space)"))
                .changed()
            {
                self.set_playing(p);
            }
            if ui.add(IconButton::new(Icon::Stop).diameter(34.0).tooltip("Stop")).clicked() {
                self.set_playing(false);
            }
            let mut rec = on(&self.params.rec);
            if ui
                .add(IconButton::toggle(&mut rec, Icon::Record).diameter(34.0).accent(Accent::RED).tooltip(
                    "Live record (R): pads you play while running are written into the pattern",
                ))
                .changed()
            {
                let _ = self.params.rec.set(rec as u8 as f32);
            }
            let fill_r = ui.add(PillButton::new("FILL").accent(PAD_COLORS[2]).size(Vec2::new(52.0, 28.0)));
            if fill_r.is_pointer_button_down_on() {
                self.fill_held = true;
            }
            fill_r.on_hover_text("Hold (or hold F): plays FILL steps, mutes !FILL steps");
            ui.add_space(8.0);
            let mut t = self.params.bpm.get();
            if ui
                .add(NumberBox::new(&mut t, 40.0..=240.0).decimals(1).unit("BPM").width(92.0))
                .on_hover_text(if self.audio.clock_sync.load(std::sync::atomic::Ordering::Relaxed) {
                    "Following MIDI clock"
                } else {
                    "Drag or double-click to type"
                })
                .changed()
            {
                let _ = self.params.bpm.set(t.clamp(40.0, 240.0));
            }
            let (params, shared) = (self.params.clone(), self.shared.clone());
            let ctl = controls::Ctl { params: &params, shared: &shared };
            ctl.knob(ui, &params.swing, "", PAD_COLORS[1], 28.0, controls::Fmt::Pct)
                .on_hover_text(format!("Swing {:.0}%", 50.0 + self.params.swing.get() / 0.75 * 25.0));
            ui.add_space(8.0);

            // kit
            let name = self.kits.get(self.kit).map(|k| k.name.clone()).unwrap_or_default();
            match PresetBar::new(&name).width(200.0).show(ui) {
                Some(PresetAction::Next) => self.load_kit((self.kit + 1) % self.kits.len()),
                Some(PresetAction::Previous) => self.load_kit((self.kit + self.kits.len() - 1) % self.kits.len()),
                Some(PresetAction::Save) => {
                    self.save_name = self.kit_name();
                    self.windows.save_kit = true;
                }
                Some(PresetAction::Load) | Some(PresetAction::Browse) => self.windows.kits = true,
                None => {}
            }
            if ui.add(PillButton::new("MORPH").accent(PAD_COLORS[5])).on_hover_text("Blend this kit's sound into another kit").clicked() {
                self.windows.morph = !self.windows.morph;
            }
            ui.add_space(6.0);
            ui.add(Segmented::new(&mut self.view, &["PATTERN", "MIXER"]).accent(PAD_COLORS[3]).segment_width(70.0).height(28.0))
                .on_hover_text("Switch page (Tab)");

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(IconButton::new(Icon::Gear).ghost().diameter(30.0).tooltip("Audio & MIDI settings")).clicked() {
                    self.windows.settings = !self.windows.settings;
                }
                ui.allocate_ui_with_layout(Vec2::new(70.0, 30.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.add_space(6.0);
                    for c in 0..2 {
                        ui.add(Meter::new(self.peak[c]).peak(self.hold[c]).horizontal().size(Vec2::new(70.0, 7.0)));
                    }
                });
                ctl.knob(ui, &params.volume, "", theme.palette.text, 28.0, controls::Fmt::Pct).on_hover_text("Master volume");
                if ui.add(PillButton::new("EXPORT")).on_hover_text("Loop, stems, MIDI file, hits").clicked() {
                    self.windows.export = !self.windows.export;
                }
                let can_redo = !self.redo.is_empty();
                if ui.add_enabled(can_redo, IconButton::new(Icon::ArrowRight).ghost().diameter(28.0).tooltip("Redo (Ctrl/Cmd+Shift+Z)")).clicked() {
                    self.redo();
                }
                let can_undo = !self.undo.is_empty();
                if ui.add_enabled(can_undo, IconButton::new(Icon::ArrowLeft).ghost().diameter(28.0).tooltip("Undo (Ctrl/Cmd+Z)")).clicked() {
                    self.undo();
                }
            });
        });
        let _ = ctx;
    }

    fn pads_module(&mut self, ui: &mut Ui, size: Vec2) {
        let labels: Vec<&str> = self.pad_names.iter().map(|s| s.as_str()).collect();
        let mut lit = self.lit;
        lit[self.selected] = lit[self.selected].max(0.18);
        let rec = on(&self.params.rec);
        let hits = Module::new("PADS")
            .id_salt("pads")
            .min_size(size)
            .header(|ui| {
                crug::caption(ui, if rec { "● RECORDING" } else { "KEYS 1–8" });
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                ui.add_space(6.0);
                DrumPads::new(4, 2).labels(&labels).lit(&lit).colors(&PAD_COLORS).pad_size(108.0).show(ui)
            })
            .inner;
        let ctx = ui.ctx().clone();
        for (p, v) in hits {
            self.selected = p;
            self.hit(&ctx, p, v);
        }
    }

    // ----------------------------------------------------------- windows
    fn windows(&mut self, ctx: &egui::Context) {
        let mut w = std::mem::take(&mut self.windows);
        if w.settings {
            egui::Window::new("Audio & MIDI").open(&mut w.settings).resizable(false).collapsible(false).show(ctx, |ui| self.settings_ui(ui));
        }
        if w.save_kit {
            let mut save = false;
            egui::Window::new("Save kit").open(&mut w.save_kit).resizable(false).collapsible(false).show(ctx, |ui| {
                let r = ui.text_edit_singleline(&mut self.save_name);
                r.request_focus();
                save = ui.button("Save").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                ui.label(egui::RichText::new("Saves all pads, mixer, effects, patterns A–D, the chain and sample paths").weak().small());
            });
            if save && !self.save_name.trim().is_empty() {
                let k = kits::capture(&self.params, &self.shared, &self.pad_names, self.save_name.trim());
                match kits::save(&kits::user_dir(), &k) {
                    Ok(path) => {
                        self.message = format!("Saved {}", path.display());
                        self.kits.retain(|x| !(x.category == "User" && x.name == k.name));
                        self.kits.push(k);
                        self.kit = self.kits.len() - 1;
                    }
                    Err(e) => self.message = format!("Save failed: {e}"),
                }
                w.save_kit = false;
            }
        }
        if w.kits {
            let mut load = None;
            egui::Window::new("Kits").open(&mut w.kits).default_width(300.0).collapsible(false).show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    let mut cats: Vec<&str> = self.kits.iter().map(|k| k.category.as_str()).collect();
                    cats.sort();
                    cats.dedup();
                    for c in cats {
                        ui.label(egui::RichText::new(c.to_uppercase()).color(PAD_COLORS[0]).small());
                        for (i, k) in self.kits.iter().enumerate().filter(|(_, k)| k.category == c) {
                            if ui.selectable_label(i == self.kit, &k.name).clicked() {
                                load = Some(i);
                            }
                        }
                        ui.add_space(6.0);
                    }
                });
            });
            if let Some(i) = load {
                self.load_kit(i);
            }
        }
        if w.library {
            self.library_window(ctx, &mut w.library);
        }
        if w.save_sound {
            let mut save = false;
            egui::Window::new("Save sound").open(&mut w.save_sound).resizable(false).collapsible(false).show(ctx, |ui| {
                let r = ui.text_edit_singleline(&mut self.save_name);
                r.request_focus();
                save = ui.button("Save to library").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                ui.label(egui::RichText::new("Layers, envelopes, filter, crush, inserts and the sample path").weak().small());
            });
            if save && !self.save_name.trim().is_empty() {
                let smp = self.shared.sample(self.selected);
                let s = kits::capture_sound(&self.params.pads[self.selected], smp.as_deref(), self.save_name.trim());
                match kits::save_sound(&s) {
                    Ok(path) => {
                        self.message = format!("Saved sound {}", path.display());
                        self.sounds.retain(|x| !(x.source == "User" && x.name == s.name));
                        self.sounds.push(s);
                    }
                    Err(e) => self.message = format!("Save failed: {e}"),
                }
                w.save_sound = false;
            }
        }
        if w.export {
            egui::Window::new("Export").open(&mut w.export).resizable(false).collapsible(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Bars");
                    ui.add(NumberBox::new(&mut self.export_bars, 1.0..=64.0).decimals(0).width(52.0));
                    ui.label(egui::RichText::new(if on(&self.params.song) { "of the song chain" } else { "of the current pattern" }).weak());
                });
                ui.add_space(6.0);
                if ui.button("Loop  ·  stereo WAV through the full mix").clicked() {
                    self.export_loop();
                }
                if ui.button("Stems  ·  one stereo WAV per pad").clicked() {
                    self.export_stems();
                }
                if ui.button("MIDI file  ·  GM drum notes on channel 10").clicked() {
                    self.export_midi();
                }
                if ui.button("All hits  ·  eight one-shot WAVs").clicked() {
                    self.export_all_pads();
                }
            });
        }
        if w.morph {
            self.morph_window(ctx, &mut w.morph);
        }
        // keep flags opened by actions inside the windows
        let opened = std::mem::take(&mut self.windows);
        self.windows = Windows {
            settings: w.settings || opened.settings,
            save_kit: w.save_kit || opened.save_kit,
            kits: w.kits || opened.kits,
            library: w.library || opened.library,
            save_sound: w.save_sound || opened.save_sound,
            export: w.export || opened.export,
            morph: w.morph || opened.morph,
        };
    }

    fn library_window(&mut self, ctx: &egui::Context, open: &mut bool) {
        let mut load = None;
        egui::Window::new(format!("Sound library  →  pad {}", self.selected + 1))
            .open(open)
            .default_width(340.0)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Filter");
                    ui.text_edit_singleline(&mut self.sound_filter);
                });
                ui.label(egui::RichText::new("Click a sound to load it onto the selected pad").weak().small());
                ui.add_space(4.0);
                let f = self.sound_filter.to_lowercase();
                egui::ScrollArea::vertical().max_height(440.0).show(ui, |ui| {
                    for (m, model) in MODELS.iter().enumerate() {
                        let items: Vec<(usize, &Sound)> = self
                            .sounds
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| s.category == *model)
                            .filter(|(_, s)| f.is_empty() || s.name.to_lowercase().contains(&f) || s.source.to_lowercase().contains(&f))
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        ui.label(egui::RichText::new(*model).color(PAD_COLORS[m % PADS]).small());
                        for (i, s) in items {
                            let label = format!("{}   ·   {}", s.name, s.source);
                            if ui.selectable_label(false, label).clicked() {
                                load = Some(i);
                            }
                        }
                        ui.add_space(6.0);
                    }
                });
            });
        if let Some(i) = load {
            let s = self.sounds[i].clone();
            let smp = kits::apply_sound(&self.params.pads[self.selected], &s);
            let old = self.shared.set_sample(self.selected, smp);
            self.retire(old);
            self.message = format!("Loaded {} onto pad {}", s.name, self.selected + 1);
            self.hit(ctx, self.selected, 1.0);
        }
    }

    fn morph_window(&mut self, ctx: &egui::Context, open: &mut bool) {
        let names: Vec<String> = self.kits.iter().map(|k| k.name.clone()).collect();
        egui::Window::new("Kit morph").open(open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label(egui::RichText::new("Blends every sound, mixer and effect setting from this kit towards another. Patterns stay as they are.").weak().small());
            ui.add_space(6.0);
            let mut target = self.morph.as_ref().map(|m| m.target).unwrap_or(usize::MAX);
            egui::ComboBox::from_label("Towards")
                .selected_text(names.get(target).cloned().unwrap_or_else(|| "choose a kit".into()))
                .width(220.0)
                .show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut target, i, n);
                    }
                });
            if target != usize::MAX && self.morph.as_ref().map(|m| m.target) != Some(target) {
                let from = self.params.values();
                let to = kits::values_of(&self.params, &self.kits[target]);
                self.morph = Some(Morph { target, from, to, amount: 0.0 });
            }
            if let Some(m) = &mut self.morph {
                ui.add_space(8.0);
                let mut a = m.amount;
                if ui
                    .add(Fader::new(&mut a, 0.0..=1.0).horizontal().length(300.0).thickness(18.0).accent(PAD_COLORS[5]))
                    .changed()
                {
                    m.amount = a;
                    let vals: Vec<f32> = self
                        .params
                        .all
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let (x, y) = (m.from[i], m.to[i]);
                            if is_discrete(p.info().id) {
                                if a < 0.5 { x } else { y }
                            } else {
                                x + (y - x) * a
                            }
                        })
                        .collect();
                    self.params.set_values(&vals);
                }
                ui.label(egui::RichText::new(format!("{:.0}% towards {}", m.amount * 100.0, names[m.target])).weak());
            }
        });
    }

    fn settings_ui(&mut self, ui: &mut Ui) {
        ui.label(egui::RichText::new(&self.audio.status).weak());
        ui.add_space(6.0);
        let current = self.audio.device.and_then(|i| self.devices.get(i).cloned()).unwrap_or_else(|| "System default".into());
        let mut pick: Option<Option<usize>> = None;
        egui::ComboBox::from_label("Output").selected_text(current).width(260.0).show_ui(ui, |ui| {
            if ui.selectable_label(self.audio.device.is_none(), "System default").clicked() {
                pick = Some(None);
            }
            for (i, d) in self.devices.iter().enumerate() {
                if ui.selectable_label(self.audio.device == Some(i), d).clicked() {
                    pick = Some(Some(i));
                }
            }
        });
        if let Some(d) = pick {
            self.audio.start(d, true);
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
        if let Some(m) = port_combo(ui, "MIDI input", &self.midi_ports, self.audio.midi_port) {
            self.message = match self.audio.connect_midi(m) {
                Ok(()) => "MIDI input connected".into(),
                Err(e) => format!("MIDI: {e}"),
            };
            self.settings.midi_in = m.and_then(|i| self.midi_ports.get(i).cloned());
            self.settings.save();
        }
        if let Some(m) = port_combo(ui, "MIDI output", &self.midi_out_ports, self.audio.midi_out_port) {
            self.message = match self.audio.connect_midi_out(m) {
                Ok(()) => "MIDI output connected".into(),
                Err(e) => format!("MIDI out: {e}"),
            };
            self.settings.midi_out = m.and_then(|i| self.midi_out_ports.get(i).cloned());
            self.settings.save();
        }
        let mut sync = self.audio.clock_sync.load(std::sync::atomic::Ordering::Relaxed);
        if ui.checkbox(&mut sync, "Follow MIDI clock (tempo, start, stop)").changed() {
            self.audio.clock_sync.store(sync, std::sync::atomic::Ordering::Relaxed);
            self.settings.clock_sync = sync;
            self.settings.save();
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Restart audio").clicked() {
                self.audio.start(self.audio.device, true);
            }
            if ui.button("Refresh devices").clicked() {
                self.devices = Audio::output_devices();
                self.midi_ports = Audio::midi_ports();
                self.midi_out_ports = Audio::midi_out_ports();
            }
            if ui.button("Panic").clicked() {
                self.audio.panic();
            }
        });
        ui.separator();
        ui.label(egui::RichText::new("MIDI LEARN").small().color(PAD_COLORS[0]));
        ui.label(egui::RichText::new("Right-click any knob → MIDI learn, then move a control.").weak().small());
        let maps = self.shared.mappings();
        if maps.is_empty() {
            ui.label(egui::RichText::new("No mappings yet").weak());
        }
        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
            for (cc, i) in maps {
                ui.horizontal(|ui| {
                    let name = self.params.all.get(i).map(|p| p.info().id.to_string()).unwrap_or_default();
                    ui.label(format!("CC {cc:>3}  →  {name}"));
                    if ui.small_button("forget").clicked() {
                        self.shared.map_cc(cc, None);
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Pads answer GM drum notes 36 38 39 42 46 45 50 56 (any channel); MIDI out sends the sequencer on channel 10.\n\
                 Keys: 1–8 pads · Space play · R record · hold F fill · Tab page · Ctrl/Cmd+Z undo",
            )
            .weak(),
        );
    }

    /// Draw one frame of the whole interface into `root`.
    pub fn show(&mut self, root: &mut Ui) {
        let ctx = root.ctx().clone();
        self.ctx = Some(ctx.clone());
        self.frame += 1;
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
        self.fill_held = false; // momentary: set again below while held
        self.update_meters(dt);
        self.update_preview();
        self.keys(&ctx);
        if let Some(i) = self.shared.take_learned() {
            let name = self.params.all.get(i).map(|p| p.info().name).unwrap_or("");
            self.message = format!("Mapped CC {} to {name}", self.shared.cc_for(i).unwrap_or(0));
        }
        let theme = crug::theme(&ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme.palette.background).inner_margin(egui::Margin { left: 22, right: 22, top: 14, bottom: 8 }))
            .show(root, |ui| {
                self.top_bar(ui);
                ui.add_space(10.0);
                let w = ui.available_width();
                let gap = 14.0;
                if self.view == 0 {
                    let pads_w = 4.0 * 118.0 + 30.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let vs = Vec2::new(w - pads_w - gap, 340.0);
                        ui.allocate_ui(vs, |ui| self.voice_module(ui, vs));
                        let ps = Vec2::new(pads_w, 340.0);
                        ui.allocate_ui(ps, |ui| self.pads_module(ui, ps));
                    });
                    ui.add_space(gap);
                    let ss = Vec2::new(w, 400.0);
                    ui.allocate_ui(ss, |ui| self.sequencer_module(ui, ss));
                } else {
                    let ms = Vec2::new(w, ui.available_height() - 24.0);
                    self.mixer_page(ui, ms);
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let status = if self.shared.learning().is_some() {
                        "MIDI learn: move a control on your MIDI device…".to_string()
                    } else if self.message.is_empty() {
                        self.audio.status.clone()
                    } else {
                        self.message.clone()
                    };
                    ui.label(egui::RichText::new(status).weak().small());
                });
            });
        self.windows(&ctx);
        let _ = self.params.fill.set(self.fill_held as u8 as f32);
        self.track_undo(&ctx);
        if self.frame.is_multiple_of(60) {
            self.settings.sync_mappings(&self.params, &self.shared);
        }
        ctx.request_repaint();
    }
}
