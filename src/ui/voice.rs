//! The voice editor: everything that shapes the selected pad's sound.

use super::controls::{Ctl, Fmt};
use super::{App, PAD_COLORS};
use crate::dsp::pad::{render_pad_hit, Sample};
use crate::params::*;
use crate::render;
use crug::prelude::*;
use egui::{Ui, Vec2};
use std::sync::Arc;

pub const VOICE_TABS: [&str; 6] = ["LAYER A", "LAYER B", "ENVELOPES", "FILTER", "SAMPLE", "INSERTS"];

/// The rendered hit shown under the editor; re-rendered when its sound changes.
#[derive(Default)]
pub struct Preview {
    key: Vec<f32>,
    pub samples: Vec<f32>,
    pub secs: f32,
}

impl App {
    pub(super) fn update_preview(&mut self) {
        let p = &self.params.pads[self.selected];
        let smp = self.shared.sample(self.selected);
        let mut key: Vec<f32> = p.sound().iter().map(|q| q.get()).collect();
        key.push(self.selected as f32);
        key.push(smp.as_ref().map(|s| Arc::as_ptr(s) as usize as f32).unwrap_or(0.0));
        if self.preview.key == key {
            return;
        }
        let mut samples = render_pad_hit(p, smp, 1.0, render::SR as f32, 4.0);
        // short hits are shown in at least a 250 ms window so they look short
        samples.resize(samples.len().max(render::SR as usize / 4), 0.0);
        self.preview.secs = samples.len() as f32 / render::SR as f32;
        let buckets = 2048.min(samples.len().max(1));
        let per = samples.len().div_ceil(buckets).max(1);
        self.preview.samples = samples
            .chunks(per)
            .map(|c| c.iter().copied().fold(0.0f32, |m, x| if x.abs() > m.abs() { x } else { m }))
            .collect();
        render::normalise(&mut self.preview.samples, 0.95);
        self.preview.key = key;
    }

