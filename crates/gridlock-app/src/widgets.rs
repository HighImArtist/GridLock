//! The components DESIGN.md defines, drawn the way the old Tauri app drew them
//! (styles/system.css): section (`.card`), row (`.sec-item`), switch, state
//! tag (`.sec-badge`), buttons, segmented tabs (`.seg`), callout (`.alert`),
//! stat strip, key/value strip, spec list, core chips, slider, inputs.

use crate::icons;
use crate::theme::*;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, vec2,
};

// ── Icons ───────────────────────────────────────────────────

/// A Lucide icon glyph (see `icons.rs`), `size` px square, vertically centred.
pub fn icon(ui: &mut Ui, glyph: &str, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size.max(16.0)), Sense::hover());
    paint_icon(ui, rect.center(), glyph, size, color);
    resp
}

pub fn paint_icon(ui: &Ui, center: egui::Pos2, glyph: &str, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, glyph, icon_font(size), color);
}

// ── Sections and the blocks inside them ─────────────────────

/// The section body being drawn (`.card` content box). Free content in it is
/// inset 14px like the old card padding; rows, strips and hairlines bleed to
/// the card edges like the old negative margins. A row draws its bottom
/// hairline only when something follows it (`.sec-item:last-child` has none),
/// the first flush block sits right under the header and the last one on the
/// card's bottom edge.
struct Body {
    /// Card edges (the inset body is 14px inside them).
    left: f32,
    right: f32,
    /// Where the body's content starts (10px under the header line).
    top: f32,
    /// A row's bottom hairline, drawn once something follows it.
    pending: Option<(egui::layers::ShapeIdx, f32)>,
    /// Where the last flush block (row, strip, table) ended.
    flush_end: f32,
}

thread_local! {
    static BODIES: std::cell::RefCell<Vec<Body>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The card edges when drawing inside a section body.
pub fn bleed() -> Option<egui::Rangef> {
    BODIES.with(|b| b.borrow().last().map(|b| egui::Rangef::new(b.left, b.right)))
}

/// Start a flush block (row, strip, table): commits the previous row's line,
/// and pulls the very first block up against the header.
fn begin_flush(ui: &mut Ui) {
    let first = BODIES.with(|b| {
        let mut b = b.borrow_mut();
        let Some(body) = b.last_mut() else { return false };
        if let Some((idx, y)) = body.pending.take() {
            ui.painter().set(idx, Shape::hline(egui::Rangef::new(body.left, body.right), y, Stroke::new(1.0, BORDER)));
        }
        (ui.cursor().top() - body.top).abs() < 0.5
    });
    if first {
        ui.add_space(-10.0);
    } else if bleed().is_some() && !just_after_flush(ui) {
        // Free content above: the old rows kept their own padding, no gap.
        ui.add_space(-2.0);
    }
}

fn just_after_flush(ui: &Ui) -> bool {
    BODIES.with(|b| b.borrow().last().is_some_and(|b| (ui.cursor().top() - b.flush_end).abs() < 0.5))
}

/// A custom flush block (a table header or row): edge to edge, with the
/// hairline under it when something follows.
pub fn flush_block<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    begin_flush(ui);
    let r = f(ui);
    end_flush(ui, true);
    r
}

/// End a flush block; `line` reserves the hairline under it.
fn end_flush(ui: &mut Ui, line: bool) {
    let has_body = bleed().is_some();
    // Flush blocks butt against their hairlines: no item spacing around them.
    let gap = ui.spacing().item_spacing.y;
    if has_body {
        ui.add_space(-gap);
    }
    if line && has_body {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.add_space(-gap);
        let idx = ui.painter().add(Shape::Noop);
        BODIES.with(|b| {
            if let Some(body) = b.borrow_mut().last_mut() {
                body.pending = Some((idx, r.center().y));
            }
        });
    } else if line {
        hairline(ui);
    }
    let y = ui.cursor().top();
    BODIES.with(|b| {
        if let Some(body) = b.borrow_mut().last_mut() {
            body.flush_end = y;
        }
    });
}

/// Section (`.card`): bg3, hairline border, radius 8, 40px header (title
/// 13/600, optional 15px icon, actions on the right), hairline below.
pub fn section<R>(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    section_icon(ui, section_glyph(title), title, actions, body)
}

