//! The parts every page is made of: panels with rows, switches, tags, buttons, tabs, notices, number tiles,
//! sliders and inputs.

use crate::icons;
use crate::theme::*;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, vec2,
};

/// The room between a panel's edge and what is in it.
const PAD: i8 = 18;
/// The height of the cut between two rows.
const CUT: f32 = 2.0;
/// The height of buttons and inputs.
const CONTROL: f32 = 34.0;

// Icons
/// A Lucide icon glyph (see `icons.rs`), `size` px square, vertically centred.
pub fn icon(ui: &mut Ui, glyph: &str, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size.max(16.0)), Sense::hover());
    paint_icon(ui, rect.center(), glyph, size, color);
    resp
}

pub fn paint_icon(ui: &Ui, center: egui::Pos2, glyph: &str, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, glyph, icon_font(size), color);
}

// Sections and the blocks inside them
/// The section body being drawn. Free content in it is inset by `PAD`; rows,
/// strips and cuts run to the panel's edges. A row draws the cut under it
/// only when something follows, the first flush block sits at the top of the
/// panel and the last one on its bottom edge.
struct Body {
    /// The panel's edges (the inset body is `PAD` inside them).
    left: f32,
    right: f32,
    /// Where the body's content starts.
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
            ui.painter().set(idx, Shape::hline(egui::Rangef::new(body.left, body.right), y, Stroke::new(CUT, BORDER)));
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
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), CUT), Sense::hover());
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

/// A section: its title on the ground with the actions at the right, and a
/// panel under it with the rows.
pub fn section<R>(ui: &mut Ui, title: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    section_icon(ui, section_glyph(title), title, actions, body)
}

/// The sign in front of a section's title, by what the title speaks of.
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

/// A section with a quiet subtitle after its title.
pub fn section_sub<R>(ui: &mut Ui, title: &str, sub: &str, actions: impl FnOnce(&mut Ui), body: impl FnOnce(&mut Ui) -> R) -> R {
    section_full(ui, section_glyph(title), title, |ui| sub_label(ui, sub), actions, body)
}

/// A section with a chosen icon and a subtitle after the title.
pub fn section_full_icon<R>(ui: &mut Ui, glyph: &str, title: &str, sub: &str, body: impl FnOnce(&mut Ui) -> R) -> R {
    section_full(ui, Some(glyph), title, |ui| sub_label(ui, sub), |_| {}, body)
}

/// A section with state tags right after its title.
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
        ui.label(RichText::new(sub).size(13.0).color(TEXT3));
    }
}

/// A panel without a title.
pub fn card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(BG3)
        .corner_radius(CornerRadius::same(R_LG))
        .inner_margin(Margin::symmetric(PAD, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// A section with a count right after its title.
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
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), CONTROL + 4.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        if let Some(g) = glyph {
            icon(ui, g, 18.0, accent());
        }
        ui.label(RichText::new(title).font(semibold(17.0)).color(TEXT));
        lead(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), actions);
    });
    ui.add_space(6.0);
    Frame::new()
        .fill(BG3)
        .corner_radius(CornerRadius::same(R_LG))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let card = ui.max_rect();
            let out = Frame::new().inner_margin(Margin { left: PAD, right: PAD, top: 10, bottom: 0 }).show(ui, |ui| {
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
                    ui.painter().set(idx, Shape::hline(egui::Rangef::new(body.left, body.right), y, Stroke::new(CUT, BORDER)));
                }
                if (end - body.flush_end).abs() >= 0.5 {
                    // Free content last: room under it.
                    ui.add_space(16.0);
                } else {
                    // A flush block last: it sits on the panel's bottom edge.
                    ui.add_space(-CUT);
                }
                r
            });
            out.inner
        })
        .inner
}

/// A quiet count or state in a section's title line.
pub fn meta(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(TEXT3));
}

pub fn hairline(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), CUT), Sense::hover());
    let x = bleed().unwrap_or(r.x_range());
    ui.painter().hline(x, r.center().y, Stroke::new(CUT, BORDER));
}

/// Free content inside a section (text, inputs, grids).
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
        .inner_margin(Margin { left: PAD, right: PAD, top: 12, bottom: 16 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            f(ui)
        })
        .inner
}

/// A quieter note.
pub fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT3));
}

