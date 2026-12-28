//! The Ctrl+K search palette.
use super::*;

impl GridLockApp {
    pub(super) fn palette_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some((query, _)) = &self.palette else { return };
        let mut items = self.palette_items(query);
        let Some((query, sel)) = &mut self.palette else { return };
        let mut chosen: Option<usize> = None;
        // `.palette`: 620 wide, radius 10, a 46px search line, 36px items with
        // an icon and a meta column, a hint footer.
        let frame = Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER2)).corner_radius(CornerRadius::same(R_XL)).shadow(egui::Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(140),
        });
        let resp = egui::Modal::new(egui::Id::unique("palette")).frame(frame).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(14, 0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 46.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    icon(ui, crate::icons::SEARCH, 16.0, TEXT3);
                    let te = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text(RichText::new("Go to a panel or find a tweak…").color(TEXT4))
                            .font(regular(14.0))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                    te.request_focus();
                });
            });
            hairline(ui);
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                *sel = (*sel + 1).min(items.len().saturating_sub(1));
            }
            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                *sel = sel.saturating_sub(1);
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) && !items.is_empty() {
                chosen = Some((*sel).min(items.len() - 1));
            }
            palette_rows(ui, &items, *sel, &mut chosen);
            hairline(ui);
            palette_hints(ui);
        });
        if let Some(i) = chosen {
            let (_, _, a) = items.swap_remove(i);
            self.choose(a, acts);
            self.palette = None;
        } else if resp.should_close() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.palette = None;
        }
    }

    /// Panels and tweaks whose name or keywords match what was typed.
    fn palette_items(&self, query: &str) -> Vec<(String, String, Action)> {
        let mut items: Vec<(String, String, Action)> = Vec::new();
        for (_, list) in NAV {
            for it in list.iter() {
                let visible = match (it.panel, &self.scan) {
                    (Panel::Nvidia, Some(s)) => s.has_nvidia(),
                    (Panel::Amd, Some(s)) => s.has_amd(),
                    _ => true,
                };
                if visible {
                    items.push((it.title.to_string(), format!("panel {}", it.keywords), Action::Nav(it.panel)));
                }
            }
        }
        if let Some(s) = &self.scan {
            for t in &s.tweaks {
                items.push((t.name.clone(), "tweak".into(), Action::OpenPreview(t.id.clone())));
            }
        }
        let q = query.to_lowercase();
        items.retain(|(n, k, _)| q.is_empty() || n.to_lowercase().contains(&q) || k.contains(&q));
        items.truncate(12);
        items
    }

    /// A tweak result jumps to its panel before opening it.
    fn choose(&self, a: Action, acts: &mut Vec<Action>) {
        let Action::OpenPreview(id) = &a else {
            acts.push(a);
            return;
        };
        if let Some(t) = self.scan.as_ref().and_then(|s| s.tweaks.iter().find(|t| &t.id == id)) {
            let target = t.places.first().map(|(p, _)| p.as_str()).unwrap_or("tweaks");
            acts.push(Action::Nav(panel_for(target)));
            if let Some((p, g)) = t.places.first()
                && let Some(tab) = crate::panels::tab_for(p, g)
            {
                acts.push(Action::Tab(panel_for(p), tab));
            }
            acts.push(if t.has_snapshot { Action::OpenRestore(id.clone()) } else { Action::OpenPreview(id.clone()) });
        }
    }
}

fn palette_rows(ui: &mut Ui, items: &[(String, String, Action)], sel: usize, chosen: &mut Option<usize>) {
    Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if items.is_empty() {
            ui.add_space(22.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Nothing matches.").size(12.0).color(TEXT3)));
            ui.add_space(22.0);
        }
        for (i, (n, kind, a)) in items.iter().enumerate() {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, n));
            if i == sel || r.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(R), BG5);
            }
            let glyph = match a {
                Action::Nav(p) => panel_icon(*p),
                _ => crate::icons::TOGGLE_RIGHT,
            };
            paint_icon(ui, rect.left_center() + egui::vec2(16.0, 0.0), glyph, 16.0, TEXT3);
            ui.painter().text(rect.left_center() + egui::vec2(34.0, 0.0), Align2::LEFT_CENTER, n, regular(13.0), TEXT);
            let meta = if kind.starts_with("panel") { "panel" } else { "tweak" };
            ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), Align2::RIGHT_CENTER, meta, regular(11.0), TEXT3);
            if r.clicked() {
                *chosen = Some(i);
            }
        }
    });
}

fn palette_hints(ui: &mut Ui) {
    Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            use crate::icons::{ARROW_DOWN, ARROW_UP, CORNER_DOWN_LEFT};
            for (keys, what) in [(&[ARROW_UP, ARROW_DOWN][..], "move"), (&[CORNER_DOWN_LEFT][..], "open"), (&[][..], "close")] {
                if keys.is_empty() {
                    ui.label(RichText::new("esc").font(mono(11.0)).color(TEXT3));
                }
                for k in keys {
                    icon(ui, k, 12.0, TEXT3);
                }
                ui.label(RichText::new(what).size(11.0).color(TEXT3));
                ui.add_space(10.0);
            }
        });
    });
}