/// The header icon the old app gave a section of this kind (every `.card-title`
/// there led with a 15px lucide icon).
pub fn section_glyph(title: &str) -> Option<&'static str> {
    use crate::icons::*;
    let t = title.to_ascii_lowercase();
    const MAP: &[(&str, &str)] = &[
        ("recent events", SCROLL_TEXT),
        ("event", SCROLL_TEXT),
        ("process", APP_WINDOW),
        ("hardening", SHIELD_PLUS),
        ("real-time", SHIELD_CHECK),
        ("interceptor", SHIELD_CHECK),
        ("file scan", FILE_SEARCH),
        ("quarantine", ARCHIVE),
        ("policy guard", FILE_LOCK_2),
        ("virustotal", SCAN_SEARCH),
        ("reputation", SCAN_SEARCH),
        ("link", LINK_2),
        ("url", LINK_2),
        ("defender", SHIELD),
        ("booster", SHIELD_PLUS),
        ("protection", SHIELD_CHECK),
        ("security", SHIELD_CHECK),
        ("antivirus", BUG),
        ("clamav", BUG),
        ("connection", NETWORK),
        ("location", MAP_PIN),
        ("kill switch", BAN),
        ("import", DOWNLOAD),
        ("fan", FAN),
        ("throttle", THERMOMETER),
        ("precision", SLIDERS_HORIZONTAL),
        ("profile", GAUGE),
        ("overclock", GAUGE),
        ("3d settings", SLIDERS_HORIZONTAL),
        ("selector", MONITOR_PLAY),
        ("driver", CIRCUIT_BOARD),
        ("firmware", CPU),
        ("monitor", MONITOR),
        ("display", MONITOR),
        ("dual", COLUMNS_2),
        ("hdr", SUN_MEDIUM),
        ("colour", PALETTE),
        ("color", PALETTE),
        ("gamma", SUN_MEDIUM),
        ("devices", CPU),
        ("msi", ZAP),
        ("watchdog", TIMER),
        ("restore", HISTORY),
        ("snapshot", HISTORY),
        ("one click", ZAP),
        ("one-off", ZAP),
        ("action", ZAP),
        ("app installer", DOWNLOAD),
        ("install", DOWNLOAD),
        ("removable", PACKAGE_MINUS),
        ("latency", ACTIVITY),
        ("things to try", LIGHTBULB),
        ("a/b", GAMEPAD_2),
        ("game server", GAMEPAD_2),
        ("history", HISTORY),
        ("router", ROUTER),
        ("myth", BOOK_OPEN),
        ("health", STETHOSCOPE),
        ("diagnos", STETHOSCOPE),
        ("repair", WRENCH),
        ("troubleshoot", WRENCH),
        ("anti-cheat", SHIELD_ALERT),
        ("accent", PALETTE),
        ("theming", MONITOR),
        ("before/after", GAUGE),
        ("fps", GAUGE),
        ("proof", GAUGE),
        ("power", BATTERY_MEDIUM),
        ("compatib", GAMEPAD_2),
        ("gaming", GAMEPAD_2),
        ("priority", CPU),
        ("input", MOUSE_POINTER_2),
        ("recording", MONITOR_PLAY),
        ("fullscreen", MONITOR_PLAY),
        ("kernel", FILE_CODE_2),
        ("registry", FILE_CODE_2),
        ("switch", SLIDERS_HORIZONTAL),
        ("tweak", SLIDERS_HORIZONTAL),
        ("radeon", CIRCUIT_BOARD),
        ("nvidia", CIRCUIT_BOARD),
        ("gpu", CIRCUIT_BOARD),
        ("ryzen", CPU),
        ("cpu", CPU),
        ("this pc", MONITOR),
        ("network", WIFI),
        ("wi-fi", WIFI),
    ];
    MAP.iter().find(|(k, _)| t.contains(k)).map(|(_, g)| *g)
}

pub fn section_icon<R>(ui: &mut Ui, glyph: Option<&str>, title: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    section_full(ui, glyph, title, |_| {}, actions, body)
}

/// A section whose title carries a quiet 12px text3 subtitle right after it
/// (`.hw-title-sub`).
pub fn section_sub<R>(ui: &mut Ui, title: &str, sub: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    section_full(ui, section_glyph(title), title, |ui| sub_label(ui, sub), actions, body)
}

/// A section with a chosen icon and a subtitle after the title.
pub fn section_full_icon<R>(ui: &mut Ui, glyph: &str, title: &str, sub: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    section_full(ui, Some(glyph), title, |ui| sub_label(ui, sub), |_| {}, body)
}

/// A section with state tags right after its title (`.card-title .hw-tag`).
pub fn section_tags<R>(
    ui: &mut Ui,
    glyph: Option<&str>,
    title: &str,
    tags: &[(&str, Color32)],
    actions: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    section_full(
        ui,
        glyph,
        title,
        |ui| {
            for (t, c) in tags {
                tag(ui, t, *c);
            }
        },
        actions,
        body,
    )
}

fn sub_label(ui: &mut Ui, sub: &str) {
    if !sub.is_empty() {
        ui.label(RichText::new(sub).size(12.0).color(TEXT3));
    }
}

/// A plain card with no header (`.card` holding only an empty state).
pub fn card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(BG3)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(R_LG))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// A section with a mono count right after its title (`.opt-title-meta`).
pub fn section_count<R>(
    ui: &mut Ui,
    glyph: Option<&str>,
    title: &str,
    count: &str,
    actions: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    section_full(ui, glyph, title, |ui| meta(ui, count), actions, body)
}

fn section_full<R>(
    ui: &mut Ui,
    glyph: Option<&str>,
    title: &str,
    lead: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(BG3)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(R_LG))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(14, 0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(g) = glyph {
                        icon(ui, g, 15.0, TEXT3);
                    }
                    ui.label(RichText::new(title).font(semibold(13.0)).color(TEXT));
                    lead(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), actions);
                });
            });
            hairline(ui);
            let card = ui.max_rect();
            let out = Frame::new().inner_margin(Margin { left: 14, right: 14, top: 10, bottom: 0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                let top = ui.cursor().top();
                BODIES.with(|b| {
                    b.borrow_mut().push(Body { left: card.left(), right: card.right(), top, pending: None, flush_end: f32::NAN })
                });
                let r = body(ui);
                let body = BODIES.with(|b| b.borrow_mut().pop()).expect("section body");
                let end = ui.cursor().top();
                if let Some((idx, y)) = body.pending
                    && end > y + 1.5
                {
                    ui.painter().set(idx, Shape::hline(egui::Rangef::new(body.left, body.right), y, Stroke::new(1.0, BORDER)));
                }
                if (end - body.flush_end).abs() >= 0.5 {
                    // Free content last: the card's 12px bottom padding.
                    ui.add_space(12.0);
                } else {
                    // A flush block last: it sits on the card's bottom edge.
                    ui.add_space(-1.0);
                }
                r
            });
            out.inner
        })
        .inner
}

