//! The Ctrl+K search palette.
use super::*;

impl GridLockApp {
    pub(super) fn palette_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some((query, _)) = &self.palette else { return };
        let mut items = self.palette_items(query);
        let Some((query, sel)) = &mut self.palette else { return };
        let mut chosen: Option<usize> = None;
        let frame = Frame::new().fill(BG3).corner_radius(CornerRadius::same(R_XL)).shadow(egui::Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(140),
        });
        let resp = egui::Modal::new(egui::Id::unique("palette")).frame(frame).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(20, 0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 64.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    icon(ui, crate::icons::SEARCH, 20.0, accent());
                    let te = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text(RichText::new("What do you want to do?").color(TEXT4))
                            .font(medium(18.0))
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
            self.choose(items.swap_remove(i).action, acts);
            self.palette = None;
        } else if resp.should_close() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.palette = None;
        }
    }

    /// Tools and settings with the typed words in them, the ones with the words in their name first.
    fn palette_items(&self, query: &str) -> Vec<Found> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let hit = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w.as_str()))
        };
        let (mut named, mut other) = (Vec::new(), Vec::new());
        let mut add = |found: Found, more: &str| {
            if hit(&found.name) {
                named.push(found);
            } else if hit(&[&found.name, &found.about, more].join(" ")) {
                other.push(found);
            }
        };
        for area in AREAS {
            for t in area.tools.iter().filter(|t| self.visible(t.panel)) {
                let found = Found { name: t.title.into(), about: t.about.into(), area, action: Action::Nav(t.panel) };
                add(found, t.words);
            }
        }
        if let (Some(s), false) = (&self.scan, words.is_empty()) {
            let area = |places: &[(String, String)]| area_of(panel_for(places.first().map_or("", |(p, _)| p)));
            for t in &s.tweaks {
                let about = crate::panels::first_sentence(&t.desc).to_string();
                let found = Found { name: t.name.clone(), about, area: area(&t.places), action: Action::OpenPreview(t.id.clone()) };
                add(found, &t.desc);
            }
            for l in &s.levers {
                let panel = panel_for(l.places.first().map_or("", |(p, _)| p));
                let about = crate::panels::first_sentence(&l.desc).to_string();
                add(Found { name: l.name.clone(), about, area: area(&l.places), action: Action::Nav(panel) }, &l.desc);
            }
        }
        named.append(&mut other);
        named.truncate(9);
        named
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

/// One result of the search.
struct Found {
    name: String,
    about: String,
    area: &'static Area,
    action: Action,
}

fn palette_rows(ui: &mut Ui, items: &[Found], sel: usize, chosen: &mut Option<usize>) {
    Frame::new().inner_margin(Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if items.is_empty() {
            ui.add_space(26.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("Nothing here has that in its name.").size(14.0).color(TEXT3)));
            ui.add_space(26.0);
        }
        for (i, f) in items.iter().enumerate() {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &f.name));
            if i == sel || r.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(R), BG4);
            }
            let colour = area_colour(f.area.colour);
            let sign = Rect::from_center_size(rect.left_center() + egui::vec2(27.0, 0.0), egui::vec2(32.0, 32.0));
            let tool = matches!(f.action, Action::Nav(_));
            ui.painter().rect_filled(sign, CornerRadius::same(9), if tool { colour } else { mix(colour, 0.16, BG3) });
            paint_icon(ui, sign.center(), f.area.icon, 17.0, if tool { ON_INK } else { colour });
            let line = |y: f32, text: &str, font: egui::FontId, ink: Color32| {
                let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, ink);
                job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 76.0);
                let g = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(rect.left() + 56.0, rect.top() + y), g, ink);
            };
            line(7.0, &f.name, medium(14.5), TEXT);
            line(27.0, &f.about, regular(12.5), TEXT3);
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                *chosen = Some(i);
            }
        }
    });
}

fn palette_hints(ui: &mut Ui) {
    Frame::new().inner_margin(Margin::symmetric(20, 11)).show(ui, |ui| {
        ui.label(RichText::new("Arrow keys to choose, Enter to open, Esc to close").size(12.5).color(TEXT3));
    });
}
