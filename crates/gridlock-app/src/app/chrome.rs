//! The top bar with the five parts, the line with the open part's tools, and the banners.
use super::*;

/// The height of the top bar and of the line under it.
pub(super) const BAR: f32 = 60.0;
pub(super) const LINE: f32 = 62.0;

impl GridLockApp {
    /// The name, the five parts as signs in their own colour, and the search.
    pub(super) fn top_bar(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let full = ui.max_rect();
        let roomy = full.width() > 1000.0;
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add_space(20.0);
        let (mark, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::hover());
        ui.painter().rect_filled(mark, CornerRadius::same(9), accent());
        paint_icon(ui, mark.center(), crate::icons::LOCK, 17.0, ON_INK);
        if roomy {
            ui.add_space(6.0);
            ui.label(RichText::new("GridLock").font(wide(17.0)).color(TEXT));
        }
        ui.add_space(if roomy { 26.0 } else { 10.0 });
        let open = area_of(self.panel);
        for a in AREAS {
            let on = a.title == open.title;
            if area_sign(ui, a, on, a.title == "Safety" && self.failing() > 0) && !on {
                let first = a.tools.iter().map(|t| t.panel).find(|p| self.visible(*p)).unwrap_or(Panel::Dashboard);
                acts.push(Action::Nav(self.last_in.get(a.title).copied().unwrap_or(first)));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.add_space(20.0);
            if self.search_key(ui, full.width() > 900.0) {
                self.palette = Some((String::new(), 0));
            }
            if let Some(s) = &self.scan
                && let Some(i) = s.vpn.interfaces.first()
            {
                tag(ui, if roomy { &i.name } else { "VPN" }, GREEN).on_hover_text("The VPN is on");
            }
            if let Some(b) = &self.busy {
                ui.add(egui::Spinner::new().size(16.0).color(accent()));
                if roomy {
                    ui.label(RichText::new(format!("{b}…")).size(13.0).color(TEXT2));
                }
            }
        });
    }

    /// How many protections are off.
    fn failing(&self) -> usize {
        self.scan.as_ref().map_or(0, |s| s.security.iter().filter(|c| c.state == gridlock_platform::CheckState::Fail).count())
    }

    fn search_key(&self, ui: &mut Ui, wide: bool) -> bool {
        let w = if wide { 150.0 } else { 38.0 };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 36.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Search tools and settings (Ctrl+K)"));
        let (fill, ink) = if resp.hovered() { (BG4, TEXT) } else { (BG3, TEXT2) };
        ui.painter().rect_filled(rect, CornerRadius::same(18), fill);
        paint_icon(ui, rect.left_center() + egui::vec2(19.0, 0.0), crate::icons::SEARCH, 16.0, ink);
        if wide {
            ui.painter().text(rect.left_center() + egui::vec2(36.0, 0.0), Align2::LEFT_CENTER, "Search", medium(13.5), ink);
            ui.painter().text(rect.right_center() - egui::vec2(14.0, 0.0), Align2::RIGHT_CENTER, "Ctrl K", regular(12.0), TEXT4);
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    /// The open part's tools as the stops of a line: the one you are at is
    /// the big one. They stand over the page's column.
    pub(super) fn line(&self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let area = area_of(self.panel);
        let colour = area_colour(area.colour);
        let tools: Vec<&Tool> = area.tools.iter().filter(|t| self.visible(t.panel)).collect();
        let rect = ui.max_rect();
        let column = page_column(rect);
        let p = ui.painter().clone();
        let names: Vec<_> = tools.iter().map(|t| p.layout_no_wrap(t.title.to_string(), medium(14.0), Color32::PLACEHOLDER)).collect();
        let wide: f32 = names.iter().map(|g| g.size().x).sum();
        let gaps = (tools.len().max(2) - 1) as f32;
        let gap = ((column.width() - wide) / gaps).clamp(14.0, 44.0);
        let y = rect.top() + 18.0;
        let mut x = column.left();
        let mut stops = Vec::new();
        for g in &names {
            stops.push(x + 8.0);
            x += g.size().x + gap;
        }
        if let (Some(a), Some(b)) = (stops.first(), stops.last()) {
            p.hline(*a..=*b, y, Stroke::new(4.0, colour));
        }
        for ((t, g), at) in tools.iter().zip(names).zip(stops) {
            let here = t.panel == self.panel;
            let spot = Rect::from_min_max(egui::pos2(at - 12.0, rect.top() + 4.0), egui::pos2(at + g.size().x + 2.0, rect.bottom() - 6.0));
            let resp = ui.interact(spot, ui.scope_id().with(t.title), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, here, t.title));
            let hot = resp.hovered() || resp.has_focus();
            let c = egui::pos2(at, y);
            let size = ui.ctx().animate_value_with_time(
                resp.id.with("size"),
                if here {
                    9.0
                } else if hot {
                    7.5
                } else {
                    6.0
                },
                0.12,
            );
            p.circle_filled(c, size, colour);
            p.circle_filled(c, size - 3.5, if here { ON_INK } else { BG });
            let ink = if here || hot { TEXT } else { TEXT3 };
            p.galley_with_override_text_color(egui::pos2(at - 8.0, y + 16.0), g, ink);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t.about).clicked() {
                acts.push(Action::Nav(t.panel));
            }
        }
    }

    pub fn banners(&self, ui: &mut Ui) {
        if self.platform.is_simulated() {
            callout(
                ui,
                ORANGE,
                &format!("A try-out: GridLock reads and writes only in {}. Nothing on this PC changes.", self.platform.root().display()),
            );
            ui.add_space(8.0);
        }
        if let Some(Err(e)) = self.scan.as_ref().map(|s| &s.helper)
            && !matches!(self.panel, Panel::Dashboard | Panel::Sysmon | Panel::Theme)
        {
            callout(ui, ORANGE, &format!("Changes that need an administrator are not possible now: {e}"));
            ui.add_space(8.0);
        }
    }
}

/// A part's sign in the top bar: filled with its colour when it is open. True when it was clicked.
fn area_sign(ui: &mut Ui, a: &Area, on: bool, warn: bool) -> bool {
    let colour = area_colour(a.colour);
    let text = ui.painter().layout_no_wrap(a.title.to_string(), semibold(15.0), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(text.size().x + 50.0, 38.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, a.title));
    let p = ui.painter();
    let (fill, ink, sign) = match (on, resp.hovered()) {
        (true, _) => (colour, ON_INK, ON_INK),
        (_, true) => (BG3, TEXT, colour),
        _ => (Color32::TRANSPARENT, TEXT2, colour),
    };
    p.rect_filled(rect, CornerRadius::same(12), fill);
    if resp.has_focus() {
        p.rect_stroke(rect, CornerRadius::same(12), Stroke::new(2.0, TEXT), egui::StrokeKind::Outside);
    }
    paint_icon(ui, rect.left_center() + egui::vec2(21.0, 0.0), a.icon, 17.0, sign);
    p.galley(egui::pos2(rect.left() + 36.0, rect.center().y - text.size().y / 2.0), text, ink);
    if warn {
        p.circle_filled(rect.right_top() + egui::vec2(-7.0, 8.0), 4.0, if on { ON_INK } else { ORANGE });
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Where a page's content stands: in the middle, with room beside it.
pub(super) fn page_column(full: Rect) -> Rect {
    let w = (full.width() - 56.0).clamp(200.0, 1120.0);
    let x = full.left() + ((full.width() - w) / 2.0).max(28.0);
    Rect::from_min_max(egui::pos2(x, full.top()), egui::pos2(x + w, full.bottom()))
}