/// Mono 11px text3 meta in a section header (`.card-title .meta`).
pub fn meta(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(mono(11.0)).color(TEXT3));
}

pub fn hairline(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let x = bleed().unwrap_or(r.x_range());
    ui.painter().hline(x, r.center().y, Stroke::new(1.0, BORDER));
}

/// Free content inside a section (text, inputs, grids), inset like the old
/// card body: 14px sides, 10px under the header, 12px at the bottom.
pub fn pad<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    if bleed().is_some() {
        // Already inset by the section body; a little air after a row.
        let after_row = just_after_flush(ui);
        return Frame::new()
            .inner_margin(Margin { left: 0, right: 0, top: if after_row { 10 } else { 0 }, bottom: 0 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                f(ui)
            })
            .inner;
    }
    Frame::new()
        .inner_margin(Margin { left: 14, right: 14, top: 10, bottom: 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            f(ui)
        })
        .inner
}

/// A quieter note: 12px, text3 (`.hw-para`, `.sc-note`).
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT3));
}

/// One row (`.sec-item`): optional 16px state icon, name 13/500 with inline
/// tags, description 12px text3; controls on the right. 9/14 padding, at
/// least 44px, hover tint. The controls keep the width they measured last
/// frame and the text wraps in the rest, so a wide control can never push
/// the row (and every row after it) wider than the section.
#[derive(Default)]
pub struct RowSpec<'a> {
    pub icon: Option<(&'a str, Color32)>,
    pub name: &'a str,
    pub tags: Vec<(String, Color32)>,
    pub desc: &'a str,
    /// Hover text on the name line (what a tag means).
    pub tip: &'a str,
    /// The longer explanation as (heading, text) pairs. When there is one,
    /// clicking the row's text opens it under the description.
    pub more: Vec<(&'static str, String)>,
}

pub fn row<R>(ui: &mut Ui, name: &str, desc: &str, right: impl FnOnce(&mut Ui) -> R) -> R {
    row_with(ui, RowSpec { name, desc, ..Default::default() }, right)
}

pub fn row_icon<R>(ui: &mut Ui, glyph: &str, tone: Color32, name: &str, desc: &str, right: impl FnOnce(&mut Ui) -> R) -> R {
    row_with(ui, RowSpec { icon: Some((glyph, tone)), name, desc, ..Default::default() }, right)
}

pub fn row_with<R>(ui: &mut Ui, spec: RowSpec<'_>, right: impl FnOnce(&mut Ui) -> R) -> R {
    begin_flush(ui);
    let inset = if bleed().is_some() { 0 } else { 14 };
    let id = ui.next_auto_id().with("row-controls");
    let known: Option<f32> = ui.ctx().data(|d| d.get_temp(id));
    let bg = ui.painter().add(Shape::Noop);
    let r = Frame::new().inner_margin(Margin::symmetric(inset, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(26.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if let Some((g, c)) = spec.icon {
                icon(ui, g, 16.0, c);
            }
            let avail = ui.available_width();
            let right_w = known.unwrap_or(160.0).min(avail * 0.6);
            let text_w = (avail - right_w - 12.0).max(120.0);
            ui.vertical(|ui| {
                ui.set_width(text_w);
                text_block(ui, &spec);
            });
            let r = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                right(ui)
            });
            let used = r.response.rect.width();
            if known.is_none_or(|k| (k - used).abs() > 0.5) {
                ui.ctx().data_mut(|d| d.insert_temp(id, used));
                ui.ctx().request_discard("row controls measured");
            }
            r.inner
        })
        .inner
    });
    let rect = r.response.rect;
    if ui.rect_contains_pointer(rect) {
        let x = bleed().unwrap_or(rect.x_range());
        ui.painter().set(bg, Shape::rect_filled(Rect::from_x_y_ranges(x, rect.y_range()), 0.0, SURFACE));
    }
    end_flush(ui, true);
    r.inner
}

/// A row whose controls are too wide for the right edge (sliders, core
/// pickers, an editor with its button): text on top, controls on a line
/// below, left to right, under the text.
pub fn row_stacked<R>(ui: &mut Ui, spec: RowSpec<'_>, controls: impl FnOnce(&mut Ui) -> R) -> R {
    begin_flush(ui);
    let inset = if bleed().is_some() { 0 } else { 14 };
    let out = Frame::new()
        .inner_margin(Margin { left: inset, right: inset, top: 9, bottom: 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let r = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let indent = if let Some((g, c)) = spec.icon {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| icon(ui, g, 16.0, c));
                    28.0
                } else {
                    0.0
                };
                ui.vertical(|ui| {
                    text_block(ui, &spec);
                });
                indent
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(r.inner);
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                controls(ui)
            })
            .inner
        })
        .inner;
    end_flush(ui, true);
    out
}

