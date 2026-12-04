//! Drumforge's interface, built with crug on egui.
//!
//! Layout: top bar (kit, transport, master) · voice editor + pads ·
//! sequencer with per-pad mixer + bus effects.

pub mod standalone;

use crate::audio::Audio;
use crate::dsp::shared::Shared;
use crate::dsp::voice::{render_hit, Settings};
use crate::kits::{self, Kit};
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
/// Sequencer row pitch (cell height + the widget's 4 pt gap).
const ROW_PITCH: f32 = 34.0;
const FX_COL: Color32 = Color32::from_rgb(110, 150, 255);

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

/// The rendered one-shot shown in the voice editor, re-rendered when its sound changes.
struct Preview {
    key: Option<(usize, Settings)>,
    samples: Vec<f32>,
    secs: f32,
}

pub struct App {
    pub params: Arc<Params>,
    pub shared: Arc<Shared>,
    pub audio: Audio,
    devices: Vec<String>,
    midi_ports: Vec<String>,
    kits: Vec<Kit>,
    kit: usize,
    pub pad_names: Vec<String>,
    pub selected: usize,
    lit: [f32; PADS],
    rows: Vec<Vec<f32>>,
    preview: Preview,
    /// When the selected pad was last hit (for the waveform playhead).
    hit_at: Option<f64>,
    peak: [f32; 2],
    hold: [f32; 2],
    show_settings: bool,
    show_save: bool,
    show_browser: bool,
    save_name: String,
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
        let pad_names = kits::apply(&params, &shared, &kits[kit_i]);
        Self {
            params,
            shared,
            audio,
            devices: Audio::output_devices(),
            midi_ports: Audio::midi_ports(),
            kits,
            kit: kit_i,
            pad_names,
            selected: 0,
            lit: [0.0; PADS],
            rows: vec![vec![0.0; STEPS]; PADS],
            preview: Preview {
                key: None,
                samples: vec![],
                secs: 0.0,
            },
            hit_at: None,
            peak: [0.0; 2],
            hold: [0.0; 2],
            show_settings: false,
            show_save: false,
            show_browser: false,
            save_name: String::new(),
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

    pub fn hit(&mut self, ctx: &egui::Context, pad: usize, velocity: f32) {
        self.audio.hit(pad, velocity);
        if pad == self.selected {
            self.hit_at = Some(ctx.input(|i| i.time));
        }
    }

    fn load_kit(&mut self, i: usize) {
        if let Some(k) = self.kits.get(i) {
            self.audio.panic();
            self.pad_names = kits::apply(&self.params, &self.shared, k);
            self.kit = i;
            self.message = format!("Loaded {}", k.name);
        }
    }

    pub fn set_playing(&mut self, play: bool) {
        let _ = self.params.play.set(play as u8 as f32);
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (hits, space) = ctx.input(|i| {
            (
                PAD_KEYS.map(|k| i.key_pressed(k)),
                i.key_pressed(Key::Space),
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
    }

    /// Randomise the selected pad's sound within ranges that suit its model.
    fn randomize(&mut self) {
        let v = &self.params.voices[self.selected];
        let model = idx(&v.model);
        let (dlo, dhi): (f32, f32) = match model {
            M_KICK => (0.25, 1.4),
            M_SNARE | M_CLAP => (0.12, 0.6),
            M_HAT => (0.03, 0.6),
            M_TOM => (0.2, 0.9),
            M_RIM => (0.04, 0.2),
            _ => (0.08, 0.8),
        };
        let r: Vec<f32> = (0..9).map(|_| self.rand()).collect();
        let v = &self.params.voices[self.selected];
        let _ = v.tune.set((r[0] - 0.5) * 14.0);
        let _ = v.decay.set(dlo * (dhi / dlo).powf(r[1]));
        let _ = v.p1.set(r[2]);
        let _ = v.p2.set(r[3]);
        let _ = v.tone.set(r[4]);
        let _ = v.noise.set(r[5] * if model == M_KICK { 0.4 } else { 1.0 });
        let _ = v.snap.set(r[6]);
        let _ = v.drive.set((r[7] - 0.4).max(0.0) * 1.2);
        let p = self.selected;
        self.message = format!("Randomised {}", self.pad_names[p]);
    }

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
        let audio = render::render_pad(&self.params, self.selected);
        self.message = match render::write_wav(&path, 1, &audio) {
            Ok(()) => format!("Exported {} ({:.2} s) to {}", name, audio.len() as f32 / render::SR as f32, path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    fn export_all_pads(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Export all pads to folder").pick_folder() else {
            return;
        };
        let kit = self.kits.get(self.kit).map(|k| k.name.clone()).unwrap_or_default();
        let mut n = 0;
        for p in 0..PADS {
            let audio = render::render_pad(&self.params, p);
            let file = dir.join(format!(
                "{} - {:02} {}.wav",
                kit,
                p + 1,
                self.pad_names[p].to_lowercase()
            ));
            if render::write_wav(&file, 1, &audio).is_ok() {
                n += 1;
            }
        }
        self.message = format!("Exported {n} hits to {}", dir.display());
    }

    fn export_loop(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_file_name("drumforge-loop.wav")
            .set_title("Export 4-bar loop")
            .save_file()
        else {
            return;
        };
        let result = render::render_loop(&self.params, &self.shared.pattern(), 4)
            .and_then(|a| render::write_wav(&path, 2, &a).map(|_| a.len()));
        self.message = match result {
            Ok(n) => format!("Exported {:.1} s loop to {}", n as f32 / (2 * render::SR) as f32, path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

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
    }

    fn update_preview(&mut self) {
        let s = Settings::from(&self.params.voices[self.selected]);
        let key = Some((self.selected, s));
        if self.preview.key != key {
            let mut samples = render_hit(s, 1.0, render::SR as f32, 4.0);
            // short hits are shown in at least a 250 ms window so they look short
            samples.resize(samples.len().max(render::SR as usize / 4), 0.0);
            self.preview.secs = samples.len() as f32 / render::SR as f32;
            // the view wants a few thousand points: keep the peak of each bucket
            let buckets = 2048.min(samples.len().max(1));
            let per = samples.len().div_ceil(buckets).max(1);
            self.preview.samples = samples
                .chunks(per)
                .map(|c| c.iter().copied().fold(0.0f32, |m, x| if x.abs() > m.abs() { x } else { m }))
                .collect();
            render::normalise(&mut self.preview.samples, 0.95);
            self.preview.key = key;
        }
    }

    // -----------------------------------------------------------------------
    // Top bar
    // -----------------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui) {
        let theme = crug::theme(ui.ctx());
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            let font = egui::FontId::proportional(28.0);
            let mut x = ui.cursor().left();
            let y = ui.cursor().center().y + 2.0;
            for (txt, c) in [("DRUMF", theme.palette.text), ("O", PAD_COLORS[0]), ("RGE", theme.palette.text)] {
                let r = crug::paint::engraved_text(ui.painter(), egui::pos2(x, y), egui::Align2::LEFT_CENTER, txt, font.clone(), c, true);
                x = r.right() + 1.0;
            }
            ui.add_space(x - ui.cursor().left() + 22.0);

            // transport
            let playing = on(&self.params.play);
            let mut p = playing;
            if ui
                .add(IconButton::toggle(&mut p, Icon::Play).diameter(34.0).accent(Accent::GREEN).tooltip("Play / stop (Space)"))
                .changed()
            {
                self.set_playing(p);
            }
            if ui.add(IconButton::new(Icon::Stop).diameter(34.0).tooltip("Stop")).clicked() {
                self.set_playing(false);
            }
            ui.add_space(8.0);
            let mut t = self.params.bpm.get();
            if ui
                .add(NumberBox::new(&mut t, 40.0..=240.0).decimals(1).unit("BPM").width(96.0))
                .on_hover_text("Drag or double-click to type")
                .changed()
            {
                let _ = self.params.bpm.set(t.clamp(40.0, 240.0));
            }
            crug::caption(ui, "TEMPO");
            ui.add_space(6.0);
            let mut sw = self.params.swing.get();
            if ui
                .add(
                    Knob::new(&mut sw, 0.0..=0.75)
                        .diameter(30.0)
                        .accent(PAD_COLORS[1])
                        .default_value(0.0)
                        .show_value(false),
                )
                .on_hover_text(format!("Swing {:.0}%", 50.0 + sw / 0.75 * 25.0))
                .changed()
            {
                let _ = self.params.swing.set(sw);
            }
            crug::caption(ui, "SWING");
            ui.add_space(18.0);

            // kit
            let name = self
                .kits
                .get(self.kit)
                .map(|k| format!("{}   ·   {}", k.name, k.category))
                .unwrap_or_default();
            match PresetBar::new(&name).width(320.0).show(ui) {
                Some(PresetAction::Next) => self.load_kit((self.kit + 1) % self.kits.len()),
                Some(PresetAction::Previous) => self.load_kit((self.kit + self.kits.len() - 1) % self.kits.len()),
                Some(PresetAction::Save) => {
                    self.save_name = self.kits.get(self.kit).map(|k| k.name.clone()).unwrap_or_default();
                    self.show_save = true;
                }
                Some(PresetAction::Load) | Some(PresetAction::Browse) => self.show_browser = true,
                None => {}
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if ui
                    .add(IconButton::new(Icon::Gear).ghost().diameter(30.0).tooltip("Audio & MIDI settings"))
                    .clicked()
                {
                    self.show_settings = !self.show_settings;
                }
                ui.allocate_ui_with_layout(Vec2::new(110.0, 30.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.add_space(6.0);
                    for c in 0..2 {
                        ui.add(Meter::new(self.peak[c]).peak(self.hold[c]).horizontal().size(Vec2::new(110.0, 7.0)));
                    }
                });
                let mut v = self.params.volume.get();
                if ui
                    .add(
                        Knob::new(&mut v, 0.0..=1.0)
                            .diameter(30.0)
                            .accent(theme.palette.text)
                            .default_value(0.8)
                            .show_value(false),
                    )
                    .changed()
                {
                    let _ = self.params.volume.set(v);
                }
                crug::caption(ui, "VOLUME");
                ui.add_space(4.0);
                if ui
                    .add(IconButton::new(Icon::Upload).ghost().diameter(30.0).tooltip("Export a 4-bar loop of the pattern as WAV"))
                    .clicked()
                {
                    self.export_loop();
                }
                crug::caption(ui, "LOOP");
            });
        });
    }

    // -----------------------------------------------------------------------
    // Voice editor
    // -----------------------------------------------------------------------

    fn voice_module(&mut self, ui: &mut Ui, size: Vec2) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let params = self.params.clone();
        let v = &params.voices[sel];
        let title = format!("PAD {}  ·  {}", sel + 1, self.pad_names[sel]);
        let model = idx(&v.model).min(MODELS.len() - 1);
        Module::new(title)
            .id_salt("voice")
            .min_size(size)
            .header(move |ui| {
                let mut model = model;
                if ui
                    .add(Segmented::new(&mut model, &MODELS).accent(accent).segment_width(56.0).height(24.0))
                    .changed()
                {
                    let _ = v.model.set(model as f32);
                }
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                let labels = MODEL_LABELS[model];
                let captions = ["TUNE", "DECAY", labels[0], labels[1], labels[2], labels[3], labels[4], "DRIVE"];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (k, (p, cap)) in v.macros().into_iter().zip(captions).enumerate() {
                        let info = p.info();
                        let mut x = p.get();
                        let mut knob = Knob::new(&mut x, info.min..=info.max)
                            .diameter(58.0)
                            .label(cap)
                            .accent(accent)
                            .default_value(info.default);
                        knob = match k {
                            0 => knob.bipolar().step(0.1).formatter(|t| format!("{t:+.1} st")),
                            1 => knob.logarithmic().formatter(|d| {
                                if d < 1.0 {
                                    format!("{:.0} ms", d * 1000.0)
                                } else {
                                    format!("{d:.2} s")
                                }
                            }),
                            _ => knob.formatter(|n| format!("{:.0}%", n * 100.0)),
                        };
                        if ui.add(knob).changed() {
                            let _ = p.set(x);
                        }
                    }
                });
                ui.add_space(8.0);
                // waveform of one hit
                let now = ui.input(|i| i.time);
                let mut view = WaveformView::new(&self.preview.samples)
                    .size(Vec2::new(ui.available_width(), 118.0))
                    .duration(self.preview.secs)
                    .accent(accent);
                if let Some(t0) = self.hit_at {
                    let t = (now - t0) as f32;
                    if t < self.preview.secs {
                        view = view.playhead(t / self.preview.secs.max(1e-3));
                    } else {
                        self.hit_at = None;
                    }
                }
                let r = ui.add(view);
                if r.clicked() {
                    let ctx = ui.ctx().clone();
                    self.hit(&ctx, sel, 1.0);
                }
                r.on_hover_text("Click to audition");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui.add(PillButton::new("AUDITION").accent(accent)).clicked() {
                        let ctx = ui.ctx().clone();
                        self.hit(&ctx, sel, 1.0);
                    }
                    if ui.add(PillButton::new("RANDOMISE").accent(accent)).clicked() {
                        self.randomize();
                        let ctx = ui.ctx().clone();
                        self.hit(&ctx, sel, 1.0);
                    }
                    if ui.add(PillButton::new("EXPORT WAV").accent(accent)).on_hover_text("Save this hit as a 48 kHz WAV one-shot").clicked() {
                        self.export_pad();
                    }
                    if ui.add(PillButton::new("EXPORT KIT").accent(accent)).on_hover_text("Save all eight hits as WAVs into a folder").clicked() {
                        self.export_all_pads();
                    }
                    ui.add_space(10.0);
                    crug::caption(ui, "NAME");
                    let mut name = self.pad_names[sel].clone();
                    if ui
                        .add(egui::TextEdit::singleline(&mut name).desired_width(96.0).char_limit(10))
                        .changed()
                    {
                        self.pad_names[sel] = name.to_uppercase();
                    }
                    ui.add_space(6.0);
                    crug::caption(ui, "CHOKE");
                    let mut ch = idx(&v.choke).min(4);
                    if ui
                        .add(Segmented::new(&mut ch, &["–", "1", "2", "3", "4"]).accent(accent).segment_width(26.0).height(24.0))
                        .on_hover_text("Pads in the same choke group cut each other off (open / closed hat)")
                        .changed()
                    {
                        let _ = v.choke.set(ch as f32);
                    }
                });
            });
    }

    fn pads_module(&mut self, ui: &mut Ui, size: Vec2) {
        let labels: Vec<&str> = self.pad_names.iter().map(|s| s.as_str()).collect();
        let lit = self.lit;
        let sel = self.selected;
        let hits = Module::new("PADS")
            .id_salt("pads")
            .min_size(size)
            .header(|ui| {
                crug::caption(ui, "KEYS 1–8");
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                ui.add_space(6.0);
                let mut lit2 = lit;
                // keep the selected pad faintly lit
                lit2[sel] = lit2[sel].max(0.18);
                // pad 0 is bottom-left, like hardware
                DrumPads::new(4, 2)
                    .labels(&labels)
                    .lit(&lit2)
                    .colors(&PAD_COLORS)
                    .pad_size(108.0)
                    .show(ui)
            })
            .inner;
        let ctx = ui.ctx().clone();
        for (p, v) in hits {
            self.selected = p;
            self.hit(&ctx, p, v);
        }
    }

    // -----------------------------------------------------------------------
    // Sequencer + mixer
    // -----------------------------------------------------------------------

    fn sequencer_module(&mut self, ui: &mut Ui, size: Vec2) {
        // mirror the shared pattern into the widget's rows
        for p in 0..PADS {
            for s in 0..STEPS {
                self.rows[p][s] = self.shared.step_vel(p, s) as f32 / 127.0;
            }
        }
        let playhead = self.shared.playhead();
        let labels: Vec<&str> = self.pad_names.iter().map(|s| s.as_str()).collect();
        let params = self.params.clone();
        let shared = self.shared.clone();
        let mut select = None;
        let rows = &mut self.rows;
        let sel = self.selected;
        Module::new("SEQUENCER")
            .id_salt("seq")
            .min_size(size)
            .header(|ui| {
                if ui.add(PillButton::new("CLEAR")).on_hover_text("Clear the whole pattern").clicked() {
                    shared.clear_pattern();
                }
                crug::caption(ui, "CLICK · DRAG TO PAINT · SCROLL FOR VELOCITY");
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                ui.horizontal_top(|ui| {
                    let mut seq = StepSequencer::new(rows)
                        .labels(&labels)
                        .colors(&PAD_COLORS)
                        .cell_size(Vec2::new(30.0, ROW_PITCH - 4.0));
                    if playhead >= 0 {
                        seq = seq.playhead(playhead as usize);
                    }
                    if ui.add(seq).changed() {
                        for p in 0..PADS {
                            for s in 0..STEPS {
                                let v = (rows[p][s] * 127.0).round() as u8;
                                if v != shared.step_vel(p, s) {
                                    shared.set_step(p, s, v);
                                }
                            }
                        }
                    }
                    ui.add_space(14.0);
                    // per-pad mixer: one line per sequencer row, placed at the row's exact rect
                    let (area, _) = ui.allocate_exact_size(Vec2::new(226.0, 12.0 + PADS as f32 * ROW_PITCH), egui::Sense::hover());
                    for p in 0..PADS {
                        let vp = &params.voices[p];
                        let y = area.top() + 6.0 + p as f32 * ROW_PITCH + (ROW_PITCH - 4.0) * 0.5;
                        let at = |x: f32, w: f32, h: f32| egui::Rect::from_center_size(egui::pos2(area.left() + x + w * 0.5, y), Vec2::new(w, h));
                        let mut m = on(&vp.mute);
                        if ui.put(at(0.0, 24.0, 22.0), ToggleChip::new(&mut m, "M").accent(Accent::RED).size(Vec2::new(24.0, 22.0))).changed() {
                            let _ = vp.mute.set(m as u8 as f32);
                        }
                        let mut so = on(&vp.solo);
                        if ui.put(at(28.0, 24.0, 22.0), ToggleChip::new(&mut so, "S").accent(Accent::ORANGE).size(Vec2::new(24.0, 22.0))).changed() {
                            let _ = vp.solo.set(so as u8 as f32);
                        }
                        let mut lv = vp.level.get();
                        let r = ui.put(
                            at(60.0, 84.0, 22.0),
                            Fader::new(&mut lv, 0.0..=1.0)
                                .horizontal()
                                .length(84.0)
                                .thickness(14.0)
                                .accent(PAD_COLORS[p])
                                .default_value(0.8),
                        );
                        if r.changed() {
                            let _ = vp.level.set(lv);
                        }
                        r.on_hover_text(format!("Level {:.0}%", lv * 100.0));
                        for (j, (prm, tip)) in [(&vp.pan, "Pan"), (&vp.send, "Reverb send")].into_iter().enumerate() {
                            let mut x = prm.get();
                            let info = prm.info();
                            let mut k = Knob::new(&mut x, info.min..=info.max)
                                .diameter(20.0)
                                .accent(if j == 0 { PAD_COLORS[p] } else { FX_COL })
                                .default_value(info.default)
                                .show_value(false);
                            if j == 0 {
                                k = k.bipolar();
                            }
                            let r = ui.put(at(150.0 + j as f32 * 28.0, 26.0, 26.0).translate(Vec2::new(0.0, -2.0)), k);
                            if r.changed() {
                                let _ = prm.set(x);
                            }
                            r.on_hover_text(if j == 0 { format!("Pan {:+.0}", x * 100.0) } else { format!("{tip} {:.0}%", x * 100.0) });
                        }
                        let led = ui.interact(at(210.0, 14.0, 14.0), ui.scope_id().with(("sel", p)), egui::Sense::click());
                        ui.put(at(210.0, 14.0, 14.0), Led::new(if p == sel { 1.0 } else { 0.15 }).color(PAD_COLORS[p]).radius(4.0));
                        if led.on_hover_text("Edit this pad").clicked() {
                            select = Some(p);
                        }
                    }
                });
            });
        if let Some(p) = select {
            self.selected = p;
        }
    }

    fn fx_module(&mut self, ui: &mut Ui, size: Vec2) {
        let params = self.params.clone();
        Module::new("BUS FX")
            .id_salt("fx")
            .min_size(size)
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                let row = |ui: &mut Ui, title: &str, on_p: &P, knobs: &[(Option<P>, &str)]| {
                    ui.horizontal(|ui| {
                        ui.set_height(84.0);
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.vertical(|ui| {
                            ui.set_width(70.0);
                            ui.add_space(14.0);
                            let mut o = on(on_p);
                            ui.horizontal(|ui| {
                                if ui.add(IconButton::toggle(&mut o, Icon::Power).diameter(24.0).accent(FX_COL)).changed() {
                                    let _ = on_p.set(o as u8 as f32);
                                }
                                crug::caption(ui, title);
                            });
                        });
                        ui.add_enabled_ui(on(on_p), |ui| {
                            for (p, cap) in knobs {
                                let Some(p) = p else { continue };
                                let info = p.info();
                                let mut x = p.get();
                                let unit = info.unit.to_string();
                                let mut k = Knob::new(&mut x, info.min..=info.max)
                                    .diameter(42.0)
                                    .label(*cap)
                                    .accent(FX_COL)
                                    .default_value(info.default)
                                    .formatter(move |v| match unit.as_str() {
                                        "dB" => format!("{v:.1} dB"),
                                        "ms" => format!("{v:.0} ms"),
                                        "s" => format!("{v:.2} s"),
                                        "Hz" => crug::format_hz(v),
                                        "" if v > 1.0 => format!("{v:.1}"),
                                        _ => format!("{:.0}%", v * 100.0),
                                    });
                                if matches!(info.unit, "Hz" | "ms") || info.max / info.min.max(1e-3) > 50.0 && info.min > 0.0 {
                                    k = k.logarithmic();
                                }
                                if ui.add(k).changed() {
                                    let _ = p.set(x);
                                }
                            }
                        });
                    });
                };
                let b = &params.bus;
                row(
                    ui,
                    "DRIVE",
                    &params.bus_on[0],
                    &[(Params::fx(&b[0], "drive"), "AMOUNT"), (Params::fx(&b[0], "mix"), "MIX")],
                );
                row(
                    ui,
                    "COMP",
                    &params.bus_on[1],
                    &[
                        (Params::fx(&b[1], "threshold_db"), "THRESH"),
                        (Params::fx(&b[1], "ratio"), "RATIO"),
                        (Params::fx(&b[1], "attack_ms"), "ATTACK"),
                        (Params::fx(&b[1], "makeup_db"), "MAKEUP"),
                    ],
                );
                row(
                    ui,
                    "REVERB",
                    &params.rev_on,
                    &[
                        (Params::fx(&params.rev, "rt60"), "DECAY"),
                        (Params::fx(&params.rev, "damping_hz"), "DAMP"),
                        (Params::fx(&params.rev, "predelay_ms"), "PRE"),
                    ],
                );
            });
    }

    // -----------------------------------------------------------------------
    // Windows
    // -----------------------------------------------------------------------

    fn windows(&mut self, ctx: &egui::Context) {
        if self.show_settings {
            let mut open = true;
            egui::Window::new("Audio & MIDI")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .show(ctx, |ui| self.settings_ui(ui));
            self.show_settings &= open;
        }
        if self.show_save {
            let mut open = true;
            let mut save = false;
            egui::Window::new("Save kit")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .show(ctx, |ui| {
                    let r = ui.text_edit_singleline(&mut self.save_name);
                    r.request_focus();
                    save = ui.button("Save").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                    ui.label(egui::RichText::new(kits::user_dir().display().to_string()).weak().small());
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
                open = false;
            }
            self.show_save &= open;
        }
        if self.show_browser {
            let mut open = true;
            let mut load = None;
            egui::Window::new("Kits")
                .open(&mut open)
                .default_width(300.0)
                .collapsible(false)
                .show(ctx, |ui| {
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
            self.show_browser &= open;
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui) {
        let audio = &mut self.audio;
        ui.label(egui::RichText::new(&audio.status).weak());
        ui.add_space(6.0);
        let current = audio
            .device
            .and_then(|i| self.devices.get(i).cloned())
            .unwrap_or_else(|| "System default".into());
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
        let midi_name = audio
            .midi_port
            .and_then(|i| self.midi_ports.get(i).cloned())
            .unwrap_or_else(|| "None".into());
        let mut mpick: Option<Option<usize>> = None;
        egui::ComboBox::from_label("MIDI input").selected_text(midi_name).width(260.0).show_ui(ui, |ui| {
            if ui.selectable_label(audio.midi_port.is_none(), "None").clicked() {
                mpick = Some(None);
            }
            for (i, d) in self.midi_ports.iter().enumerate() {
                if ui.selectable_label(audio.midi_port == Some(i), d).clicked() {
                    mpick = Some(Some(i));
                }
            }
        });
        if let Some(m) = mpick {
            self.message = match audio.connect_midi(m) {
                Ok(()) => "MIDI connected".into(),
                Err(e) => format!("MIDI: {e}"),
            };
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Restart audio").clicked() {
                audio.start(audio.device, true);
            }
            if ui.button("Refresh devices").clicked() {
                self.devices = Audio::output_devices();
                self.midi_ports = Audio::midi_ports();
            }
            if ui.button("Panic").clicked() {
                audio.panic();
            }
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Pads answer the GM drum notes 36 38 39 42 46 45 50 56 on any channel.\nKeys 1–8 hit pads · Space plays / stops.")
                .weak(),
        );
    }

    /// Draw one frame of the whole interface into `root`.
    pub fn show(&mut self, root: &mut Ui) {
        let ctx = root.ctx().clone();
        self.frame += 1;
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.1);
        self.update_meters(dt);
        self.update_preview();
        self.keys(&ctx);
        let theme = crug::theme(&ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme.palette.background)
                    .inner_margin(egui::Margin { left: 22, right: 22, top: 14, bottom: 10 }),
            )
            .show(root, |ui| {
                self.top_bar(ui);
                ui.add_space(12.0);
                let w = ui.available_width();
                let gap = 14.0;
                let pads_w = 4.0 * 118.0 + 30.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let vs = Vec2::new(w - pads_w - gap, 340.0);
                    ui.allocate_ui(vs, |ui| self.voice_module(ui, vs));
                    let ps = Vec2::new(pads_w, 340.0);
                    ui.allocate_ui(ps, |ui| self.pads_module(ui, ps));
                });
                ui.add_space(gap);
                let fx_w = 450.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let ss = Vec2::new(w - fx_w - gap, 372.0);
                    ui.allocate_ui(ss, |ui| self.sequencer_module(ui, ss));
                    let fs = Vec2::new(fx_w, 372.0);
                    ui.allocate_ui(fs, |ui| self.fx_module(ui, fs));
                });
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let status = if self.message.is_empty() { self.audio.status.clone() } else { self.message.clone() };
                    ui.label(egui::RichText::new(status).weak().small());
                });
            });
        self.windows(&ctx);
        ctx.request_repaint();
    }
}
