//! What the buttons do.
use super::*;

impl GridLockApp {
    pub(super) fn handle(&mut self, ctx: &egui::Context, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Nav(p) => {
                    self.panel = p;
                    self.last_in.insert(area_of(p).title, p);
                    self.palette = None;
                }
                Action::Tab(p, t) => {
                    self.tabs.insert(p, t);
                }
                Action::Draft(k, v) => {
                    self.drafts.insert(k, v);
                }
                Action::CloseDialog => self.dialog = None,
                Action::Query(key) => {
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| {
                            let v = crate::data::query(p, &key);
                            Msg::Data(key, v)
                        });
                    }
                }
                Action::Rescan => self.rescan(ctx),
                Action::SetUpdateAuto(on) => self.set_update_auto(on),
                Action::HideUpdate => self.update_hidden = true,
                Action::RestartApp => self.restart_app(ctx),
                Action::Refresh(key) => {
                    self.data.remove(&key);
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| {
                            let v = crate::data::query(p, &key);
                            Msg::Data(key, v)
                        });
                    }
                }
                Action::OpenPreview(id) => self.open_preview(ctx, id),
                Action::PreviewLever(id, arg) => self.preview_lever(ctx, id, arg),
                Action::OpenRestore(id) => self.open_restore(id),
                Action::AskRollbackAll => self.dialog = Some(Dialog::ConfirmRestoreAll),
                Action::Apply(id) => self.apply_tweak(ctx, id),
                Action::ApplyLever(id, arg) => self.apply_lever(ctx, id, arg),
                Action::Rollback(id, admin) => {
                    self.dialog = None;
                    self.run_job(ctx, "restoring", None, move |p| {
                        if admin {
                            return p.run_admin(Request::RollbackTweak { id }, None);
                        }
                        rollback_msg(engine::rollback_tweak(&id, p.io(), &p.user_store()))
                    });
                }
                Action::RollbackAll => self.rollback_all(ctx),
                Action::AskAction(id, arg) => self.ask_action(id, arg),
                Action::AskActionWith { id, arg, title, body } => {
                    if gridlock_platform::actions::spec(&id).is_some() {
                        self.dialog = Some(Dialog::ConfirmAction { id, arg, title, body });
                    }
                }
                Action::RunAction(id, arg) => {
                    self.dialog = None;
                    let label = gridlock_platform::actions::spec(&id).map(|s| s.label.to_lowercase()).unwrap_or_else(|| id.clone());
                    let key = id.clone();
                    self.run_job(ctx, &label, Some(key), move |p| gridlock_platform::actions::run(p, &id, arg.as_deref(), false));
                }
                Action::Admin(req, stdin) => {
                    let label = req.to_args().join(" ");
                    self.run_job(ctx, &label, None, move |p| p.run_admin(req, stdin.as_deref()));
                }
                Action::Job(label, key, f) => {
                    self.dialog = None;
                    self.run_job(ctx, &label, key, f);
                }
                Action::Load(key, f) => {
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| Msg::Data(key, f(p)));
                    }
                }
                Action::Interceptor(on) => self.set_interceptor(ctx, on),
                Action::OpenBundle(id) => self.open_bundle(ctx, id),
                Action::ApplyBundle(id) => self.apply_bundle(ctx, id),
                Action::AskKill(name, pids) => self.dialog = Some(Dialog::ConfirmKill { name, pids }),
                Action::Kill(pids) => {
                    self.dialog = None;
                    let msg = self.kill(&pids);
                    self.events.push((SystemTime::now(), msg.message.clone(), msg.ok));
                    self.toast = Some((msg.message, msg.ok, Instant::now()));
                    self.refresh_procs();
                }
                Action::SetAccent(c) => self.change_accent(ctx, c),
            }
        }
    }

    fn set_update_auto(&mut self, on: bool) {
        self.update_auto = on;
        if let Err(e) = gridlock_platform::update::set_auto_check(on) {
            self.toast = Some((format!("Couldn't save the setting: {e}"), false, Instant::now()));
        }
    }

    fn restart_app(&mut self, ctx: &egui::Context) {
        // After an update the running file is replaced: start the installed one.
        let exe = if cfg!(windows) { std::env::current_exe().ok() } else { Some(std::path::PathBuf::from("/usr/bin/gridlock")) };
        match exe.map(|e| std::process::Command::new(e).spawn()) {
            Some(Ok(_)) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => self.toast = Some(("Couldn't start GridLock again; start it from the app menu.".into(), false, Instant::now())),
        }
    }

    fn open_preview(&mut self, ctx: &egui::Context, id: String) {
        let Some(tv) = self.tweak(&id).cloned() else { return };
        self.dialog =
            Some(Dialog::Preview { key: id.clone(), name: tv.name, admin: tv.privilege == Privilege::Admin, arg: None, plan: None });
        self.spawn(ctx, move |p| {
            let cat = p.catalog(&p.gpus());
            let plan = match cat.iter().find(|t| t.meta().id == id) {
                Some(t) => t.preview(p.io()),
                None => Err(Refusal::Unknown("this tweak is no longer available".into())),
            };
            Msg::Preview(id, plan)
        });
    }

    fn preview_lever(&mut self, ctx: &egui::Context, id: String, arg: String) {
        let Some(lv) = self.lever(&id).cloned() else { return };
        let key = format!("{id}={arg}");
        self.dialog = Some(Dialog::Preview {
            key: key.clone(),
            name: lv.name,
            admin: lv.privilege == Privilege::Admin,
            arg: Some(arg.clone()),
            plan: None,
        });
        self.spawn(ctx, move |p| {
            let levers = p.levers(&p.gpus());
            let plan = match levers.iter().find(|l| l.meta().id == id) {
                Some(l) => gridlock_core::lever::WithArg { lever: l.as_ref(), arg }.preview(p.io()),
                None => Err(Refusal::Unknown("this setting is no longer available".into())),
            };
            Msg::Preview(key, plan)
        });
    }

    fn open_restore(&mut self, id: String) {
        let (name, admin) = match (self.tweak(&id), self.lever(&id)) {
            (Some(t), _) => (t.name.clone(), t.privilege == Privilege::Admin),
            (None, Some(l)) => (l.name.clone(), l.privilege == Privilege::Admin),
            _ => return,
        };
        let entries = self.entries(admin).into_iter().filter(|e| e.tweak_id == id).collect();
        self.dialog = Some(Dialog::ConfirmRestore { id, name, admin, entries });
    }

    fn apply_tweak(&mut self, ctx: &egui::Context, id: String) {
        self.dialog = None;
        let admin = self.tweak(&id).is_some_and(|t| t.privilege == Privilege::Admin);
        self.run_job(ctx, "applying", None, move |p| {
            if admin {
                return p.run_admin(Request::ApplyTweak { id }, None);
            }
            let cat = p.catalog(&p.gpus());
            let Some(t) = cat.iter().find(|t| t.meta().id == id) else {
                return Response::err("tweak not found");
            };
            match t.apply(p.io(), &p.user_store()) {
                Ok(r) if r.already_applied => Response::ok("Already on — nothing changed", Value::Null),
                Ok(r) => Response::ok(format!("Applied: {} change(s), verified", r.changed), Value::Null),
                Err(e) => Response::err(e.to_string()),
            }
        });
    }

    fn apply_lever(&mut self, ctx: &egui::Context, id: String, arg: String) {
        self.dialog = None;
        let admin = self.lever(&id).is_some_and(|l| l.privilege == Privilege::Admin);
        self.run_job(ctx, "applying", None, move |p| {
            if admin {
                return p.run_admin(Request::ApplyLever { id, arg }, None);
            }
            let levers = p.levers(&p.gpus());
            let Some(l) = levers.iter().find(|l| l.meta().id == id) else {
                return Response::err("setting not found");
            };
            match (gridlock_core::lever::WithArg { lever: l.as_ref(), arg }).apply(p.io(), &p.user_store()) {
                Ok(r) if r.already_applied => Response::ok("Already set — nothing changed", Value::Null),
                Ok(r) => Response::ok(format!("Applied: {} change(s), verified", r.changed), Value::Null),
                Err(e) => Response::err(e.to_string()),
            }
        });
    }

    fn rollback_all(&mut self, ctx: &egui::Context) {
        self.dialog = None;
        let has_admin = !self.entries(true).is_empty();
        self.run_job(ctx, "restoring everything", None, move |p| {
            let user = rollback_msg(engine::rollback_all(p.io(), &p.user_store()));
            if !has_admin {
                return user;
            }
            let admin = p.run_admin(Request::RollbackAll, None);
            Response { ok: user.ok && admin.ok, message: format!("{} / {}", admin.message, user.message), detail: Value::Null }
        });
    }

    fn ask_action(&mut self, id: String, arg: Option<String>) {
        let Some(s) = gridlock_platform::actions::spec(&id) else { return };
        let what = arg
            .as_deref()
            .map(|a| {
                gridlock_platform::actions::CURATED_ARGS
                    .iter()
                    .find(|(i, v, _)| *i == id && *v == a)
                    .map(|t| t.2.to_string())
                    .unwrap_or_else(|| a.to_string())
            })
            .map(|w| format!(": {w}"))
            .unwrap_or_default();
        self.dialog = Some(Dialog::ConfirmAction { id: id.clone(), arg, title: format!("{}{what}", s.label), body: s.desc.to_string() });
    }

    fn set_interceptor(&mut self, ctx: &egui::Context, on: bool) {
        let p = self.platform.clone();
        let label = if on { "arming the interceptor" } else { "disarming the interceptor" };
        self.run_job(ctx, label, None, move |_| {
            if on { gridlock_platform::scan::interceptor::start(p) } else { gridlock_platform::scan::interceptor::stop() }
        });
    }

    fn open_bundle(&mut self, ctx: &egui::Context, id: String) {
        let Some(b) = self.platform.bundles().iter().find(|b| b.id == id).copied() else { return };
        self.dialog = Some(Dialog::Bundle { id: id.clone(), name: b.name.into(), items: None });
        self.spawn(ctx, move |p| {
            let cat = p.catalog(&p.gpus());
            let items = p
                .bundle_ids(&b)
                .iter()
                .filter_map(|tid| cat.iter().find(|t| &t.meta().id == tid))
                .map(|t| BundleItem { name: t.meta().name.clone(), admin: t.meta().privilege == Privilege::Admin, plan: t.preview(p.io()) })
                .collect();
            Msg::BundlePreview(id, items)
        });
    }

    fn apply_bundle(&mut self, ctx: &egui::Context, id: String) {
        let admin_pending = match &self.dialog {
            Some(Dialog::Bundle { items: Some(items), .. }) => items.iter().any(|i| i.admin && i.plan.as_ref().is_ok_and(|p| !p.is_noop())),
            _ => true,
        };
        self.dialog = None;
        let Some(b) = self.platform.bundles().iter().find(|b| b.id == id).copied() else { return };
        self.run_job(ctx, "applying bundle", None, move |p| {
            // Per-user part in-process, then one helper run (one
            // consent prompt) for every admin tweak in the bundle.
            let mut report = gridlock_platform::apply_bundle(p, &b, Privilege::User, &p.user_store());
            if !admin_pending {
                return report.into_response();
            }
            let admin = p.run_admin(Request::ApplyBundle { id: b.id.to_string() }, None);
            match serde_json::from_value::<gridlock_platform::BundleReport>(admin.detail.get("bundle").cloned().unwrap_or_default()) {
                Ok(v) => {
                    report.merge(v);
                    report.into_response()
                }
                // No report: the helper refused or wasn't authorised.
                Err(_) => {
                    Response { ok: false, message: format!("{} — admin part: {}", report.summary(), admin.message), detail: Value::Null }
                }
            }
        });
    }

    fn change_accent(&mut self, ctx: &egui::Context, c: Option<Color32>) {
        set_accent(c);
        apply_visuals(ctx);
        if let Err(e) = save_accent(c) {
            self.toast = Some((format!("The colour is changed, but couldn't be saved: {e}"), false, Instant::now()));
        }
    }

    fn kill(&mut self, pids: &[u32]) -> Response {
        let Some(sys) = &mut self.sys else { return Response::err("process list unavailable") };
        let me = std::process::id();
        let (mut ok, mut failed) = (0, 0);
        for &pid in pids {
            let Some(p) = sys.process(sysinfo::Pid::from_u32(pid)) else { continue };
            let name = p.name().to_string_lossy().to_ascii_lowercase();
            if pid == me || crate::panels::overview::unkillable(&name) {
                failed += 1;
                continue;
            }
            let done = p.kill_with(sysinfo::Signal::Term).unwrap_or(false) || p.kill();
            if done { ok += 1 } else { failed += 1 }
        }
        if failed == 0 {
            Response::ok(format!("Ended {ok} process(es)"), Value::Null)
        } else {
            Response::err(format!("Ended {ok}, couldn't end {failed} (protected, another user's, or already gone)"))
        }
    }
}

pub fn rollback_msg(r: Result<gridlock_core::tweak::RollbackReport, gridlock_core::TweakError>) -> Response {
    match r {
        Ok(rep) if rep.failed.is_empty() => Response::ok(format!("Restored {} value(s)", rep.restored), Value::Null),
        Ok(rep) => Response::err(format!("Restored {}, failed: {}", rep.restored, rep.failed.join("; "))),
        Err(e) => Response::err(e.to_string()),
    }
}