/// One row: an optional icon, the name with its tags, a line about it, and
/// the controls on the right. The controls keep the width they measured last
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
    let inset = if bleed().is_some() { 0 } else { PAD };
    let id = ui.next_auto_id().with("row-controls");
    let known: Option<f32> = ui.ctx().data(|d| d.get_temp(id));
    let bg = ui.painter().add(Shape::Noop);
    let r = Frame::new().inner_margin(Margin::symmetric(inset, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(30.0);
        let mut open = false;
        let r = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some((g, c)) = spec.icon {
                icon(ui, g, 20.0, c);
            }
            let avail = ui.available_width();
            let right_w = known.unwrap_or(160.0).min(avail * 0.6);
            let text_w = (avail - right_w - 20.0).clamp(120.0, 720.0);
            ui.vertical(|ui| {
                ui.set_width(text_w);
                open = text_block(ui, &spec);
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
        });
        if open {
            explanation(ui, &spec.more);
        }
        r.inner
    });
    let rect = r.response.rect;
    if ui.rect_contains_pointer(rect) {
        let x = bleed().unwrap_or(rect.x_range());
        let over = Rect::from_x_y_ranges(x, rect.y_range()).shrink(5.0);
        ui.painter().set(bg, Shape::rect_filled(over, CornerRadius::same(R), SURFACE));
    }
    end_flush(ui, true);
    r.inner
}

/// A row whose controls are too wide for the right edge (sliders, core
/// pickers, an editor with its button): text on top, controls on a line
/// below, left to right, under the text.
pub fn row_stacked<R>(ui: &mut Ui, spec: RowSpec<'_>, controls: impl FnOnce(&mut Ui) -> R) -> R {
    begin_flush(ui);
    let inset = if bleed().is_some() { 0 } else { PAD };
    let out = Frame::new()
        .inner_margin(Margin { left: inset, right: inset, top: 14, bottom: 16 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut open = false;
            let r = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let indent = if let Some((g, c)) = spec.icon {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| icon(ui, g, 20.0, c));
                    34.0
                } else {
                    0.0
                };
                ui.vertical(|ui| open = text_block(ui, &spec));
                indent
            });
            if open {
                explanation(ui, &spec.more);
            }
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

/// A row's words. True when its explanation is open.
fn text_block(ui: &mut Ui, spec: &RowSpec<'_>) -> bool {
    let (name, tags, desc, tip) = (spec.name, &spec.tags, spec.desc, spec.tip);
    ui.spacing_mut().item_spacing.y = 3.0;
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
        text(ui, RichText::new(name).font(medium(15.0)).color(TEXT), &mut clicked)
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
            text(ui, RichText::new(name).font(medium(15.0)).color(TEXT), &mut clicked);
            for (t, c) in tags {
                tag(ui, t, *c);
            }
            if can_open {
                let glyph = if open { crate::icons::CHEVRON_UP } else { crate::icons::CHEVRON_DOWN };
                let hint = if open { "Hide the explanation" } else { "Click the text for a longer, simpler explanation" };
                let r = ui
                    .add(egui::Label::new(RichText::new(glyph).font(crate::theme::icon_font(15.0)).color(TEXT3)).sense(Sense::click()))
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
        text(ui, RichText::new(desc).size(13.0).color(TEXT3), &mut clicked);
    }
    if clicked {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(id, open));
    }
    open
}

/// What a row says about itself when its text is clicked.
fn explanation(ui: &mut Ui, parts: &[(&str, String)]) {
    ui.add_space(10.0);
    Frame::new().fill(BG2).corner_radius(R).inner_margin(Margin::symmetric(16, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, (heading, body)) in parts.iter().enumerate() {
            if i > 0 {
                ui.add_space(9.0);
            }
            ui.label(RichText::new(*heading).font(semibold(13.0)).color(accent()));
            ui.label(RichText::new(body).size(13.5).color(TEXT2));
        }
    });
}

/// A line about the whole section, over its rows.
pub fn card_sub(ui: &mut Ui, text: &str) {
    begin_flush(ui);
    let inset = if bleed().is_some() { 0 } else { PAD };
    Frame::new().inner_margin(Margin::symmetric(inset, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).size(13.0).color(TEXT2));
    });
    end_flush(ui, true);
}

/// What a section says when it holds nothing.
pub fn empty(ui: &mut Ui, text: &str) {
    begin_flush(ui);
    Frame::new().inner_margin(Margin::symmetric(0, 24)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| ui.label(RichText::new(text).size(14.0).color(TEXT3)));
    });
    end_flush(ui, false);
}

