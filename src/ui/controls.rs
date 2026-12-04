//! Parameter-bound controls. Every knob made here supports right-click
//! **MIDI learn** and shows its mapped CC in the tooltip.

use crate::dsp::shared::Shared;
use crate::params::{Params, P};
use crug::prelude::*;
use egui::{Color32, Response, Ui};

/// How a value is printed.
#[derive(Clone, Copy)]
pub enum Fmt {
    Pct,
    /// −100..100 % for bipolar −1..1 values.
    BiPct,
    Semis,
    Secs,
    Hz,
    Db,
    Pan,
    /// Plain number with this many decimals and a suffix.
    Num(usize, &'static str),
}

pub fn format(fmt: Fmt, v: f32) -> String {
    match fmt {
        Fmt::Pct => format!("{:.0}%", v * 100.0),
        Fmt::BiPct => format!("{:+.0}%", v * 100.0),
        Fmt::Semis => format!("{v:+.1} st"),
        Fmt::Secs => {
            if v < 1.0 {
                format!("{:.0} ms", v * 1000.0)
            } else {
                format!("{v:.2} s")
            }
        }
        Fmt::Hz => crug::format_hz(v),
        Fmt::Db => format!("{v:+.1} dB"),
        Fmt::Pan => {
            if v.abs() < 0.01 {
                "C".into()
            } else if v < 0.0 {
                format!("L{:.0}", -v * 100.0)
            } else {
                format!("R{:.0}", v * 100.0)
            }
        }
        Fmt::Num(d, unit) => format!("{v:.d$}{unit}"),
    }
}

/// Shared handles the controls need.
#[derive(Clone, Copy)]
pub struct Ctl<'a> {
    pub params: &'a Params,
    pub shared: &'a Shared,
}

impl Ctl<'_> {
    /// A knob bound to `p`.
    pub fn knob(&self, ui: &mut Ui, p: &P, label: &str, accent: Color32, diameter: f32, fmt: Fmt) -> Response {
        let info = p.info();
        let mut x = p.get();
        let mut k = Knob::new(&mut x, info.min..=info.max)
            .diameter(diameter)
            .accent(accent)
            .default_value(info.default)
            .formatter(move |v| format(fmt, v));
        if !label.is_empty() {
            k = k.label(label);
        }
        if info.min < 0.0 && info.max > 0.0 {
            k = k.bipolar();
        }
        if matches!(fmt, Fmt::Hz) || (matches!(fmt, Fmt::Secs) && info.min > 0.0) {
            k = k.logarithmic();
        }
        let r = ui.add(k);
        if r.changed() {
            let _ = p.set(x);
        }
        self.learnable(ui, r, p)
    }

    /// A small value-less knob (mixer rows).
    pub fn mini(&self, ui: &mut Ui, rect: egui::Rect, p: &P, accent: Color32, tip: &str, fmt: Fmt) -> Response {
        let info = p.info();
        let mut x = p.get();
        let mut k = Knob::new(&mut x, info.min..=info.max)
            .diameter(rect.width().min(rect.height()) - 6.0)
            .accent(accent)
            .default_value(info.default)
            .show_value(false);
        if info.min < 0.0 && info.max > 0.0 {
            k = k.bipolar();
        }
        let r = ui.put(rect, k);
        if r.changed() {
            let _ = p.set(x);
        }
        let r = r.on_hover_text(format!("{tip} {}", format(fmt, p.get())));
        self.learnable(ui, r, p)
    }

    /// An on/off chip bound to `p`.
    pub fn chip(&self, ui: &mut Ui, p: &P, text: &str, accent: Color32, size: egui::Vec2) -> Response {
        let mut b = crate::params::on(p);
        let r = ui.add(ToggleChip::new(&mut b, text).accent(accent).size(size));
        if r.changed() {
            let _ = p.set(b as u8 as f32);
        }
        self.learnable(ui, r, p)
    }

    /// A power button bound to `p`.
    pub fn power(&self, ui: &mut Ui, p: &P, accent: Color32) -> Response {
        let mut b = crate::params::on(p);
        let r = ui.add(IconButton::toggle(&mut b, Icon::Power).diameter(24.0).accent(accent));
        if r.changed() {
            let _ = p.set(b as u8 as f32);
        }
        r
    }

    /// A segmented selector bound to an index parameter.
    pub fn segmented(&self, ui: &mut Ui, p: &P, options: &[&str], accent: Color32, w: f32) -> Response {
        let mut i = crate::params::idx(p).min(options.len() - 1);
        let r = ui.add(Segmented::new(&mut i, options).accent(accent).segment_width(w).height(24.0));
        if r.changed() {
            let _ = p.set(i as f32);
        }
        r
    }

    /// Right-click menu for MIDI learn, a halo while learning, and the CC in the tooltip.
    pub fn learnable(&self, ui: &Ui, r: Response, p: &P) -> Response {
        let Some(i) = self.params.index_of(p) else { return r };
        if self.shared.learning() == Some(i) {
            let t = ui.input(|inp| inp.time) as f32;
            let a = 0.45 + 0.35 * (t * 6.0).sin();
            ui.painter().rect_stroke(
                r.rect.expand(3.0),
                8.0,
                egui::Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 170, 60, (a * 255.0) as u8)),
                egui::StrokeKind::Outside,
            );
        }
        let cc = self.shared.cc_for(i);
        let shared = self.shared;
        r.context_menu(|ui| {
            ui.label(egui::RichText::new(p.info().name).strong());
            if ui.button("MIDI learn").on_hover_text("Move a knob on your controller next").clicked() {
                shared.learn(Some(i));
                ui.close();
            }
            if let Some(c) = cc {
                if ui.button(format!("Forget CC {c}")).clicked() {
                    shared.unmap(i);
                    ui.close();
                }
            }
            if ui.button("Reset to default").clicked() {
                let _ = p.set(p.info().default);
                ui.close();
            }
        });
        match cc {
            Some(c) => r.on_hover_text(format!("CC {c} · right-click for MIDI learn")),
            None => r,
        }
    }
}