fn text_block(ui: &mut Ui, spec: &RowSpec<'_>) {
    let (name, tags, desc, tip) = (spec.name, &spec.tags, spec.desc, spec.tip);
    ui.spacing_mut().item_spacing.y = 1.0;
    // A wrapped name line is as tall as its text, not a button row.
    ui.spacing_mut().interact_size.y = 16.0;
    // A row with a longer explanation opens it when its text is clicked.
    let can_open = !spec.more.is_empty();
    let id = ui.make_persistent_id(("row-more", name));
    let mut open = can_open && ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut clicked = false;
    let text = |ui: &mut Ui, rich: RichText, clicked: &mut bool| {
        if can_open {
            let r = ui.add(egui::Label::new(rich).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            *clicked |= r.clicked();
            r
        } else {
            ui.label(rich)
        }
    };
    let line = if tags.is_empty() && !can_open {
        text(ui, RichText::new(name).font(medium(13.0)).color(TEXT), &mut clicked)
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
            text(ui, RichText::new(name).font(medium(13.0)).color(TEXT), &mut clicked);
            for (t, c) in tags {
                tag(ui, t, *c);
            }
            if can_open {
                let glyph = if open { crate::icons::CHEVRON_UP } else { crate::icons::CHEVRON_DOWN };
                let hint = if open { "Hide the explanation" } else { "Click the text for a longer, simpler explanation" };
                let r = ui
                    .add(egui::Label::new(RichText::new(glyph).font(crate::theme::icon_font(13.0)).color(TEXT3)).sense(Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(hint);
                clicked |= r.clicked();
            }
        })
        .response
    };
    if !tip.is_empty() {
        line.on_hover_text(tip);
    }
    if !desc.is_empty() {
        text(ui, RichText::new(desc).size(12.0).color(TEXT3), &mut clicked);
    }
    if clicked {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        ui.add_space(6.0);
        Frame::new().fill(SURFACE2).corner_radius(6).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, (heading, body)) in spec.more.iter().enumerate() {
                if i > 0 {
                    ui.add_space(6.0);
                }
                ui.label(RichText::new(*heading).font(medium(11.0)).color(TEXT3));
                ui.label(RichText::new(body).size(12.0).color(TEXT2));
            }
        });
        ui.add_space(2.0);
    }
}

/// `.opt-card-sub`: a 12px text3 line in the header band under the title,
/// hairline below, so the rows after it still run edge to edge.
pub fn card_sub(ui: &mut Ui, text: &str) {
    begin_flush(ui);
    let inset = if bleed().is_some() { 0 } else { 14 };
    Frame::new().inner_margin(Margin::symmetric(inset, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).size(12.0).color(TEXT3));
    });
    end_flush(ui, true);
}

/// `.empty`: centred 12px text3 with room around it.
pub fn empty(ui: &mut Ui, text: &str) {
    begin_flush(ui);
    Frame::new().inner_margin(Margin::symmetric(0, 24)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| ui.label(RichText::new(text).size(12.0).color(TEXT3)));
    });
    end_flush(ui, false);
}

// ── Switch, tags, dots ──────────────────────────────────────

/// 30×16 switch (`.switch`): off = bg5 track, border2, text3 knob on the
/// left; on = accent track, white knob on the right; disabled at 40%.
/// `label` is what screen readers announce (and what tests find it by).
pub fn switch(ui: &mut Ui, on: bool, enabled: bool, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 16.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, on, label));
    let t = ui.ctx().animate_bool(resp.id, on);
    let a = if enabled { 1.0 } else { 0.4 };
    let track = lerp(BG5, accent(), t).gamma_multiply(a);
    let edge = if t > 0.5 { accent().gamma_multiply(a) } else { BORDER2.gamma_multiply(a) };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), track);
    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, edge), StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 8.0..=rect.right() - 8.0, t);
    p.circle_filled(egui::pos2(x, rect.center().y), 5.0, lerp(TEXT3, Color32::WHITE, t).gamma_multiply(a));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), CornerRadius::same(10), Stroke::new(2.0, accent()), StrokeKind::Outside);
    }
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::NotAllowed })
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// State tag (`.sec-badge`): 6px dot, then mono 11/500 lowercase text in the
/// tone's colour. Neutral tones get a half-strength dot.
pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_lowercase(), mono_medium(11.0), color);
    let (rect, resp) = ui.allocate_exact_size(vec2(12.0 + galley.size().x, galley.size().y.max(14.0)), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, text));
    let dim = color == TEXT3 || color == TEXT4;
    let p = ui.painter();
    p.circle_filled(
        egui::pos2(rect.left() + 3.0, rect.center().y),
        3.0,
        if dim { color.gamma_multiply(0.5) } else { color.gamma_multiply(0.9) },
    );
    p.galley(egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp
}

/// A painted 6px status dot (no glyph, so no font dependency).
pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(6.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.0, color);
}

// ── Buttons (`.btn`) ────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    /// Ink fill, dark text — the one primary action of a view.
    Primary,
    /// bg4 with a border2 hairline.
    Ghost,
    /// bg4, red text, red-tinted border.
    Danger,
    /// No fill until hovered, text2.
    Quiet,
}