// Switch, tags, dots
/// A switch: grey with its knob at the left when off, in the accent with a
/// dark knob at the right when on. `label` is what screen readers announce
/// (and what tests find it by).
pub fn switch(ui: &mut Ui, on: bool, enabled: bool, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, on, label));
    let t = ui.ctx().animate_bool(resp.id, on);
    let a = if enabled { 1.0 } else { 0.4 };
    let off = if enabled && resp.hovered() { BORDER2 } else { BG5 };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(13), lerp(off, accent(), t).gamma_multiply(a));
    let x = egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, t);
    p.circle_filled(egui::pos2(x, rect.center().y), 9.0, lerp(TEXT2, ON_INK, t).gamma_multiply(a));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), CornerRadius::same(15), Stroke::new(2.0, TEXT), StrokeKind::Outside);
    }
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::NotAllowed })
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A tag: a word on a tint of its colour; quiet ones on grey.
pub fn tag(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let quiet = color == TEXT2 || color == TEXT3 || color == TEXT4;
    let (ink, ground) = if quiet { (TEXT2, BG4) } else { (color, color.gamma_multiply(0.16)) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), medium(12.0), ink);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 22.0), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().rect_filled(rect, CornerRadius::same(7), ground);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    resp
}

/// A small round light.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(8.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

// Buttons
#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    /// The accent with dark text: the one thing to do on a page.
    Primary,
    /// Grey: everything else.
    Ghost,
    /// Grey with red text.
    Danger,
    /// Only its text, until the pointer is on it.
    Quiet,
}

pub fn button(ui: &mut Ui, kind: Btn, glyph: Option<&str>, text: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), medium(13.5), Color32::PLACEHOLDER);
    let icon_w = match (glyph, text.is_empty()) {
        (Some(_), true) => 16.0,
        (Some(_), false) => 23.0,
        _ => 0.0,
    };
    let pad = match kind {
        _ if text.is_empty() => 9.0,
        Btn::Quiet => 10.0,
        _ => 15.0,
    };
    let size = vec2((galley.size().x + icon_w + 2.0 * pad).max(CONTROL), CONTROL);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let down = enabled && resp.is_pointer_button_down_on();
    let (mut fill, mut fg) = match kind {
        Btn::Primary if !enabled => (BG4, TEXT4),
        Btn::Primary => (if hot || down { mix(Color32::WHITE, 0.35, accent()) } else { accent() }, ON_INK),
        Btn::Ghost => (if hot { BG5 } else { BG4 }, TEXT),
        Btn::Danger => (if hot { mix(RED, 0.22, BG4) } else { BG4 }, RED),
        Btn::Quiet => (if hot { BG4 } else { Color32::TRANSPARENT }, if hot { TEXT } else { TEXT2 }),
    };
    if !enabled && kind != Btn::Primary {
        fill = fill.gamma_multiply(0.45);
        fg = fg.gamma_multiply(0.45);
    }
    ui.painter().rect_filled(if down { rect.shrink(1.0) } else { rect }, CornerRadius::same(R), fill);
    let mut x = rect.left() + pad;
    if let Some(g) = glyph {
        paint_icon(ui, egui::pos2(x + 8.0, rect.center().y), g, 16.0, fg);
        x += icon_w;
    }
    if !text.is_empty() {
        ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    if resp.has_focus() && enabled {
        ui.painter().rect_stroke(rect.expand(1.0), CornerRadius::same(R + 1), Stroke::new(2.0, TEXT), StrokeKind::Outside);
    }
    resp.on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default })
}

/// The one thing to do on a page.
pub fn ink_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Primary, button_glyph(text), text, enabled)
}

pub fn ghost_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Ghost, button_glyph(text), text, enabled)
}

pub fn danger_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    button(ui, Btn::Danger, button_glyph(text), text, enabled)
}

/// The sign on a button with this label.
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

