//! The mixer page: a channel strip per pad, the reverb and delay returns,
//! sidechain ducking, the bus effects and the master.

use super::controls::{Ctl, Fmt};
use super::{App, FX_COL, PAD_COLORS};
use crate::params::*;
use crug::prelude::*;
use egui::{Ui, Vec2};

fn db(level: f32) -> f32 {
    (20.0 * (level * level).max(1e-6).log10()).max(-60.0)
}

fn level_from_db(d: f32) -> f32 {
    if d <= -59.9 {
        0.0
    } else {
        10f32.powf(d / 40.0)
    }
}

fn to_db(x: f32) -> f32 {
    (20.0 * x.max(1e-6).log10()).max(-60.0)
}

impl App {
    pub(super) fn update_strip_meters(&mut self, dt: f32) {
        let fall = (-dt * 6.0).exp();
        for p in 0..PADS {
            let (l, r) = self.shared.take_pad_out(p);
            for (c, v) in [l, r].into_iter().enumerate() {
                self.strip_levels[p][c] = (self.strip_levels[p][c] * fall).max(v);
            }
        }
        self.duck = (self.duck * fall).max(self.shared.take_duck());
    }

    pub(super) fn mixer_page(&mut self, ui: &mut Ui, size: Vec2) {
        let params = self.params.clone();
        let shared = self.shared.clone();
        let side_w = size.x - 1060.0 - 14.0;
        let gap = 14.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let strips = Vec2::new(size.x - side_w - gap, size.y);
            ui.allocate_ui(strips, |ui| {
                Module::new("MIXER").id_salt("mixer").min_size(strips).header(|ui| {
                    crug::caption(ui, "SEND A · REVERB     SEND B · DELAY     R · RECORD ARM");
                }).show(ui, |ui| {
                    ui.set_min_size(strips - Vec2::new(36.0, 50.0));
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for p in 0..PADS {
                            let vp = &params.pads[p];
                            let mut ch = crug::Channel::new(self.pad_names[p].clone(), PAD_COLORS[p]);
                            ch.gain_db = db(vp.level.get());
                            ch.pan = vp.pan.get();
                            ch.mute = on(&vp.mute);
                            ch.solo = on(&vp.solo);
                            ch.arm = on(&vp.arm);
                            ch.sends = vec![vp.send.get(), vp.send2.get()];
                            ch.levels_db = [to_db(self.strip_levels[p][0]), to_db(self.strip_levels[p][1])];
                            let before = (ch.gain_db, ch.pan, ch.mute, ch.solo, ch.arm, ch.sends.clone());
                            let r = ChannelStrip::new(&mut ch).fader_height(strips.y - 480.0).show(ui);
                            if (ch.gain_db, ch.pan, ch.mute, ch.solo, ch.arm, ch.sends.clone()) != before {
                                let _ = vp.level.set(level_from_db(ch.gain_db));
                                let _ = vp.pan.set(ch.pan);
                                let _ = vp.mute.set(ch.mute as u8 as f32);
                                let _ = vp.solo.set(ch.solo as u8 as f32);
                                let _ = vp.arm.set(ch.arm as u8 as f32);
                                let _ = vp.send.set(ch.sends[0]);
                                let _ = vp.send2.set(ch.sends[1]);
                            }
                            if r.clicked() {
                                self.selected = p;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    // master, under the strips
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        let ctl = Ctl { params: &params, shared: &shared };
                        ctl.knob(ui, &params.volume, "MASTER", Accent::GREEN, 40.0, Fmt::Pct);
                        ui.vertical(|ui| {
                            ui.add_space(10.0);
                            for c in 0..2 {
                                ui.add(Meter::new(self.peak[c]).peak(self.hold[c]).horizontal().size(Vec2::new(ui.available_width() - 10.0, 9.0)));
                            }
                        });
                    });
                });
            });
            let side = Vec2::new(side_w, size.y);
            ui.allocate_ui_with_layout(side, egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(side_w);
                ui.spacing_mut().item_spacing.y = gap;
                let ctl = Ctl { params: &params, shared: &shared };
                self.returns_module(ui, ctl, side_w);
                self.sidechain_module(ui, ctl, side_w);
                self.bus_module(ui, ctl, side_w);
            });
        });
    }

    fn returns_module(&mut self, ui: &mut Ui, ctl: Ctl, w: f32) {
        let p = ctl.params;
        Module::new("RETURNS").id_salt("returns").min_size(Vec2::new(w, 0.0)).show(ui, |ui| {
            ui.set_width(w - 36.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.vertical(|ui| {
                    ui.add_space(10.0);
                    ctl.power(ui, &p.rev_on, FX_COL);
                    crug::caption(ui, "A · REVERB");
                });
                ui.add_enabled_ui(on(&p.rev_on), |ui| {
                    for (k, cap, fmt) in [("rt60", "DECAY", Fmt::Secs), ("damping_hz", "DAMP", Fmt::Hz), ("predelay_ms", "PRE", Fmt::Num(0, " ms"))] {
                        if let Some(q) = Params::fx(&p.rev, k) {
                            ctl.knob(ui, &q, cap, FX_COL, 34.0, fmt);
                        }
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ctl.power(ui, &p.dly_on, FX_COL);
                crug::caption(ui, "B · DELAY  (TEMPO-SYNCED)");
            });
            ui.add_enabled_ui(on(&p.dly_on), |ui| {
                // eight divisions in two rows of four
                let cur = idx(&p.dly_div);
                for half in 0..2 {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for i in half * 4..half * 4 + 4 {
                            let mut b = cur == i;
                            if ui.add(ToggleChip::new(&mut b, DELAY_DIVS[i]).accent(FX_COL).size(Vec2::new(58.0, 20.0))).clicked() {
                                let _ = p.dly_div.set(i as f32);
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    ctl.knob(ui, &p.dly_fb, "FEEDBACK", FX_COL, 34.0, Fmt::Pct);
                    ctl.knob(ui, &p.dly_tone, "TONE", FX_COL, 34.0, Fmt::Hz);
                    ctl.knob(ui, &p.dly_pingpong, "PING-PONG", FX_COL, 34.0, Fmt::Pct);
                });
            });
        });
    }

    fn sidechain_module(&mut self, ui: &mut Ui, ctl: Ctl, w: f32) {
        let p = ctl.params;
        let accent = PAD_COLORS[0];
        Module::new("SIDECHAIN").id_salt("sc").min_size(Vec2::new(w, 0.0)).show(ui, |ui| {
            ui.set_width(w - 36.0);
            ctl.segmented(ui, &p.sc_src, &["OFF", "1", "2", "3", "4", "5", "6", "7", "8"], accent, 29.0)
                .on_hover_text("Source pad: its hits duck the pads marked below");
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_enabled_ui(idx(&p.sc_src) > 0, |ui| {
                    ctl.knob(ui, &p.sc_amount, "AMOUNT", accent, 34.0, Fmt::Pct);
                    ctl.knob(ui, &p.sc_release, "RELEASE", accent, 34.0, Fmt::Secs);
                });
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    crug::caption(ui, "REDUCTION");
                    ui.add(Meter::new(self.duck).horizontal().size(Vec2::new(120.0, 8.0)));
                    ui.add_space(4.0);
                    crug::caption(ui, "DUCKED PADS");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for i in 0..PADS {
                            ctl.chip(ui, &p.pads[i].duck, &format!("{}", i + 1), PAD_COLORS[i], Vec2::new(17.0, 20.0));
                        }
                    });
                });
            });
        });
    }

    fn bus_module(&mut self, ui: &mut Ui, ctl: Ctl, w: f32) {
        let p = ctl.params;
        Module::new("BUS").id_salt("bus").min_size(Vec2::new(w, 0.0)).show(ui, |ui| {
            ui.set_width(w - 36.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ctl.power(ui, &p.bus_on[0], FX_COL);
                    crug::caption(ui, "DRIVE");
                });
                ui.add_enabled_ui(on(&p.bus_on[0]), |ui| {
                    if let Some(q) = Params::fx(&p.bus[0], "drive") {
                        ctl.knob(ui, &q, "AMOUNT", FX_COL, 32.0, Fmt::Num(1, ""));
                    }
                    if let Some(q) = Params::fx(&p.bus[0], "mix") {
                        ctl.knob(ui, &q, "MIX", FX_COL, 32.0, Fmt::Pct);
                    }
                });
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ctl.power(ui, &p.bus_on[1], FX_COL);
                    crug::caption(ui, "COMP");
                });
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_enabled_ui(on(&p.bus_on[1]), |ui| {
                    for (k, cap, fmt) in [
                        ("threshold_db", "THRESH", Fmt::Db),
                        ("ratio", "RATIO", Fmt::Num(1, ":1")),
                        ("attack_ms", "ATTACK", Fmt::Num(0, " ms")),
                        ("makeup_db", "MAKEUP", Fmt::Db),
                    ] {
                        if let Some(q) = Params::fx(&p.bus[1], k) {
                            ctl.knob(ui, &q, cap, FX_COL, 32.0, fmt);
                        }
                    }
                });
            });
        });
    }
}
