//! Title bar, sidebar and banners.
use super::*;

impl GridLockApp {
    /// `.titlebar`: brand over the sidebar column, the page name, the
    /// palette trigger centred, live meters and VPN state on the right.
    pub(super) fn titlebar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let wide = full.width() > 1180.0;
        // Brand (lock mark + name), as wide as the sidebar.
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(14.0);
        icon(ui, crate::icons::LOCK, 16.0, accent());
        ui.label(RichText::new("GridLock").font(semibold(12.0)).color(TEXT));
        let used = ui.cursor().left() - full.left();
        ui.add_space((216.0 - used).max(0.0));
        if wide {
            ui.label(RichText::new(panel_title(self.panel)).font(medium(12.0)).color(TEXT2));
        }
        if self.platform.is_simulated() {
            ui.add_space(8.0);
            tag(ui, "simulation", ORANGE);
        }
        // Search trigger, centred in the window, but never over the crumb.
        let w = (full.width() * 0.4).min(420.0);
        let mut rect = Rect::from_center_size(egui::pos2(full.center().x, full.center().y), egui::vec2(w, 24.0));
        let clear = ui.cursor().left() + 8.0;
        if rect.left() < clear {
            rect = rect.translate(egui::vec2(clear - rect.left(), 0.0));
        }
        let resp = ui.interact(rect, ui.scope_id().with("palette-trigger"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Search panels and tweaks (Ctrl+K)"));
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(R), BG4);
        p.rect_stroke(
            rect,
            CornerRadius::same(R),
            Stroke::new(1.0, if resp.hovered() { BORDER2 } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        let fg = if resp.hovered() { TEXT2 } else { TEXT3 };
        paint_icon(ui, rect.left_center() + egui::vec2(15.0, 0.0), crate::icons::SEARCH, 13.0, fg);
        ui.painter().text(rect.left_center() + egui::vec2(30.0, 0.0), Align2::LEFT_CENTER, "Search panels and tweaks", regular(12.0), fg);
        let mut x = rect.right() - 6.0;
        for k in ["K", "Ctrl"] {
            let g = ui.painter().layout_no_wrap(k.to_string(), mono_medium(10.0), TEXT3);
            let kw = (g.size().x + 8.0).max(18.0);
            let kr = Rect::from_min_size(egui::pos2(x - kw, rect.center().y - 9.0), egui::vec2(kw, 18.0));
            ui.painter().rect_filled(kr, CornerRadius::same(4), BG3);
            ui.painter().rect_stroke(kr, CornerRadius::same(4), Stroke::new(1.0, BORDER2), egui::StrokeKind::Inside);
            ui.painter().hline(kr.x_range().shrink(2.0), kr.bottom() - 1.0, Stroke::new(1.0, BORDER2));
            ui.painter().galley(kr.center() - g.size() / 2.0 - egui::vec2(0.0, 0.5), g, TEXT3);
            x -= kw + 4.0;
        }
        if resp.clicked() {
            self.palette = Some((String::new(), 0));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(12.0);
            let vpn = self.scan.as_ref().map(|s| (&s.vpn.interfaces, &s.vpn.killswitch));
            let (text, col) = match vpn {
                Some((ifs, ks)) if !ifs.is_empty() => (format!("vpn {}{}", ifs[0].name, if ks.is_some() { " · ks" } else { "" }), GREEN),
                Some((_, Some(_))) => ("vpn off · ks armed".to_string(), ORANGE),
                Some(_) => ("vpn off".to_string(), TEXT3),
                None => ("vpn —".to_string(), TEXT3),
            };
            ui.label(RichText::new(text).font(mono(11.0)).color(col));
            ui.add_space(6.0);
            dot(ui, col.gamma_multiply(0.9));
            ui.add_space(12.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, 18.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, BORDER);
            if full.width() > 860.0 {
                ui.add_space(12.0);
                let (u, t) = self.mem;
                let ram = if t > 0 { u as f32 / t as f32 * 100.0 } else { 0.0 };
                let mut job = egui::text::LayoutJob::default();
                let dim = egui::TextFormat::simple(mono(11.0), TEXT3);
                let val = egui::TextFormat::simple(mono_medium(11.0), TEXT2);
                job.append("cpu ", 0.0, dim.clone());
                job.append(&format!("{:.0}%", self.cpu), 0.0, val.clone());
                job.append("   ram ", 0.0, dim);
                job.append(&format!("{ram:.0}%"), 0.0, val);
                ui.label(job);
            }
            if let Some(b) = &self.busy {
                ui.add_space(12.0);
                tag(ui, &format!("{b}…"), accent());
            }
        });
    }

    /// `.sidebar`: group labels (11/500 text4), 28px items with a 16px icon,
    /// the selected one on bg5 with the accent bar at the edge, a mono badge
    /// for failing security checks, version at the foot.
    pub(super) fn sidebar(&self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let full = ui.max_rect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            Frame::new().inner_margin(Margin { left: 8, right: 8, top: 10, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 1.0;
                for (gi, (group, items)) in NAV.iter().enumerate() {
                    let items: Vec<&NavItem> = items.iter().filter(|it| self.visible(it.panel)).collect();
                    if items.is_empty() {
                        continue;
                    }
                    if gi > 0 {
                        ui.add_space(14.0);
                    }
                    let (lr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
                    ui.painter().text(lr.left_center() + egui::vec2(8.0, 0.0), Align2::LEFT_CENTER, *group, medium(11.0), TEXT4);
                    ui.add_space(3.0);
                    for it in items {
                        let selected = self.panel == it.panel;
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, it.title));
                        let hot = resp.hovered();
                        let painter = ui.painter();
                        if selected {
                            painter.rect_filled(rect, CornerRadius::same(R), BG5);
                            painter.rect_filled(
                                Rect::from_min_size(egui::pos2(full.left(), rect.top() + 7.0), egui::vec2(2.0, rect.height() - 14.0)),
                                1.0,
                                accent(),
                            );
                        } else if hot {
                            painter.rect_filled(rect, CornerRadius::same(R), SURFACE2);
                        }
                        let ic = if selected || hot { TEXT2 } else { TEXT3 };
                        paint_icon(ui, rect.left_center() + egui::vec2(8.0, 0.0), panel_icon(it.panel), 16.0, ic);
                        ui.painter().text(
                            rect.left_center() + egui::vec2(25.0, 0.0),
                            Align2::LEFT_CENTER,
                            it.title,
                            regular(13.0),
                            if selected || hot { TEXT } else { TEXT2 },
                        );
                        if it.panel == Panel::Security
                            && let Some(s) = &self.scan
                        {
                            let n = s.security.iter().filter(|c| c.state == gridlock_platform::CheckState::Fail).count();
                            if n > 0 {
                                ui.painter().text(
                                    rect.right_center() - egui::vec2(8.0, 0.0),
                                    Align2::RIGHT_CENTER,
                                    n.to_string(),
                                    mono(11.0),
                                    ORANGE,
                                );
                            }
                        }
                        if resp.has_focus() {
                            ui.painter().rect_stroke(
                                rect.shrink(1.0),
                                CornerRadius::same(R_SM),
                                Stroke::new(2.0, accent()),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if resp.clicked() {
                            acts.push(Action::Nav(it.panel));
                        }
                    }
                }
                // Foot: pinned to the bottom when the list is shorter than the column.
                let left = (full.bottom() - ui.cursor().top() - 34.0).max(14.0);
                ui.add_space(left);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new("GridLock").font(mono(11.0)).color(TEXT4));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).font(mono(11.0)).color(TEXT4));
                    });
                });
            });
        });
    }

    pub fn banners(&self, ui: &mut Ui) {
        if self.platform.is_simulated() {
            callout(
                ui,
                ORANGE,
                &format!(
                    "Simulation: every read and write happens inside {} — nothing on this PC is changed.",
                    self.platform.root().display()
                ),
            );
            ui.add_space(8.0);
        }
        if let Some(Err(e)) = self.scan.as_ref().map(|s| &s.helper)
            && !matches!(self.panel, Panel::Dashboard | Panel::Sysmon | Panel::Theme)
        {
            callout(ui, ORANGE, &format!("Changes that need admin rights are unavailable: {e}"));
            ui.add_space(8.0);
        }
    }
}