// Tabs inside a page
/// The chosen one is light with dark text, the others grey. Gives the id that
/// was clicked.
pub fn seg<'a>(ui: &mut Ui, items: &[(&'a str, &str, Option<&str>)], cur: &str) -> Option<&'a str> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (id, label, glyph) in items {
            let sel = cur == *id;
            let galley = ui.painter().layout_no_wrap(label.to_string(), medium(13.5), Color32::PLACEHOLDER);
            let iw = if glyph.is_some() { 23.0 } else { 0.0 };
            let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + iw + 28.0, CONTROL), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, sel, *label));
            let (fill, fg) = match (sel, resp.hovered()) {
                (true, _) => (TEXT, ON_INK),
                (_, true) => (BG4, TEXT),
                _ => (BG3, TEXT2),
            };
            ui.painter().rect_filled(rect, CornerRadius::same(17), fill);
            let mut x = rect.left() + 14.0;
            if let Some(g) = glyph {
                paint_icon(ui, egui::pos2(x + 8.0, rect.center().y), g, 16.0, fg);
                x += iw;
            }
            ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
            if resp.has_focus() {
                ui.painter().rect_stroke(rect, CornerRadius::same(17), Stroke::new(2.0, accent()), StrokeKind::Outside);
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                clicked = Some(*id);
            }
        }
    });
    ui.add_space(12.0);
    clicked
}

// Notices
/// A notice on a tint of its tone.
pub fn callout(ui: &mut Ui, tone: Color32, text: &str) {
    callout_lead(ui, tone, "", text);
}

/// A notice whose first words are bold.
pub fn callout_lead(ui: &mut Ui, tone: Color32, lead: &str, text: &str) {
    let (glyph, ic) = if tone == ORANGE {
        (icons::TRIANGLE_ALERT, ORANGE)
    } else if tone == RED {
        (icons::OCTAGON_ALERT, RED)
    } else if tone == GREEN {
        (icons::CIRCLE_CHECK, GREEN)
    } else if tone == TEXT3 || tone == TEXT4 || tone == TEXT2 {
        (icons::INFO, TEXT3)
    } else {
        (icons::INFO, accent())
    };
    callout_glyph(ui, glyph, ic, lead, text);
}

/// A notice with an icon of its own.
pub fn callout_glyph(ui: &mut Ui, glyph: &str, ic: Color32, lead: &str, text: &str) {
    let ground = if ic == TEXT3 { BG2 } else { mix(ic, 0.10, BG2) };
    Frame::new().fill(ground).corner_radius(CornerRadius::same(R_LG)).inner_margin(Margin::symmetric(16, 13)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.with_layout(Layout::top_down(Align::Min), |ui| icon(ui, glyph, 19.0, ic));
            ui.vertical(|ui| {
                let mut job = egui::text::LayoutJob::default();
                if !lead.is_empty() {
                    job.append(lead, 0.0, egui::TextFormat::simple(semibold(13.5), TEXT));
                    job.append(" ", 0.0, egui::TextFormat::simple(regular(13.5), TEXT2));
                }
                job.append(text, 0.0, egui::TextFormat::simple(regular(13.5), TEXT2));
                ui.label(job);
            });
        });
    });
}

// Page header
/// The page's name, large, and a line on what it is for.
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
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.label(RichText::new(title).font(wide(32.0)).color(TEXT));
            if !sub.is_empty() {
                ui.label(RichText::new(sub).size(14.5).color(TEXT2));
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

/// A name and its value in a grid.
pub fn kv(ui: &mut Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).color(TEXT3).size(13.0));
    ui.label(RichText::new(v).font(medium(13.0)).color(TEXT));
    ui.end_row();
}

// Data blocks
/// One cell of a stat strip.
pub struct Stat<'a> {
    pub label: String,
    pub value: String,
    pub unit: &'a str,
    pub sub: String,
    pub spark: Option<(&'a std::collections::VecDeque<f32>, Color32)>,
}