/// 28px high, 11px side padding, radius 4, 12/500, optional 14px icon.
pub fn button(ui: &mut Ui, kind: Btn, glyph: Option<&str>, text: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), medium(12.0), Color32::PLACEHOLDER);
    let icon_w = match (glyph, text.is_empty()) {
        (Some(_), true) => 14.0,
        (Some(_), false) => 20.0,
        _ => 0.0,
    };
    let pad = if text.is_empty() { 7.0 } else { 11.0 };
    let size = vec2((galley.size().x + icon_w + 2.0 * pad).max(28.0), 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let down = enabled && resp.is_pointer_button_down_on();
    let (mut fill, mut edge, mut fg) = match kind {
        Btn::Primary if !enabled => (BG5, Color32::TRANSPARENT, TEXT4),
        Btn::Primary => (if hot || down { Color32::WHITE } else { INK }, Color32::TRANSPARENT, ON_INK),
        Btn::Ghost => (if hot { BG5 } else { BG4 }, BORDER2, TEXT),
        Btn::Danger => (if hot { mix(RED, 0.14, BG4) } else { BG4 }, RED.gamma_multiply(0.4), RED),
        Btn::Quiet => (if hot { SURFACE2 } else { Color32::TRANSPARENT }, Color32::TRANSPARENT, if hot { TEXT } else { TEXT2 }),
    };
    if !enabled && kind != Btn::Primary {
        fill = fill.gamma_multiply(0.45);
        edge = edge.gamma_multiply(0.45);
        fg = fg.gamma_multiply(0.45);
    }
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_SM), fill);
    if edge != Color32::TRANSPARENT {
        p.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, edge), StrokeKind::Inside);
    }
    let mut x = rect.left() + pad;
    if let Some(g) = glyph {
        paint_icon(ui, egui::pos2(x + 7.0, rect.center().y), g, 14.0, fg);
        x += icon_w;
    }
    if !text.is_empty() {
        ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    if resp.has_focus() && enabled {
        ui.painter().rect_stroke(rect.expand(1.0), CornerRadius::same(R_SM + 1), Stroke::new(2.0, accent()), StrokeKind::Outside);
    }
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default })
}

/// Primary action: ink fill, dark text. One per view.
pub fn ink_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Primary, button_glyph(text), text, enabled)
}

pub fn ghost_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Ghost, button_glyph(text), text, enabled)
}

pub fn danger_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Danger, button_glyph(text), text, enabled)
}

/// The icon the old app put on a secondary button with this label.
fn button_glyph(text: &str) -> Option<&'static str> {
    use crate::icons::*;
    let t = text.to_ascii_lowercase();
    Some(match t.as_str() {
        "refresh" | "refresh pings" | "run again" | "re-check" | "check again" | "reconnect" => REFRESH_CW,
        "start test" | "run" | "run test" | "start" => PLAY,
        "copy" => COPY,
        "connect" => PLUG,
        "disconnect" => UNPLUG,
        "change location" => MAP_PIN,
        "restore" | "undo" | "revert" | "revert all" => UNDO_2,
        "restore everything" => ROTATE_CCW,
        "remove" | "delete" | "forget" => TRASH_2,
        "import" => DOWNLOAD,
        "install" => DOWNLOAD,
        "scan" | "scan again" => SCAN_SEARCH,
        "open" | "download page" | "open in steam" => EXTERNAL_LINK,
        "check" => SHIELD_CHECK,
        "quarantine" => ARCHIVE,
        "dismiss" | "cancel" | "close" => return None,
        _ => return None,
    })
}

pub fn quiet_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Quiet, None, text, enabled)
}

// ── Segmented tabs (`.seg`) ─────────────────────────────────

/// bg2 tray with a hairline, 2px inset; 26px tabs, 12/500, text2; the
/// selected one bg5 and text. Returns the clicked id.
pub fn seg<'a>(ui: &mut Ui, items: &[(&'a str, &str, Option<&str>)], cur: &str) -> Option<&'a str> {
    let mut clicked = None;
    Frame::new().fill(BG2).stroke(Stroke::new(1.0, BORDER)).corner_radius(CornerRadius::same(R)).inner_margin(Margin::same(2)).show(
        ui,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                for (id, label, glyph) in items {
                    let sel = cur == *id;
                    let galley = ui.painter().layout_no_wrap(label.to_string(), medium(12.0), Color32::PLACEHOLDER);
                    let iw = if glyph.is_some() { 20.0 } else { 0.0 };
                    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + iw + 24.0, 26.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, sel, *label));
                    let fg = if sel || resp.hovered() { TEXT } else { TEXT2 };
                    if sel {
                        ui.painter().rect_filled(rect, CornerRadius::same(R_SM), BG5);
                    }
                    let mut x = rect.left() + 12.0;
                    if let Some(g) = glyph {
                        paint_icon(ui, egui::pos2(x + 7.0, rect.center().y), g, 14.0, fg);
                        x += iw;
                    }
                    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
                    if resp.has_focus() {
                        ui.painter().rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(2.0, accent()), StrokeKind::Inside);
                    }
                    if resp.clicked() {
                        clicked = Some(*id);
                    }
                }
            });
        },
    );
    ui.add_space(12.0);
    clicked
}

// ── Callout (`.alert`) ──────────────────────────────────────

/// bg3, a border tinted by tone, radius 6, a 16px tone icon, 12px text2.
pub fn callout(ui: &mut Ui, tone: Color32, text: &str) {
    callout_lead(ui, tone, "", text);
}

/// A callout whose first words are bold (`<b>Lead.</b> rest`).
pub fn callout_lead(ui: &mut Ui, tone: Color32, lead: &str, text: &str) {
    let (glyph, ic, edge) = if tone == ORANGE {
        (icons::TRIANGLE_ALERT, ORANGE, ORANGE.gamma_multiply(0.35))
    } else if tone == RED {
        (icons::OCTAGON_ALERT, RED, RED.gamma_multiply(0.4))
    } else if tone == GREEN {
        (icons::CIRCLE_CHECK, GREEN, BORDER2)
    } else if tone == TEXT3 || tone == TEXT4 || tone == TEXT2 {
        (icons::INFO, TEXT3, BORDER2)
    } else {
        (icons::INFO, accent(), BORDER2)
    };
    callout_with(ui, glyph, ic, edge, lead, text);
}