    pub(super) fn voice_module(&mut self, ui: &mut Ui, size: Vec2) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let params = self.params.clone();
        let shared = self.shared.clone();
        let title = format!("PAD {}  ·  {}", sel + 1, self.pad_names[sel]);
        let cur = self.voice_tab;
        let mut tab = cur;
        Module::new(title)
            .id_salt("voice")
            .min_size(size)
            .header(|ui| {
                ui.add(Segmented::new(&mut tab, &VOICE_TABS).accent(accent).segment_width(80.0).height(24.0));
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                let ctl = Ctl {
                    params: &params,
                    shared: &shared,
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 132.0),
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        ui.set_min_height(132.0);
                        match cur {
                            0 | 1 => self.layer_tab(ui, ctl, cur),
                            2 => self.env_tab(ui, ctl),
                            3 => self.filter_tab(ui, ctl),
                            4 => self.sample_tab(ui, ctl),
                            _ => self.inserts_tab(ui, ctl),
                        }
                    },
                );
                ui.add_space(6.0);
                // waveform of one hit through the whole pad chain
                let now = ui.input(|i| i.time);
                let mut view = WaveformView::new(&self.preview.samples)
                    .size(Vec2::new(ui.available_width(), 84.0))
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
                ui.add_space(6.0);
                self.voice_buttons(ui, accent);
            });
        self.voice_tab = tab;
    }

    fn layer_tab(&mut self, ui: &mut Ui, ctl: Ctl, tab: usize) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let l = &ctl.params.pads[sel].layers[tab];
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ctl.segmented(ui, &l.model, &MODELS, accent, 52.0);
                if tab == 1 && l.level.get() <= 0.0 {
                    crug::caption(ui, "OFF · RAISE LEVEL TO LAYER IT");
                }
            });
            ui.add_space(6.0);
            let model = idx(&l.model).min(MODELS.len() - 1);
            let labels = MODEL_LABELS[model];
            let captions = ["TUNE", "DECAY", labels[0], labels[1], labels[2], labels[3], labels[4], "DRIVE"];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for (k, (p, cap)) in l.macros().into_iter().zip(captions).enumerate() {
                    let fmt = match k {
                        0 => Fmt::Semis,
                        1 => Fmt::Secs,
                        _ => Fmt::Pct,
                    };
                    ctl.knob(ui, p, cap, accent, 50.0, fmt);
                }
                ui.add_space(10.0);
                ctl.knob(ui, &l.level, "LEVEL", accent, 50.0, Fmt::Pct);
            });
        });
    }

    fn env_tab(&mut self, ui: &mut Ui, ctl: Ctl) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let p = &ctl.params.pads[sel];
        ui.spacing_mut().item_spacing.x = 18.0;
        // amp envelope
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ctl.chip(ui, &p.env_on, "ON", accent, Vec2::new(34.0, 20.0));
                crug::caption(ui, "AMP ENVELOPE");
            });
            env_editor(ui, &p.env, accent, on(&p.env_on), 2.0);
        });
        // pitch envelope
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                crug::caption(ui, "PITCH ENVELOPE");
            });
            env_editor(ui, &p.pitch, accent, p.pitch_amt.get() != 0.0, 1.0);
        });
        ui.vertical(|ui| {
            ui.add_space(8.0);
            ctl.knob(ui, &p.pitch_amt, "P. AMOUNT", accent, 50.0, Fmt::Semis);
            ui.add_space(2.0);
            ctl.knob(ui, &p.vel_tone, "VEL·TONE", accent, 34.0, Fmt::Pct)
                .on_hover_text("Harder hits sound brighter, not just louder");
        });
    }

    fn filter_tab(&mut self, ui: &mut Ui, ctl: Ctl) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let p = &ctl.params.pads[sel];
        ui.spacing_mut().item_spacing.x = 18.0;
        ui.vertical(|ui| {
            crug::caption(ui, "FILTER");
            ui.add_space(4.0);
            let (mut lo, mut hi) = (p.hp.get(), p.lp.get());
            if ui
                .add(FilterRange::new(&mut lo, &mut hi).size(Vec2::new(250.0, 40.0)).accent(accent))
                .changed()
            {
                let _ = p.hp.set(lo);
                let _ = p.lp.set(hi);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ctl.knob(ui, &p.hp, "HP", accent, 36.0, Fmt::Hz);
                ctl.knob(ui, &p.lp, "LP", accent, 36.0, Fmt::Hz);
                ctl.knob(ui, &p.res, "RES", accent, 36.0, Fmt::Pct);
            });
        });
        ui.vertical(|ui| {
            crug::caption(ui, "CRUSH");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ctl.knob(ui, &p.bits, "BITS", accent, 44.0, Fmt::Num(1, ""));
                ctl.knob(ui, &p.downsample, "RATE ÷", accent, 44.0, Fmt::Num(1, "×"));
            });
        });
    }

    fn sample_tab(&mut self, ui: &mut Ui, ctl: Ctl) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let p = &ctl.params.pads[sel];
        ui.spacing_mut().item_spacing.x = 18.0;
        ui.vertical(|ui| {
            crug::caption(ui, "SAMPLE LAYER · PLAYS UNDER THE SYNTH LAYERS, THROUGH THE SAME ENVELOPES AND INSERTS");
            ui.add_space(6.0);
            let smp = self.shared.sample(sel);
            ui.horizontal(|ui| {
                if ui.add(PillButton::new("LOAD WAV").accent(accent)).clicked() {
                    self.load_sample();
                }
                if smp.is_some() && ui.add(IconButton::new(Icon::Close).ghost().diameter(22.0).tooltip("Remove sample")).clicked() {
                    self.retire(self.shared.set_sample(sel, None));
                }
            });
            let name = smp.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "none".into());
            ui.label(egui::RichText::new(name).small().weak());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_enabled_ui(smp.is_some(), |ui| {
                    ctl.knob(ui, &p.smp_level, "LEVEL", accent, 38.0, Fmt::Pct);
                    ctl.knob(ui, &p.smp_tune, "TUNE", accent, 38.0, Fmt::Semis);
                });
            });
        });
    }

    fn inserts_tab(&mut self, ui: &mut Ui, ctl: Ctl) {
        let sel = self.selected;
        let accent = PAD_COLORS[sel];
        let p = &ctl.params.pads[sel];
        ui.spacing_mut().item_spacing.x = 18.0;
        ui.vertical(|ui| {
            crug::caption(ui, "EQ · DRAG THE POINTS");
            let mut bands = [
                EqBand::new(FilterKind::LowShelf, 110.0, p.eq_low.get(), 0.7, accent),
                EqBand::new(FilterKind::Bell, p.eq_mid_f.get(), p.eq_mid.get(), 0.9, accent),
                EqBand::new(FilterKind::HighShelf, 6000.0, p.eq_high.get(), 0.7, accent),
            ];
            if ui
                .add(EqEditor::new(&mut bands).size(Vec2::new(300.0, 112.0)).db_range(15.0).accent(accent))
                .changed()
            {
                let _ = p.eq_low.set(bands[0].gain_db);
                let _ = p.eq_mid.set(bands[1].gain_db);
                let _ = p.eq_mid_f.set(bands[1].freq);
                let _ = p.eq_high.set(bands[2].gain_db);
            }
        });
        ui.vertical(|ui| {
            crug::caption(ui, "EQ");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ctl.knob(ui, &p.eq_low, "LOW", accent, 32.0, Fmt::Db);
                ctl.knob(ui, &p.eq_mid, "MID", accent, 32.0, Fmt::Db);
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ctl.knob(ui, &p.eq_mid_f, "FREQ", accent, 32.0, Fmt::Hz);
                ctl.knob(ui, &p.eq_high, "HIGH", accent, 32.0, Fmt::Db);
            });
        });
        ui.vertical(|ui| {
            crug::caption(ui, "TRANSIENT");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ctl.knob(ui, &p.ts_attack, "ATTACK", accent, 42.0, Fmt::BiPct);
                ctl.knob(ui, &p.ts_sustain, "SUSTAIN", accent, 42.0, Fmt::BiPct);
            });
        });
        ui.vertical(|ui| {
            crug::caption(ui, "DISTORTION");
            ui.add_space(4.0);
            ctl.segmented(ui, &p.dist_type, &DIST_TYPES, accent, 44.0);
            ui.add_space(4.0);
            ctl.knob(ui, &p.dist, "AMOUNT", accent, 42.0, Fmt::Pct);
        });
    }

    fn voice_buttons(&mut self, ui: &mut Ui, accent: egui::Color32) {
        let sel = self.selected;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let ctx = ui.ctx().clone();
            if ui.add(PillButton::new("AUDITION").accent(accent)).clicked() {
                self.hit(&ctx, sel, 1.0);
            }
            if ui.add(PillButton::new("RANDOMISE").accent(accent)).on_hover_text("New random sound for this model").clicked() {
                self.randomize();
                self.hit(&ctx, sel, 1.0);
            }
            if ui.add(PillButton::new("VARY").accent(accent)).on_hover_text("Nudge every sound knob a little").clicked() {
                self.vary();
                self.hit(&ctx, sel, 1.0);
            }
            if ui.add(PillButton::new("LIBRARY").accent(accent)).on_hover_text("Browse saved and factory sounds").clicked() {
                self.windows.library = true;
            }
            if ui.add(PillButton::new("SAVE SOUND").accent(accent)).clicked() {
                self.save_name = self.pad_names[sel].clone();
                self.windows.save_sound = true;
            }
            if ui.add(PillButton::new("EXPORT WAV").accent(accent)).on_hover_text("Save this hit as a 48 kHz WAV one-shot").clicked() {
                self.export_pad();
            }
            ui.add_space(4.0);
            crug::caption(ui, "NAME");
            let mut name = self.pad_names[sel].clone();
            if ui.add(egui::TextEdit::singleline(&mut name).desired_width(62.0).char_limit(10)).changed() {
                self.pad_names[sel] = name.to_uppercase();
            }
            crug::caption(ui, "CHOKE");
            let p = &self.params.pads[sel];
            let mut ch = idx(&p.choke).min(4);
            if ui
                .add(Segmented::new(&mut ch, &["–", "1", "2", "3", "4"]).accent(accent).segment_width(20.0).height(22.0))
                .on_hover_text("Pads in the same choke group cut each other off (open / closed hat)")
                .changed()
            {
                let _ = p.choke.set(ch as f32);
            }
        });
    }

    pub(super) fn load_sample(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_title("Load a sample onto this pad")
            .pick_file()
        else {
            return;
        };
        match Sample::load(&path) {
            Ok(s) => {
                let name = s.name.clone();
                let old = self.shared.set_sample(self.selected, Some(Arc::new(s)));
                self.retire(old);
                self.message = format!("Loaded sample {name}");
                let ctx = self.ctx.clone();
                if let Some(ctx) = ctx {
                    self.hit(&ctx, self.selected, 1.0);
                }
            }
            Err(e) => self.message = format!("Couldn't load {}: {e}", path.display()),
        }
    }
}

/// An ADSR editor bound to four envelope parameters.
fn env_editor(ui: &mut Ui, e: &EnvParams, accent: egui::Color32, enabled: bool, max_time: f32) {
    let mut adsr = Adsr {
        attack: e.a.get(),
        decay: e.d.get(),
        sustain: e.s.get(),
        release: e.r.get(),
    };
    let r = ui.add_enabled(
        enabled,
        EnvelopeEditor::new(&mut adsr).size(Vec2::new(236.0, 104.0)).max_time(max_time).accent(accent),
    );
    if r.changed() {
        let _ = e.a.set(adsr.attack);
        let _ = e.d.set(adsr.decay);
        let _ = e.s.set(adsr.sustain);
        let _ = e.r.set(adsr.release);
    }
    if !enabled {
        r.on_hover_text("Turn it on to edit (amp: ON; pitch: set an amount)");
    }
}