/// Numbers that live: a tile for each, with what it was in the last minute
/// along the foot of it.
pub fn stat_strip(ui: &mut Ui, cells: &[Stat<'_>]) {
    if cells.is_empty() {
        return;
    }
    const HIGH: f32 = 122.0;
    let gap = 10.0;
    let total = ui.available_width();
    let per_row = (((total + gap) / 176.0).floor() as usize).clamp(1, cells.len());
    let w = (total - gap * (per_row as f32 - 1.0)) / per_row as f32;
    for chunk in cells.chunks(per_row) {
        let (row, _) = ui.allocate_exact_size(vec2(total, HIGH), Sense::hover());
        for (i, c) in chunk.iter().enumerate() {
            let rect = Rect::from_min_size(row.min + vec2(i as f32 * (w + gap), 0.0), vec2(w, HIGH));
            stat_tile(ui, rect, c);
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

/// One number on a tile of its own.
pub fn stat_tile(ui: &Ui, rect: Rect, c: &Stat<'_>) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, CornerRadius::same(R_LG), BG3);
    if let Some((h, col)) = c.spark {
        crate::panels::sparkline(&p, rect.with_min_y(rect.bottom() - rect.height() * 0.42), h, col);
    }
    let left = rect.left() + 16.0;
    let line = |y: f32, text: &str, font: egui::FontId, col: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, col);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 30.0);
        let g = p.layout_job(job);
        let wide = g.size().x;
        p.galley(egui::pos2(left, rect.top() + y), g, col);
        wide
    };
    line(13.0, &c.label, medium(13.0), TEXT2);
    let big = line(32.0, &c.value, wide(30.0), TEXT);
    if !c.unit.is_empty() {
        p.text(egui::pos2(left + big + 4.0, rect.top() + 62.0), Align2::LEFT_BOTTOM, c.unit, medium(14.0), TEXT3);
    }
    line(70.0, &c.sub, regular(12.5), TEXT3);
}

/// Small names with their values side by side, as the first block of a section.
pub fn kv_strip(ui: &mut Ui, items: &[(&str, String)]) {
    begin_flush(ui);
    let inner = ui.available_rect_before_wrap();
    let span = bleed().unwrap_or(inner.x_range());
    let total = span.span();
    let per_row = ((total / 130.0).floor() as usize).clamp(1, items.len().max(1));
    let w = total / per_row as f32;
    for (ri, chunk) in items.chunks(per_row).enumerate() {
        if ri > 0 {
            hairline(ui);
        }
        let top = ui.cursor().top();
        let h = 58.0;
        for (i, (k, v)) in chunk.iter().enumerate() {
            let rect = Rect::from_min_size(egui::pos2(span.min + i as f32 * w, top), vec2(w, h));
            let p = ui.painter();
            p.text(rect.left_top() + vec2(18.0, 11.0), Align2::LEFT_TOP, *k, regular(12.0), TEXT3);
            let max_chars = ((w - 30.0) / 7.4).max(4.0) as usize;
            let shown =
                if v.chars().count() > max_chars { format!("{}…", v.chars().take(max_chars - 1).collect::<String>()) } else { v.clone() };
            p.text(rect.left_top() + vec2(18.0, 30.0), Align2::LEFT_TOP, shown, medium(13.5), TEXT);
            if i + 1 < chunk.len() {
                p.vline(rect.right(), rect.y_range(), Stroke::new(CUT, BORDER));
            }
        }
        ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    }
    end_flush(ui, true);
}

/// A heading between the rows of a section.
pub fn subhead(ui: &mut Ui, title: &str, desc: &str) {
    begin_flush(ui);
    let bg = ui.painter().add(Shape::Noop);
    let inset = if bleed().is_some() { 0 } else { PAD };
    let r = Frame::new().inner_margin(Margin { left: inset, right: inset, top: 13, bottom: 10 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(title).font(semibold(14.0)).color(TEXT));
        if !desc.is_empty() {
            ui.label(RichText::new(desc).size(13.0).color(TEXT3));
        }
    });
    let x = bleed().unwrap_or(r.response.rect.x_range());
    ui.painter().set(bg, Shape::rect_filled(Rect::from_x_y_ranges(x, r.response.rect.y_range()), 0.0, BG2));
    end_flush(ui, true);
}

// Inputs
/// A choice among many (a processor core, an option): in the accent when chosen.
pub fn chip(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), medium(13.0), Color32::PLACEHOLDER);
    let (rect, resp) =
        ui.allocate_exact_size(vec2((galley.size().x + 22.0).max(38.0), 30.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label));
    let hot = enabled && resp.hovered();
    let (fill, fg) = if on { (mix(accent(), 0.2, BG3), accent()) } else { (if hot { BG5 } else { BG4 }, if hot { TEXT } else { TEXT2 }) };
    let a = if enabled { 1.0 } else { 0.45 };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_SM), fill.gamma_multiply(a));
    p.galley(rect.center() - galley.size() / 2.0, galley, fg.gamma_multiply(a));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(1.0), CornerRadius::same(R_SM + 1), Stroke::new(2.0, accent()), StrokeKind::Outside);
    }
    resp
}