/// A callout with its own icon (the legacy "Safe with anti-cheat" alert
/// carries a shield): neutral border, icon in `ic`.
pub fn callout_glyph(ui: &mut Ui, glyph: &str, ic: Color32, lead: &str, text: &str) {
    callout_with(ui, glyph, ic, BORDER2, lead, text);
}

fn callout_with(ui: &mut Ui, glyph: &str, ic: Color32, edge: Color32, lead: &str, text: &str) {
    Frame::new()
        .fill(BG3)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(R))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.with_layout(Layout::top_down(Align::Min), |ui| icon(ui, glyph, 16.0, ic));
                ui.vertical(|ui| {
                    let mut job = egui::text::LayoutJob::default();
                    if !lead.is_empty() {
                        job.append(lead, 0.0, egui::TextFormat::simple(semibold(12.0), TEXT));
                        job.append(" ", 0.0, egui::TextFormat::simple(regular(12.0), TEXT2));
                    }
                    job.append(text, 0.0, egui::TextFormat::simple(regular(12.0), TEXT2));
                    ui.label(job);
                });
            });
        });
}

// ── Page header ─────────────────────────────────────────────

/// Title 18/600 and a 12px text3 sub-line, 16px below.
pub fn page_header(ui: &mut Ui, title: &str, sub: &str) {
    page_header_actions(ui, title, sub, |_| {});
}

/// Page header with actions on the right, aligned to the sub-line.
pub fn page_header_actions(ui: &mut Ui, title: &str, sub: &str, actions: impl FnOnce(&mut Ui)) {
    let id = ui.next_auto_id().with("header-actions");
    let known: Option<f32> = ui.ctx().data(|d| d.get_temp(id));
    ui.horizontal(|ui| {
        let avail = ui.available_width();
        let text_w = (avail - known.unwrap_or(240.0) - 24.0).max(avail * 0.4);
        ui.vertical(|ui| {
            ui.set_max_width(text_w);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(semibold(18.0)).color(TEXT));
            if !sub.is_empty() {
                ui.label(RichText::new(sub).size(12.0).color(TEXT3));
            }
        });
        let r = ui.with_layout(Layout::right_to_left(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            actions(ui)
        });
        let used = r.response.rect.width();
        if known.is_none_or(|k| (k - used).abs() > 0.5) {
            ui.ctx().data_mut(|d| d.insert_temp(id, used));
            ui.ctx().request_discard("header actions measured");
        }
    });
    ui.add_space(16.0);
}

/// `label  value` pair in a key/value grid: 12px text3 label, mono value.
pub fn kv(ui: &mut Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).color(TEXT3).size(12.0));
    ui.label(RichText::new(v).font(mono(12.0)).color(TEXT));
    ui.end_row();
}

// ── Data blocks ─────────────────────────────────────────────

/// One cell of a stat strip.
pub struct Stat<'a> {
    pub label: String,
    pub value: String,
    pub unit: &'a str,
    pub sub: String,
    pub spark: Option<(&'a std::collections::VecDeque<f32>, Color32)>,
}

/// `.stat-strip`: one bordered bg3 band, equal cells split by hairlines;
/// label 12px text3, value mono 22px, optional sub-line and sparkline.
pub fn stat_strip(ui: &mut Ui, cells: &[Stat<'_>]) {
    if cells.is_empty() {
        return;
    }
    Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER)).corner_radius(CornerRadius::same(R_LG)).show(ui, |ui| {
        let total = ui.available_width();
        let per_row = ((total / 160.0).floor() as usize).clamp(1, cells.len());
        let w = total / per_row as f32;
        for (ri, chunk) in cells.chunks(per_row).enumerate() {
            if ri > 0 {
                hairline(ui);
            }
            let top = ui.cursor().min;
            let mut max_h: f32 = 0.0;
            let mut rects = Vec::new();
            for (i, c) in chunk.iter().enumerate() {
                let rect = Rect::from_min_size(top + vec2(i as f32 * w, 0.0), vec2(w, 0.0));
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(rect.with_max_y(rect.top() + 400.0)), |ui| {
                    Frame::new().inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        ui.set_width(w - 28.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(&c.label).size(12.0).color(TEXT3)).truncate());
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            ui.add(egui::Label::new(RichText::new(&c.value).font(mono_medium(22.0)).color(TEXT)).truncate());
                            if !c.unit.is_empty() {
                                ui.label(RichText::new(c.unit).size(12.0).color(TEXT3));
                            }
                        });
                        if !c.sub.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&c.sub).size(11.0).color(TEXT3)).truncate());
                        }
                        if let Some((h, col)) = c.spark {
                            ui.add_space(6.0);
                            crate::panels::sparkline(ui, h, col);
                        }
                    });
                });
                max_h = max_h.max(r.response.rect.height());
                rects.push(r.response.rect);
            }
            for r in rects.iter().take(rects.len().saturating_sub(1)) {
                let x = r.left() + w;
                ui.painter().vline(x, top.y..=top.y + max_h, Stroke::new(1.0, BORDER));
            }
            ui.allocate_rect(Rect::from_min_size(top, vec2(total, max_h)), Sense::hover());
        }
    });
}

