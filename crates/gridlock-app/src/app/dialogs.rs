//! The confirmation and preview dialogs.
use super::*;

impl GridLockApp {
    pub(super) fn dialog_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(d) = &self.dialog else { return };
        let frame = Frame::new()
            .fill(BG3)
            .stroke(Stroke::new(1.0, BORDER2))
            .corner_radius(CornerRadius::same(R_XL))
            .inner_margin(Margin::symmetric(14, 12))
            .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) });
        let resp = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(520.0);
            match d {
                Dialog::Preview { key, name, admin, arg, plan } => {
                    dialog_title(ui, name);
                    self.preview_dialog(ui, key, *admin, arg, plan, acts);
                }
                Dialog::ConfirmRestore { id, name, admin, entries } => Self::restore_dialog(ui, id, name, *admin, entries, acts),
                Dialog::Bundle { id, name, items } => self.bundle_dialog(ui, id, name, items, acts),
                Dialog::ConfirmRestoreAll => Self::restore_all_dialog(ui, acts),
                Dialog::ConfirmAction { id, arg, title, body } => self.action_dialog(ui, id, arg, title, body, acts),
                Dialog::KeepDisplay { device, msg, until } => Self::display_dialog(ui, device, msg, *until, acts),
                Dialog::ConfirmKill { name, pids } => Self::kill_dialog(ui, name, pids, acts),
            }
        });
        if resp.should_close() {
            acts.push(Action::CloseDialog);
        }
    }

    fn preview_dialog(
        &self,
        ui: &mut Ui,
        key: &str,
        admin: bool,
        arg: &Option<String>,
        plan: &Option<Result<Plan, Refusal>>,
        acts: &mut Vec<Action>,
    ) {
        match plan {
            None => {
                ui.label(RichText::new("Reading the current values…").color(TEXT3));
            }
            Some(Err(r)) => {
                callout(ui, ORANGE, &format!("GridLock won't make this change: {r}"));
                ui.add_space(8.0);
                if ghost_button(ui, "Close", true).clicked() {
                    acts.push(Action::CloseDialog);
                }
            }
            Some(Ok(p)) => {
                ui.label(
                    RichText::new(
                        "These values will change. The current ones are saved first; if any write fails, everything is put back.",
                    )
                    .color(TEXT2)
                    .size(12.0),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    egui::Grid::new("plan").num_columns(2).spacing(egui::vec2(16.0, 4.0)).striped(true).show(ui, |ui| {
                        for c in p.pending() {
                            ui.label(RichText::new(c.target.to_string()).monospace().size(11.0).color(TEXT2));
                            ui.label(
                                RichText::new(format!("{} → {}", show(c.from.as_ref()), show(c.to.as_ref())))
                                    .monospace()
                                    .size(11.0)
                                    .color(TEXT),
                            );
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(10.0);
                let reboot = self.lever(key.split('=').next().unwrap_or("")).is_some_and(|l| l.needs_reboot)
                    || self.tweak(key).is_some_and(|t| t.needs_reboot);
                if reboot {
                    ui.label(RichText::new("Takes effect after a restart.").color(ORANGE).size(12.0));
                }
                if admin && !self.platform.is_simulated() {
                    ui.label(RichText::new("Your system will ask for your password (polkit / UAC).").color(TEXT3).size(12.0));
                    ui.add_space(6.0);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ink_button(ui, "Apply", !p.is_noop()).clicked() {
                        acts.push(match arg {
                            Some(a) => Action::ApplyLever(key.split('=').next().unwrap_or("").to_string(), a.clone()),
                            None => Action::Apply(key.to_string()),
                        });
                    }
                    if ghost_button(ui, "Cancel", true).clicked() {
                        acts.push(Action::CloseDialog);
                    }
                });
            }
        }
    }

    fn restore_dialog(ui: &mut Ui, id: &str, name: &str, admin: bool, entries: &[SnapshotEntry], acts: &mut Vec<Action>) {
        dialog_title(ui, &format!("Turn off: {name}"));
        ui.label(RichText::new("These saved values will be written back and read again to confirm:").color(TEXT2).size(12.0));
        ui.add_space(6.0);
        for e in entries {
            ui.label(RichText::new(format!("{}  →  {}", e.target, show(e.original.as_ref()))).monospace().size(11.0).color(TEXT));
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ink_button(ui, "Restore", true).clicked() {
                acts.push(Action::Rollback(id.to_string(), admin));
            }
            if ghost_button(ui, "Cancel", true).clicked() {
                acts.push(Action::CloseDialog);
            }
        });
    }

    fn bundle_dialog(&self, ui: &mut Ui, id: &str, name: &str, items: &Option<Vec<BundleItem>>, acts: &mut Vec<Action>) {
        dialog_title(ui, name);
        match items {
            None => {
                ui.label(RichText::new("Reading the current values…").color(TEXT3));
            }
            Some(items) => {
                ui.label(
                    RichText::new("Each switch is applied on its own: its current values are saved first, and if one fails only that one is undone. Restore them one by one or all at once from Restore Points.")
                        .color(TEXT2)
                        .size(12.0),
                );
                ui.add_space(8.0);
                let mut pending = 0;
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for it in items {
                        let (word, col, lines) = match &it.plan {
                            Ok(p) if p.is_noop() => ("already on", TEXT3, Vec::new()),
                            Ok(p) => {
                                pending += 1;
                                let l: Vec<String> = p
                                    .pending()
                                    .map(|c| format!("{}  {} → {}", c.target, show(c.from.as_ref()), show(c.to.as_ref())))
                                    .collect();
                                ("will change", GREEN, l)
                            }
                            Err(r) => ("skipped", ORANGE, vec![r.to_string()]),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&it.name).color(TEXT));
                            tag(ui, word, col);
                            if it.admin {
                                tag(ui, "needs admin", TEXT3);
                            }
                        });
                        for l in lines {
                            ui.label(RichText::new(l).monospace().size(11.0).color(TEXT2));
                        }
                        ui.add_space(4.0);
                    }
                });
                ui.add_space(10.0);
                if items.iter().any(|i| i.admin && i.plan.as_ref().is_ok_and(|p| !p.is_noop())) && !self.platform.is_simulated() {
                    ui.label(RichText::new("Your system asks for your password once for the admin part.").color(TEXT3).size(12.0));
                    ui.add_space(6.0);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ink_button(ui, "Apply bundle", pending > 0).clicked() {
                        acts.push(Action::ApplyBundle(id.to_string()));
                    }
                    if ghost_button(ui, "Cancel", true).clicked() {
                        acts.push(Action::CloseDialog);
                    }
                });
            }
        }
    }

    fn restore_all_dialog(ui: &mut Ui, acts: &mut Vec<Action>) {
        dialog_title(ui, "Restore everything?");
        ui.label(
            RichText::new("Every value GridLock saved is written back, newest first. Anything that can't be restored stays listed.")
                .color(TEXT2)
                .size(12.0),
        );
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if danger_button(ui, "Restore everything", true).clicked() {
                acts.push(Action::RollbackAll);
            }
            if ghost_button(ui, "Cancel", true).clicked() {
                acts.push(Action::CloseDialog);
            }
        });
    }

    fn action_dialog(&self, ui: &mut Ui, id: &str, arg: &Option<String>, title: &str, body: &str, acts: &mut Vec<Action>) {
        dialog_title(ui, title);
        ui.label(RichText::new(body).color(TEXT2).size(12.0));
        let admin = gridlock_platform::actions::spec(id).is_some_and(|s| s.admin);
        if admin && !self.platform.is_simulated() {
            ui.add_space(6.0);
            ui.label(RichText::new("Your system will ask for your password (polkit / UAC).").color(TEXT3).size(12.0));
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ink_button(ui, "Run", true).clicked() {
                acts.push(Action::RunAction(id.to_string(), arg.clone()));
            }
            if ghost_button(ui, "Cancel", true).clicked() {
                acts.push(Action::CloseDialog);
            }
        });
    }

    fn display_dialog(ui: &mut Ui, device: &str, msg: &str, until: Instant, acts: &mut Vec<Action>) {
        let left = until.saturating_duration_since(Instant::now()).as_secs();
        dialog_title(ui, "Keep these display settings?");
        ui.label(
            RichText::new(format!(
                "{msg}\n\nThey revert automatically in {left} seconds unless you keep them — so a mode your monitor can't show fixes itself."
            ))
            .color(TEXT2)
            .size(12.0),
        );
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ink_button(ui, "Keep", left > 0).clicked() {
                let device = device.to_string();
                acts.push(Action::Job(
                    "keeping display settings".into(),
                    None,
                    Box::new(move |p| gridlock_platform::display::confirm(p, &device)),
                ));
            }
            if ghost_button(ui, "Revert", true).clicked() {
                let device = device.to_string();
                acts.push(Action::Job(
                    "reverting display settings".into(),
                    None,
                    Box::new(move |p| gridlock_platform::display::revert(p, &device)),
                ));
            }
        });
        if left == 0 {
            acts.push(Action::CloseDialog);
            acts.push(Action::Refresh("displays".into()));
        }
    }

    fn kill_dialog(ui: &mut Ui, name: &str, pids: &[u32], acts: &mut Vec<Action>) {
        dialog_title(ui, &format!("End {name}?"));
        ui.label(
            RichText::new(format!(
                "{} process(es). Unsaved work in it is lost. GridLock asks it to close first and only forces it when it doesn't.",
                pids.len()
            ))
            .color(TEXT2)
            .size(12.0),
        );
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if danger_button(ui, "End process", true).clicked() {
                acts.push(Action::Kill(pids.to_vec()));
            }
            if ghost_button(ui, "Cancel", true).clicked() {
                acts.push(Action::CloseDialog);
            }
        });
    }
}

fn dialog_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(semibold(13.0)).color(TEXT));
    ui.add_space(6.0);
    let y = ui.cursor().top();
    let r = ui.max_rect();
    ui.painter().hline(r.left() - 14.0..=r.right() + 14.0, y, Stroke::new(1.0, BORDER));
    ui.add_space(12.0);
}