/// A slider: the part up to its knob is in the accent. True when the value changed.
pub fn slider(ui: &mut Ui, value: &mut i64, min: i64, max: i64, step: i64, width: f32, label: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::slider(true, *value as f64, label));
    let span = (max - min).max(1) as f32;
    let rail = Rect::from_center_size(rect.center(), vec2(rect.width() - 18.0, 6.0));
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
    let c = egui::pos2(rail.left() + t * rail.width(), rail.center().y);
    p.rect_filled(rail, CornerRadius::same(3), BG5);
    p.rect_filled(rail.with_max_x(c.x), CornerRadius::same(3), accent());
    p.circle_filled(c, 9.0, TEXT);
    if resp.has_focus() {
        p.circle_stroke(c, 11.0, Stroke::new(2.0, accent()));
    }
    *value != before
}

/// A line to type in.
pub fn input(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    // (on the ground itself a field is a panel, in a panel it is a hole)
    let fill = if bleed().is_some() { BG } else { BG3 };
    ui.add(
        egui::TextEdit::singleline(text)
            .background_color(fill)
            .hint_text(RichText::new(hint).color(TEXT4))
            .font(regular(14.0))
            .margin(Margin::symmetric(12, 8))
            .min_size(Vec2::new(0.0, CONTROL))
            .desired_width(width),
    )
}

// Page-level layout
/// Two equal columns; one under the other where there is no room.
pub fn grid2(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let total = ui.available_width();
    if total < 700.0 {
        left(ui);
        ui.add_space(12.0);
        right(ui);
        return;
    }
    let w = (total - 16.0) / 2.0;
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
            .max_rect(Rect::from_min_size(top + vec2(w + 16.0, 0.0), vec2(w, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
        |ui| {
            ui.set_width(w);
            right(ui)
        },
    );
    let bottom = l.response.rect.bottom().max(r.response.rect.bottom());
    ui.allocate_rect(Rect::from_min_max(top, egui::pos2(top.x + total, bottom)), Sense::hover());
}

/// A line of the log: when, how it went, what it was.
pub fn audit_row(ui: &mut Ui, sep: bool, ts: &str, action: &str, tone: Color32, detail: &str) {
    if sep {
        hairline(ui);
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.add_sized([118.0, 18.0], egui::Label::new(RichText::new(ts).size(12.5).color(TEXT4)).truncate());
        ui.add_sized([56.0, 18.0], egui::Label::new(RichText::new(action).font(medium(12.5)).color(tone)).truncate());
        ui.add(egui::Label::new(RichText::new(detail).size(13.0).color(TEXT2)).wrap());
    });
}

/// The name over a field, and a hint after it.
pub fn field_label(ui: &mut Ui, label: &str, hint: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(label).size(12.5).color(TEXT3));
        if !hint.is_empty() {
            ui.label(RichText::new(hint).size(12.5).color(TEXT4));
        }
    });
}

/// One named slider of a strip.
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

/// Sliders side by side, each with its name and value over it. True when one
/// changed.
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
            let h = 76.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let top = row.top();
            let len = chunk.len();
            for (i, c) in chunk.iter_mut().enumerate() {
                let rect = Rect::from_min_size(egui::pos2(span.min + i as f32 * w, top), vec2(w, h));
                let p = ui.painter();
                let a = if c.enabled { 1.0 } else { 0.4 };
                p.text(rect.left_top() + vec2(18.0, 15.0), Align2::LEFT_TOP, c.label, medium(13.5), TEXT2.gamma_multiply(a));
                let sign = if c.min < 0 && *c.value > 0 { "+" } else { "" };
                let shown = match c.fmt {
                    Some(f) => f(*c.value),
                    None if c.unit.is_empty() => format!("{sign}{}", c.value),
                    None => format!("{sign}{} {}", c.value, c.unit),
                };
                p.text(rect.right_top() + vec2(-18.0, 15.0), Align2::RIGHT_TOP, shown, semibold(13.5), TEXT.gamma_multiply(a));
                let sr = Rect::from_min_size(rect.left_top() + vec2(14.0, 41.0), vec2(w - 28.0, 20.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sr).id_salt((ri, i)));
                if !c.enabled {
                    child.disable();
                }
                changed |= slider(&mut child, c.value, c.min, c.max, c.step, sr.width(), c.label);
                if i + 1 < len && ri * per_row + i + 1 < n {
                    ui.painter().vline(rect.right(), rect.y_range(), Stroke::new(CUT, BORDER));
                }
            }
        }
    });
    changed
}