/// `.hw-kv`: a strip of small key/value cells split by hairlines (11px
/// text3 key, mono 12 value), as the first block of a section.
pub fn kv_strip(ui: &mut Ui, items: &[(&str, String)]) {
    begin_flush(ui);
    let inner = ui.available_rect_before_wrap();
    let span = bleed().unwrap_or(inner.x_range());
    let total = span.span();
    let per_row = ((total / 120.0).floor() as usize).clamp(1, items.len().max(1));
    let w = total / per_row as f32;
    for (ri, chunk) in items.chunks(per_row).enumerate() {
        if ri > 0 {
            hairline(ui);
        }
        let top = ui.cursor().top();
        let h = 46.0;
        for (i, (k, v)) in chunk.iter().enumerate() {
            let rect = Rect::from_min_size(egui::pos2(span.min + i as f32 * w, top), vec2(w, h));
            let p = ui.painter();
            p.text(rect.left_top() + vec2(14.0, 9.0), Align2::LEFT_TOP, *k, regular(11.0), TEXT3);
            let max_chars = ((w - 28.0) / 7.2).max(4.0) as usize;
            let shown =
                if v.chars().count() > max_chars { format!("{}…", v.chars().take(max_chars - 1).collect::<String>()) } else { v.clone() };
            p.text(rect.left_top() + vec2(14.0, 25.0), Align2::LEFT_TOP, shown, mono(12.0), TEXT);
            if i + 1 < chunk.len() {
                p.vline(rect.right(), rect.y_range(), Stroke::new(1.0, BORDER));
            }
        }
        ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    }
    end_flush(ui, true);
}

/// A small section sub-heading band (`.hw-subhead`, `.ts-group`).
pub fn subhead(ui: &mut Ui, title: &str, desc: &str) {
    begin_flush(ui);
    let bg = ui.painter().add(Shape::Noop);
    let inset = if bleed().is_some() { 0 } else { 14 };
    let r = Frame::new().inner_margin(Margin { left: inset, right: inset, top: 12, bottom: 8 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(title).font(semibold(12.0)).color(TEXT2));
        if !desc.is_empty() {
            ui.label(RichText::new(desc).size(12.0).color(TEXT3));
        }
    });
    let x = bleed().unwrap_or(r.response.rect.x_range());
    ui.painter().set(bg, Shape::rect_filled(Rect::from_x_y_ranges(x, r.response.rect.y_range()), 0.0, BG2));
    end_flush(ui, true);
}

// ── Inputs ──────────────────────────────────────────────────

/// A core / option chip (`.hw-core`): 24px, bg4 + border2; pressed = accent
/// border on the accent tint.
pub fn chip(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), regular(11.0), Color32::PLACEHOLDER);
    let (rect, resp) =
        ui.allocate_exact_size(vec2((galley.size().x + 12.0).max(32.0), 24.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
    let hot = enabled && resp.hovered();
    let (fill, edge, fg) =
        if on { (accent_soft(), accent(), TEXT) } else { (if hot { BG5 } else { BG4 }, BORDER2, if hot { TEXT } else { TEXT2 }) };
    let a = if enabled { 1.0 } else { 0.45 };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_SM), fill.gamma_multiply(a));
    p.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, edge.gamma_multiply(a)), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() / 2.0, galley, fg.gamma_multiply(a));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(1.0), CornerRadius::same(R_SM + 1), Stroke::new(2.0, accent()), StrokeKind::Outside);
    }
    resp
}

/// `input[type=range]`: 4px bg5 rail, 14px text-coloured thumb with a bg3
/// ring. Returns true when the value changed.
pub fn slider(ui: &mut Ui, value: &mut i64, min: i64, max: i64, step: i64, width: f32, label: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::slider(true, *value as f64, label));
    let span = (max - min).max(1) as f32;
    let rail = Rect::from_center_size(rect.center(), vec2(rect.width() - 14.0, 4.0));
    let before = *value;
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - rail.left()) / rail.width()).clamp(0.0, 1.0);
        let raw = min as f32 + t * span;
        let st = step.max(1) as f32;
        *value = (((raw - min as f32) / st).round() * st) as i64 + min;
        *value = (*value).clamp(min, max);
    }
    if resp.has_focus() {
        let (l, r) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
        if l {
            *value = (*value - step.max(1)).max(min);
        }
        if r {
            *value = (*value + step.max(1)).min(max);
        }
    }
    let t = (*value - min) as f32 / span;
    let p = ui.painter();
    p.rect_filled(rail, CornerRadius::same(2), BG5);
    let c = egui::pos2(rail.left() + t * rail.width(), rail.center().y);
    p.circle_filled(c, 8.0, BORDER2);
    p.circle_filled(c, 7.0, BG3);
    p.circle_filled(c, 5.0, TEXT);
    if resp.has_focus() {
        p.circle_stroke(c, 8.0, Stroke::new(2.0, accent()));
    }
    *value != before
}

/// A text input (`input[type=text]`): bg4, border2, radius 4, 12px, 28px high.
pub fn input(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(RichText::new(hint).color(TEXT4))
            .font(regular(12.0))
            .margin(Margin::symmetric(9, 6))
            .min_size(Vec2::new(0.0, 28.0))
            .desired_width(width),
    )
}

// ── Page-level layout ───────────────────────────────────────

