//! The sequencer: patterns A–D, the song chain, and the step grid with its
//! edit modes (velocity, chance/fill, ratchets, per-step locks).

use super::controls::Ctl;
use super::{App, PAD_COLORS};
use crate::dsp::pad::{Locks, LOCK_NAMES};
use crate::dsp::shared::{PatternData, Step, TrackData, COND_FILL, COND_NOT_FILL};
use crate::params::*;
use crug::prelude::*;
use egui::{Align2, Color32, FontId, Pos2, Rect, Ui, Vec2};

pub const MODES: [&str; 7] = ["VELOCITY", "CHANCE", "RATCHET", "PITCH", "DECAY", "CUTOFF", "LEVEL"];
const PAT_NAMES: [&str; PATTERNS] = ["A", "B", "C", "D"];
/// Row pitch of the grid (cell height + the widget's 4 pt gap).
pub const ROW: f32 = 34.0;
const CELL: Vec2 = Vec2::new(30.0, ROW - 4.0);

pub enum Clip {
    Pattern(PatternData),
    Track(TrackData),
}

fn cond_text(c: u8) -> Option<String> {
    match c {
        0 => None,
        COND_FILL => Some("FILL".into()),
        COND_NOT_FILL => Some("!FILL".into()),
        p => Some(format!("{p}%")),
    }
}

impl App {
    /// The pattern shown and edited.
    pub(super) fn edit_pattern(&self) -> usize {
        self.shared.queued()
    }

