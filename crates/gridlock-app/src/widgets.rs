//! The handful of components DESIGN.md defines: section, row, switch, state
//! tag, ink/ghost/danger buttons, callout.

use crate::theme::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Frame, Layout, Margin, Response, RichText, Sense, Stroke, Ui};

/// Section (`.card`): bg3, hairline, radius 8, 40px header with a hairline below.
pub fn section<R>(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(BG3)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(R_LG))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new().inner_margin(Margin::symmetric(14, 0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new(title).strong().color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), actions);
                });
            });
            hairline(ui);
            body(ui)
        })
        .inner
}

pub fn hairline(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, BORDER);
}

/// Row: min 44px, 10/14 padding, name 13/500 + description 12 text3, state right.
pub fn row<R>(ui: &mut Ui, name: &str, desc: &str, right: impl FnOnce(&mut Ui) -> R) -> R {
    let out = Frame::new()
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_height(24.0);
            ui.horizontal(|ui| {
                let right_w = 200.0_f32.min(ui.available_width() * 0.35);
                let text_w = (ui.available_width() - right_w - 12.0).max(120.0);
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.label(RichText::new(name).color(TEXT));
                    if !desc.is_empty() {
                        ui.label(RichText::new(desc).size(12.0).color(TEXT3));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), right).inner
            })
            .inner
        })
        .inner;
    hairline(ui);
    out
}

/// 30×16 switch, accent when on. Returns the click response. `label` is
/// what screen readers announce (and what tests find it by).
pub fn switch(ui: &mut Ui, on: bool, enabled: bool, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 16.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, on, label));
    let t = ui.ctx().animate_bool(resp.id, on);
    let track = if !enabled { BG4 } else { lerp(BG5, accent(), t) };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), track);
    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, BORDER2), egui::StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
    let knob = if enabled { TEXT } else { TEXT4 };
    p.circle_filled(egui::pos2(x, rect.center().y), 5.5, knob);
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), CornerRadius::same(9), Stroke::new(1.5, accent()), egui::StrokeKind::Outside);
    }
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::NotAllowed })
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// State tag: mono 11px lowercase, dot + text, tinted text only.
pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        dot(ui, color);
        ui.label(RichText::new(text.to_lowercase()).monospace().size(11.0).color(color))
    })
    .inner
}

/// A painted 6px status dot (no glyph, so no font dependency).
pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(6.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.0, color);
}

/// Primary action: ink fill, dark text. One per view.
pub fn ink_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(text).color(BG).strong())
        .fill(if enabled { TEXT } else { TEXT4 })
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 28.0));
    ui.add_enabled(enabled, b)
}

pub fn ghost_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(text).color(if enabled { TEXT } else { TEXT4 }))
        .fill(BG4)
        .stroke(Stroke::new(1.0, BORDER2))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 28.0));
    ui.add_enabled(enabled, b)
}

pub fn danger_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(text).color(if enabled { RED } else { TEXT4 }))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, BORDER2))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 28.0));
    ui.add_enabled(enabled, b)
}

/// Callout: bg4 with a 1px border tinted by tone.
pub fn callout(ui: &mut Ui, tone: Color32, text: &str) {
    Frame::new()
        .fill(BG4)
        .stroke(Stroke::new(1.0, tone.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(R))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                dot(ui, tone);
                ui.label(RichText::new(text).color(TEXT2).size(12.0));
            });
        });
}

/// Page header: title 18/600 + one-line sub in text2.
pub fn page_header(ui: &mut Ui, title: &str, sub: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).size(18.0).strong().color(TEXT));
    ui.label(RichText::new(sub).color(TEXT2));
    ui.add_space(12.0);
}

/// `label  value` pair in a key/value grid (value mono).
pub fn kv(ui: &mut Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).color(TEXT3).size(12.0));
    ui.label(RichText::new(v).monospace().color(TEXT));
    ui.end_row();
}