/// The inline spec line under a page header (`.sm-specs`): 12px text3 keys,
/// 12px text2 values, 20px between pairs, wrapping.
pub fn specs(ui: &mut Ui, items: &[(&str, String)]) {
    ui.add_space(-6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = 16.0;
        ui.spacing_mut().item_spacing = vec2(20.0, 6.0);
        for (i, (k, v)) in items.iter().enumerate() {
            // A pair wraps as one piece.
            let kw = ui.painter().layout_no_wrap(k.to_string(), regular(12.0), TEXT3).size().x;
            let vw = ui.painter().layout_no_wrap(v.clone(), medium(12.0), TEXT).size().x;
            if i > 0 && ui.cursor().left() + kw + 6.0 + vw > ui.max_rect().right() {
                ui.end_row();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(*k).size(12.0).color(TEXT3));
                ui.add(egui::Label::new(RichText::new(v).font(medium(12.0)).color(TEXT)).truncate());
            });
        }
    });
    ui.add_space(14.0);
}

/// `.grid2`: two equal columns 12px apart; one column below 700px.
pub fn grid2(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let total = ui.available_width();
    if total < 700.0 {
        left(ui);
        ui.add_space(12.0);
        right(ui);
        return;
    }
    let w = (total - 12.0) / 2.0;
    let top = ui.cursor().min;
    let l = ui.scope_builder(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(w, f32::INFINITY))).layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_width(w);
            left(ui)
        },
    );
    let r = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(top + vec2(w + 12.0, 0.0), vec2(w, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_width(w);
            right(ui)
        },
    );
    let bottom = l.response.rect.bottom().max(r.response.rect.bottom());
    ui.allocate_rect(Rect::from_min_max(top, egui::pos2(top.x + total, bottom)), Sense::hover());
}

/// An audit line (`.audit-row`): mono 11 time (text4), mono 11 action in its
/// tone, 12px text3 detail; hairline between lines.
pub fn audit_row(ui: &mut Ui, sep: bool, ts: &str, action: &str, tone: Color32, detail: &str) {
    if sep {
        hairline(ui);
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add_sized([118.0, 18.0], egui::Label::new(RichText::new(ts).font(mono(11.0)).color(TEXT4)).truncate());
        ui.add_sized([56.0, 18.0], egui::Label::new(RichText::new(action).font(mono_medium(11.0)).color(tone)).truncate());
        ui.add(egui::Label::new(RichText::new(detail).size(12.0).color(TEXT3)).wrap());
    });
}

/// A form field label (`.hw-field > span`): 11px text3, optional text4 hint.
pub fn field_label(ui: &mut Ui, label: &str, hint: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(label).size(11.0).color(TEXT3));
        if !hint.is_empty() {
            ui.label(RichText::new(hint).size(11.0).color(TEXT4));
        }
    });
}

/// One labelled slider of a `.hw-sliders` strip.
pub struct SliderCell<'a> {
    pub label: &'a str,
    pub value: &'a mut i64,
    pub min: i64,
    pub max: i64,
    pub step: i64,
    pub unit: &'a str,
    pub fmt: Option<fn(i64) -> String>,
    pub enabled: bool,
}

impl<'a> SliderCell<'a> {
    pub fn new(label: &'a str, value: &'a mut i64, min: i64, max: i64, step: i64, unit: &'a str) -> Self {
        Self { label, value, min, max, step, unit, fmt: None, enabled: true }
    }
    /// Show the value through `f` instead of "value unit".
    pub fn fmt(mut self, f: fn(i64) -> String) -> Self {
        self.fmt = Some(f);
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

/// `.hw-sliders`: equal cells edge to edge, hairlines around and between;
/// label left (12px text2), mono value right, the range under them.
/// Returns true when a value changed.
pub fn slider_strip(ui: &mut Ui, cells: &mut [SliderCell<'_>]) -> bool {
    let mut changed = false;
    if bleed().is_some() && !just_after_flush(ui) {
        hairline(ui);
    }
    flush_block(ui, |ui| {
        let inner = ui.available_rect_before_wrap();
        let span = bleed().unwrap_or(inner.x_range());
        let per_row = if span.span() < 560.0 { 1 } else { cells.len().max(1) };
        let w = span.span() / per_row as f32;
        let n = cells.len();
        for (ri, chunk) in cells.chunks_mut(per_row).enumerate() {
            if ri > 0 {
                hairline(ui);
            }
            let h = 64.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let top = row.top();
            let len = chunk.len();
            for (i, c) in chunk.iter_mut().enumerate() {
                let rect = Rect::from_min_size(egui::pos2(span.min + i as f32 * w, top), vec2(w, h));
                let p = ui.painter();
                let a = if c.enabled { 1.0 } else { 0.4 };
                p.text(rect.left_top() + vec2(14.0, 12.0), Align2::LEFT_TOP, c.label, regular(12.0), TEXT2.gamma_multiply(a));
                let sign = if c.min < 0 && *c.value > 0 { "+" } else { "" };
                let shown = match c.fmt {
                    Some(f) => f(*c.value),
                    None if c.unit.is_empty() => format!("{sign}{}", c.value),
                    None => format!("{sign}{} {}", c.value, c.unit),
                };
                p.text(rect.right_top() + vec2(-14.0, 12.0), Align2::RIGHT_TOP, shown, mono_medium(12.0), TEXT.gamma_multiply(a));
                let sr = Rect::from_min_size(rect.left_top() + vec2(14.0, 34.0), vec2(w - 28.0, 20.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sr).id_salt((ri, i)));
                if !c.enabled {
                    child.disable();
                }
                changed |= slider(&mut child, c.value, c.min, c.max, c.step, sr.width(), c.label);
                if i + 1 < len && ri * per_row + i + 1 < n {
                    ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(1.0, BORDER));
                }
            }
        }
    });
    changed
}