    pub(super) fn sequencer_module(&mut self, ui: &mut Ui, size: Vec2) {
        let params = self.params.clone();
        let shared = self.shared.clone();
        let pat = self.edit_pattern();
        let playing = on(&params.play);
        let mut action = None;
        Module::new("SEQUENCER")
            .id_salt("seq")
            .min_size(size)
            .header(|ui| {
                // right-to-left
                if ui.add(PillButton::new("CLEAR")).on_hover_text("Clear this pattern").clicked() {
                    action = Some(4);
                }
                if ui.add(PillButton::new("PASTE")).on_hover_text("Paste a copied pattern or track").clicked() {
                    action = Some(3);
                }
                if ui.add(PillButton::new("COPY TRACK")).on_hover_text("Copy the selected pad's track").clicked() {
                    action = Some(2);
                }
                if ui.add(PillButton::new("COPY PATTERN")).clicked() {
                    action = Some(1);
                }
            })
            .show(ui, |ui| {
                ui.set_min_size(size - Vec2::new(36.0, 50.0));
                // ---- controls row
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    crug::caption(ui, "PATTERN");
                    let mut p = pat;
                    let r = ui.add(Segmented::new(&mut p, &PAT_NAMES).accent(PAD_COLORS[1]).segment_width(30.0).height(24.0));
                    if r.changed() {
                        shared.set_queued(p);
                    }
                    let playing_pat = shared.playing_pattern();
                    let tip = if playing && playing_pat != p {
                        format!("Playing {} · {} starts at the end of the bar", PAT_NAMES[playing_pat], PAT_NAMES[p])
                    } else {
                        "Pattern to edit; while playing it takes over at the end of the bar".into()
                    };
                    r.on_hover_text(tip);
                    if playing {
                        ui.add(Led::new(1.0).color(PAD_COLORS[1]).radius(4.0));
                        crug::caption(ui, &format!("PLAYING {}", PAT_NAMES[playing_pat]));
                    }
                    ui.add_space(8.0);
                    crug::caption(ui, "LENGTH");
                    let mut len = shared.pattern_len(pat) as f32;
                    if ui
                        .add(NumberBox::new(&mut len, 1.0..=MAX_STEPS as f32).decimals(0).width(48.0))
                        .on_hover_text("Steps in this pattern (bar length)")
                        .changed()
                    {
                        shared.set_pattern_len(pat, len.round() as usize);
                        if len as usize <= PAGE {
                            self.page = 0;
                        }
                    }
                    crug::caption(ui, "STEP");
                    Ctl { params: &params, shared: &shared }.segmented(ui, &params.scale, &SCALES, PAD_COLORS[1], 44.0);
                    crug::caption(ui, "PAGE");
                    ui.add(Segmented::new(&mut self.page, &["1–16", "17–32"]).accent(PAD_COLORS[1]).segment_width(46.0).height(24.0));
                    ui.add_space(8.0);
                    crug::caption(ui, "EDIT");
                    let mode_r = ui.add(Segmented::new(&mut self.seq_mode, &MODES).accent(PAD_COLORS[3]).segment_width(64.0).height(24.0));
                    mode_r.on_hover_text(
                        "VELOCITY: click toggles, drag paints, scroll sets velocity\n\
                         CHANCE: click cycles 75/50/25%, FILL, !FILL; scroll fine-tunes\n\
                         RATCHET: click cycles 1–4 hits per step\n\
                         PITCH / DECAY / CUTOFF / LEVEL: scroll to lock a value on a step, click to clear",
                    );
                });
                ui.add_space(4.0);
                ui.horizontal_top(|ui| {
                    self.grid(ui, pat);
                    ui.add_space(12.0);
                    self.chain_panel(ui);
                });
            });
        match action {
            Some(1) => {
                self.clip = Some(Clip::Pattern(shared.pattern_data(pat)));
                self.message = format!("Copied pattern {}", PAT_NAMES[pat]);
            }
            Some(2) => {
                self.clip = Some(Clip::Track(shared.track_data(pat, self.selected)));
                self.message = format!("Copied track {}", self.pad_names[self.selected]);
            }
            Some(3) => match &self.clip {
                Some(Clip::Pattern(d)) => shared.set_pattern_data(pat, d),
                Some(Clip::Track(t)) => shared.set_track_data(pat, self.selected, t),
                None => self.message = "Nothing copied yet".into(),
            },
            Some(4) => shared.clear_pattern(pat),
            _ => {}
        }
    }

    fn grid(&mut self, ui: &mut Ui, pat: usize) {
        let shared = self.shared.clone();
        let params = self.params.clone();
        let off = self.page * PAGE;
        let mode = self.seq_mode;
        // the widget's rows show velocity
        let mut rows: Vec<Vec<f32>> = (0..PADS)
            .map(|p| (0..PAGE).map(|s| shared.step(pat, p, off + s).vel as f32 / 127.0).collect())
            .collect();
        let before = rows.clone();
        let labels: Vec<&str> = self.pad_names.iter().map(|s| s.as_str()).collect();
        let r = ui.add(StepSequencer::new(&mut rows).labels(&labels).colors(&PAD_COLORS).cell_size(CELL));
        // cell geometry, as StepSequencer lays it out
        let theme = crug::theme(ui.ctx());
        let font = FontId::proportional(theme.typography.label_size);
        let label_w = labels
            .iter()
            .map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x)
            .fold(0.0, f32::max)
            + 12.0;
        let origin = r.rect.min + Vec2::new(label_w + 6.0, 6.0);
        let cell = |row: usize, s: usize| {
            let x = origin.x + s as f32 * (CELL.x + 4.0) + (s / 4) as f32 * 8.0;
            Rect::from_min_size(Pos2::new(x, origin.y + row as f32 * ROW), CELL)
        };
        let hovered = r.hover_pos().and_then(|pos| {
            (0..PADS).flat_map(|row| (0..PAGE).map(move |s| (row, s))).find(|&(row, s)| cell(row, s).expand(2.0).contains(pos))
        });

        if mode == 0 {
            if r.changed() {
                for p in 0..PADS {
                    for s in 0..PAGE {
                        if rows[p][s] != before[p][s] {
                            let v = (rows[p][s] * 127.0).round() as u8;
                            let mut st = shared.step(pat, p, off + s);
                            st = if v == 0 {
                                Step::default()
                            } else if st.vel == 0 {
                                Step::on(v)
                            } else {
                                Step { vel: v, ..st }
                            };
                            shared.set_step(pat, p, off + s, st);
                        }
                    }
                }
            }
        } else if let Some((row, s)) = hovered {
            let step = off + s;
            let mut st = shared.step(pat, row, step);
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let clicked = r.clicked();
            if st.vel > 0 && (clicked || scroll != 0.0) {
                match mode {
                    1 => {
                        if clicked {
                            st.cond = match st.cond {
                                0 => 75,
                                75 => 50,
                                50 => 25,
                                COND_FILL => COND_NOT_FILL,
                                COND_NOT_FILL => 0,
                                c if c < 100 => COND_FILL,
                                _ => 0,
                            };
                        } else {
                            let cur = if st.cond == 0 || st.cond >= 100 { 100.0 } else { st.cond as f32 };
                            let v = (cur + scroll * 0.1).round().clamp(1.0, 100.0) as u8;
                            st.cond = if v >= 100 { 0 } else { v };
                        }
                    }
                    2 => {
                        if clicked {
                            st.ratchet = (st.ratchets() % 4 + 1) as u8;
                        } else {
                            let n = (st.ratchets() as f32 + scroll.signum()).clamp(1.0, 4.0);
                            st.ratchet = n as u8;
                        }
                    }
                    m => {
                        let li = m - 3;
                        if clicked {
                            st.locks[li] = 0;
                        } else {
                            let cur = st.lock_values().0[li].unwrap_or(0.5);
                            st.locks[li] = Step::lock_byte(cur + scroll * 0.002);
                        }
                    }
                }
                shared.set_step(pat, row, step, st);
            }
        }

        // ---- overlays: track lengths, per-track playheads, mode values
        let p = ui.painter();
        let playing_here = on(&params.play) && shared.playing_pattern() == pat;
        let small = FontId::proportional(theme.typography.label_size * 0.92);
        for row in 0..PADS {
            let len = shared.track_len(pat, row);
            let ts = shared.track_step(row);
            for s in 0..PAGE {
                let step = off + s;
                let c = cell(row, s);
                if step >= len {
                    p.rect_filled(c.expand(1.0), 4.0, Color32::from_black_alpha(150));
                    continue;
                }
                if playing_here && ts == step as i32 {
                    p.rect_stroke(c.expand(1.5), 5.0, egui::Stroke::new(1.0, Color32::from_white_alpha(90)), egui::StrokeKind::Outside);
                }
                let st = shared.step(pat, row, step);
                if st.vel == 0 {
                    continue;
                }
                let text = match mode {
                    0 => {
                        // mark steps that carry extras
                        if st.cond != 0 || st.ratchets() > 1 || st.locks.iter().any(|l| *l != 0) {
                            p.circle_filled(c.right_top() + Vec2::new(-5.0, 5.0), 2.5, Color32::from_white_alpha(200));
                        }
                        None
                    }
                    1 => cond_text(st.cond),
                    2 => (st.ratchets() > 1).then(|| format!("×{}", st.ratchets())),
                    m => st.lock_values().0[m - 3].map(|v| Locks::describe(m - 3, v)),
                };
                if let Some(t) = text {
                    p.text(c.center(), Align2::CENTER_CENTER, t, small.clone(), Color32::WHITE);
                }
            }
        }
        if mode >= 3 {
            r.on_hover_text(format!("{}: scroll over a step to lock it, click to clear", LOCK_NAMES[mode - 3]));
        }

        // ---- per-row controls, aligned to the grid
        ui.add_space(6.0);
        let (area, _) = ui.allocate_exact_size(Vec2::new(178.0, 12.0 + PADS as f32 * ROW), egui::Sense::hover());
        let ctl = Ctl { params: &params, shared: &shared };
        let mut select = None;
        for row in 0..PADS {
            let y = origin.y + row as f32 * ROW + CELL.y * 0.5;
            let at = |x: f32, w: f32, h: f32| Rect::from_center_size(Pos2::new(area.left() + x + w * 0.5, y), Vec2::new(w, h));
            let own = shared.track_len_setting(pat, row);
            let mut len = shared.track_len(pat, row) as f32;
            let r = ui.put(
                at(0.0, 46.0, 22.0),
                NumberBox::new(&mut len, 1.0..=MAX_STEPS as f32).decimals(0).width(46.0),
            );
            if r.changed() {
                let n = len.round() as usize;
                // matching the pattern length means "follow the pattern"
                shared.set_track_len(pat, row, if n == shared.pattern_len(pat) { 0 } else { n });
            }
            if own != 0 {
                ui.painter().circle_filled(at(0.0, 46.0, 22.0).left_top() + Vec2::new(3.0, 3.0), 2.5, PAD_COLORS[row]);
            }
            r.on_hover_text("Track length. Set it different from the pattern length for polyrhythms (a dot marks a track with its own length).");
            let vp = &params.pads[row];
            let chip = Vec2::new(24.0, 22.0);
            ui.put(at(54.0, 24.0, 22.0), |ui: &mut Ui| ctl.chip(ui, &vp.mute, "M", Accent::RED, chip));
            ui.put(at(82.0, 24.0, 22.0), |ui: &mut Ui| ctl.chip(ui, &vp.solo, "S", Accent::ORANGE, chip));
            if on(&params.rec) {
                ui.put(at(110.0, 24.0, 22.0), |ui: &mut Ui| ctl.chip(ui, &vp.arm, "R", Accent::RED, chip))
                    .on_hover_text("Record-arm: live hits on this pad are recorded");
            }
            let sel_r = ui.interact(at(140.0, 30.0, 22.0), ui.make_persistent_id(("sel", row)), egui::Sense::click());
            ui.put(
                at(146.0, 16.0, 16.0),
                Led::new(if row == self.selected { 1.0 } else { 0.15 }).color(PAD_COLORS[row]).radius(5.0),
            );
            if sel_r.on_hover_text("Edit this pad").clicked() {
                select = Some(row);
            }
        }
        if let Some(p) = select {
            self.selected = p;
        }
    }

    fn chain_panel(&mut self, ui: &mut Ui) {
        let params = self.params.clone();
        let shared = self.shared.clone();
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                Ctl { params: &params, shared: &shared }.chip(ui, &params.song, "SONG", PAD_COLORS[6], Vec2::new(60.0, 24.0))
                    .on_hover_text("Play the chain below instead of looping one pattern");
                crug::caption(ui, "CHAIN");
            });
            ui.add_space(8.0);
            let mut chain = shared.chain();
            let song = on(&params.song);
            let pos = shared.chain_pos();
            let playing = on(&params.play);
            let mut changed = false;
            egui::Grid::new("chain").spacing(Vec2::new(6.0, 6.0)).show(ui, |ui| {
                for i in 0..CHAIN_MAX {
                    if i > 0 && i % 4 == 0 {
                        ui.end_row();
                    }
                    if i < chain.len() {
                        let here = song && playing && pos == i;
                        let (rect, r) = ui.allocate_exact_size(Vec2::new(40.0, 30.0), egui::Sense::click());
                        let col = PAD_COLORS[[1, 3, 5, 6][chain[i] as usize % 4]];
                        crug::paint_surface(ui, rect, 6.0, SurfaceKind::Well);
                        ui.painter().rect_filled(rect.shrink(3.0), 4.0, col.gamma_multiply(if here { 0.85 } else { 0.32 }));
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            PAT_NAMES[chain[i] as usize % 4],
                            FontId::proportional(15.0),
                            Color32::WHITE,
                        );
                        if r.clicked() {
                            chain[i] = (chain[i] + 1) % PATTERNS as u8;
                            changed = true;
                        }
                        if r.secondary_clicked() && chain.len() > 1 {
                            chain.remove(i);
                            changed = true;
                        }
                        r.on_hover_text("Click: next pattern · right-click: remove");
                    } else {
                        break;
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(IconButton::new(Icon::Plus).diameter(26.0).tooltip("Add the selected pattern")).clicked() && chain.len() < CHAIN_MAX {
                    chain.push(self.edit_pattern() as u8);
                    changed = true;
                }
                if ui.add(IconButton::new(Icon::Minus).diameter(26.0).tooltip("Remove the last entry")).clicked() && chain.len() > 1 {
                    chain.pop();
                    changed = true;
                }
                crug::caption(ui, &format!("{} BARS", chain.len()));
            });
            if changed {
                shared.set_chain(&chain);
            }
            ui.add_space(10.0);
            crug::caption(ui, "HOLD F (OR FILL) TO PLAY FILL STEPS");
        });
    }
}
