//! Optimization: Switches, Undo, Registry, Network &
//! Latency, Game boost, Apps.

use super::*;
use crate::app::{Action, GridLockApp, Panel};
use gridlock_core::protocol::{Request, Response};
use gridlock_core::snapshot::SnapshotEntry;
use gridlock_core::target::show;

const TIERS: &[(&str, &str)] = &[
    ("desktop", "How the desktop looks and behaves. Your own account's settings, nothing system-wide."),
    (
        "speed",
        "Waits and extra work Windows adds to everyday clicks. Make Windows snappy turns on the recommended ones; each can be switched off again.",
    ),
    ("safe", "Nothing here can break anything."),
    ("advanced", "Changes how the system behaves in ways most people want."),
    ("caution", "Each of these gives something up. Read the description first."),
];

/// The tabs that hold something on this system (a switch, a lever or a
/// one-off action), so a page never opens on an empty tier. All of them when
/// none does, so the empty state still shows.
fn with_content(app: &GridLockApp, panel: &str, items: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    let has = |group: &str| {
        !tweaks_at(app, panel, group).is_empty()
            || !levers_at(app, panel, group).is_empty()
            || gridlock_platform::actions::for_this_os().any(|a| a.panel == panel && a.group == group)
    };
    let v: Vec<_> = items.iter().copied().filter(|(id, _)| has(id)).collect();
    if v.is_empty() { items.to_vec() } else { v }
}

// Switches
pub fn tweaks(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "Switches", "Each switch shows exactly what it will change first. Off puts back the value GridLock saved.");
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    anti_cheat_note(
        ui,
        if cfg!(windows) {
            "Nothing here touches Secure Boot, TPM, memory integrity or system drivers — these are ordinary Windows settings that Easy Anti-Cheat, BattlEye, Vanguard and Ricochet are fine with."
        } else {
            "Nothing here loads kernel modules, touches Secure Boot or changes game files — only ordinary kernel and power settings."
        },
    );
    #[cfg(windows)]
    restore_point_card(app, ui, acts);
    let items = with_content(
        app,
        "tweaks",
        &[("safe", "Safe"), ("advanced", "Advanced"), ("caution", "Caution"), ("desktop", "Desktop"), ("apps", "App installer")],
    );
    let items = &items[..];
    let t = tabs(ui, app, Panel::Tweaks, items, acts);
    if let Some((_, note)) = TIERS.iter().find(|(id, _)| *id == t) {
        let label = items.iter().find(|(id, _)| *id == t).map_or("", |(_, l)| *l);
        tier_section(app, ui, label, tab_icon(t).unwrap_or(crate::icons::SLIDERS_HORIZONTAL), note, "tweaks", t, acts);
        action_section(app, ui, "One-off actions", "tweaks", t, acts);
    } else {
        section_icon(
            ui,
            Some(crate::icons::DOWNLOAD),
            "App installer",
            |_| {},
            |ui| {
                card_sub(
                    ui,
                    if cfg!(windows) {
                        "Installs a hand-picked app through winget by its exact package id. The full catalog is in Apps, Install."
                    } else {
                        "Installs a hand-picked app from Flathub for your account only (no admin needed). The full catalog is in Apps, Install."
                    },
                );
                action_rows(app, ui, "tweaks", "apps", acts);
            },
        );
    }
}

/// The "Safe with anti-cheat." notice above the switches.
fn anti_cheat_note(ui: &mut Ui, text: &str) {
    callout_glyph(ui, crate::icons::SHIELD_CHECK, GREEN, "Safe with anti-cheat.", text);
    ui.add_space(10.0);
}

/// The "Create a System Restore point first" card: Windows' own
/// snapshot on top of GridLock's per-setting undo.
#[cfg(windows)]
fn restore_point_card(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    const ID: &str = "win.act.restore-point";
    let busy = app.busy.is_some();
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    let desc = app.data.get(&format!("result:{ID}")).map(|r| s(&r["message"])).filter(|m| !m.is_empty()).unwrap_or_else(|| {
        "A Windows snapshot you can roll back to with System Restore if anything goes wrong, on top of GridLock's own per-setting undo. Needs administrator rights; Windows allows one new point per 24 hours.".into()
    });
    card(ui, |ui| {
        row_icon(ui, crate::icons::HISTORY, TEXT3, "Create a System Restore point first", &desc, |ui| {
            if button(ui, Btn::Ghost, Some(crate::icons::HISTORY), "Create restore point", !busy && helper_ok).clicked() {
                acts.push(Action::RunAction(ID.into(), None));
            }
        });
    });
    ui.add_space(10.0);
}

// Undo
pub fn restore(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let total = app.scan.as_ref().map_or(0, |s| s.admin_entries.as_ref().map_or(0, Vec::len) + s.user_entries.as_ref().map_or(0, Vec::len));
    let busy = app.busy.is_some();
    let mut ask_all = false;
    let mut refresh = false;
    page_header_actions(ui, "Undo", "Every value GridLock changed, as it was before. Restore one change or everything.", |ui| {
        ask_all = danger_button(ui, "Restore everything", app.scan.is_some() && total > 0 && !busy).clicked();
        refresh = button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Refresh", app.scan.is_some() && !busy).clicked();
    });
    if refresh {
        acts.push(Action::Rescan);
    }
    app.banners(ui);
    let Some(s) = &app.scan else {
        loading(ui, "Reading the stores");
        return;
    };
    if let Some(w) = app.want("watchdog", acts).cloned()
        && let Some(p) = w.get("pending").filter(|p| !p.is_null())
    {
        section(
            ui,
            "Waiting for a reboot to confirm",
            |ui| {
                tag(ui, "watchdog armed", accent());
            },
            |ui| {
                let svc = w["service"].as_bool().unwrap_or(false);
                row(
                    ui,
                    &s_(&p["label"]),
                    &format!(
                        "{} change(s) take effect at the next restart. {}",
                        list(&p["undo"]).len(),
                        if svc {
                            format!(
                                "If Windows fails to reach the desktop {} times in a row, the boot watchdog puts the old values back by itself.",
                                p["threshold"].as_u64().unwrap_or(3)
                            )
                        } else {
                            "The boot watchdog service isn't installed, so undo it here if the restart misbehaves.".into()
                        }
                    ),
                    |ui| {
                        if ghost_button(ui, "Keep the change", !busy && s.helper.is_ok())
                            .on_hover_text("Stop watching; Restore can still undo it")
                            .clicked()
                        {
                            acts.push(Action::Admin(Request::WatchdogDisarm, None));
                        }
                    },
                );
            },
        );
        ui.add_space(10.0);
    }
    let admin = s.admin_entries.clone();
    let user = s.user_entries.clone();
    section(
        ui,
        "Saved restore points",
        |ui| {
            meta(ui, &total.to_string());
        },
        |ui| {
            for (label, res, is_admin) in [("System (admin)", &admin, true), ("This user", &user, false)] {
                match res {
                    Err(e) => row(ui, label, &format!("store unreadable: {e}"), |ui| {
                        tag(ui, "error", RED);
                    }),
                    Ok(v) if v.is_empty() => row(ui, label, "nothing saved", |_| {}),
                    Ok(v) => {
                        let mut ids: Vec<&str> = v.iter().map(|e| e.tweak_id.as_str()).collect();
                        ids.dedup();
                        for id in ids {
                            let group: Vec<&SnapshotEntry> = v.iter().filter(|e| e.tweak_id == id).collect();
                            let desc = group
                                .iter()
                                .map(|e| format!("{} was {}", e.target, show(e.original.as_ref())))
                                .collect::<Vec<_>>()
                                .join("\n");
                            let reboot = app.tweak(id).is_some_and(|t| t.needs_reboot) || app.lever(id).is_some_and(|l| l.needs_reboot);
                            let title = format!("{} · {}", group[0].label, fmt_time(group[0].captured_at));
                            row(ui, &title, &desc, |ui| {
                                let ok = !busy && (!is_admin || s.helper.is_ok());
                                if ghost_button(ui, "Restore", ok).clicked() {
                                    acts.push(Action::Rollback(id.to_string(), is_admin));
                                }
                                if reboot {
                                    tag(ui, "restart", ORANGE).on_hover_text("A restart is needed to fully revert this");
                                }
                                tag(ui, label, TEXT3);
                            });
                        }
                    }
                }
            }
        },
    );
    if ask_all {
        acts.push(Action::AskRollbackAll);
    }
    ui.add_space(10.0);
    action_section(app, ui, if cfg!(windows) { "Windows System Restore" } else { "System snapshots" }, "restore", "system", acts);
    #[cfg(target_os = "linux")]
    {
        section(
            ui,
            "System snapshots",
            |_| {},
            |ui| {
                row(
                    ui,
                    "Whole-system snapshots",
                    "GridLock's restore points cover only what GridLock changed. For whole-system rollback use Timeshift or Snapper (btrfs), which your distribution can install.",
                    |_| {},
                );
            },
        );
    }
}

fn s_(v: &Value) -> String {
    s(v)
}

// Registry
pub fn registry(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        crate::app::REGISTRY_TITLE,
        if cfg!(windows) {
            "Curated registry values, each with its exact key shown before it is written. Free-form editing is deliberately not offered."
        } else {
            "Curated kernel settings (sysctl), each with its exact key shown before it is written. Runtime only: a reboot resets them."
        },
    );
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    let items = with_content(app, "registry", &[("speed", "Speed"), ("safe", "Safe"), ("advanced", "Advanced"), ("caution", "Caution")]);
    let items = &items[..];
    let t = tabs(ui, app, Panel::Registry, items, acts);
    if t == "speed" {
        snappy_card(app, ui, acts);
    }
    let note = TIERS.iter().find(|(id, _)| *id == t).map_or("", |(_, n)| *n);
    let label = items.iter().find(|(id, _)| *id == t).map_or("", |(_, l)| *l);
    tier_section(app, ui, label, tab_icon(t).unwrap_or(crate::icons::FILE_CODE_2), note, "registry", t, acts);
}

/// The one-click bundle above the Speed switches (Windows only: the bundle
/// does not exist elsewhere).
fn snappy_card(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let Some(b) = app.platform.bundles().iter().find(|b| b.name == "Make Windows snappy").copied() else { return };
    let ids = app.platform.bundle_ids(&b);
    let held: Vec<String> = ids.iter().filter(|id| app.tweak(id).is_some_and(|t| t.has_snapshot)).cloned().collect();
    let on = ids.iter().filter(|id| app.tweak(id).is_some_and(|t| matches!(t.detection, gridlock_core::tweak::Detection::Applied))).count();
    card(ui, |ui| {
        row_icon(ui, crate::icons::ZAP, accent(), &format!("{} · {on}/{} on", b.name, ids.len()), b.description, |ui| {
            if button(ui, Btn::Primary, Some(crate::icons::ZAP), b.name, app.busy.is_none()).clicked() {
                acts.push(Action::OpenBundle(b.id.to_string()));
            }
            revert_bundle_button(app, ui, acts, Some(b), &held, "Put these settings back exactly as they were");
        });
    });
    ui.add_space(10.0);
}

// Connection

pub fn latency(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    crate::panels::latency::show(app, ui, acts);
}

// Game boost

fn revert_bundle_button(
    app: &GridLockApp,
    ui: &mut Ui,
    acts: &mut Vec<Action>,
    bundle: Option<gridlock_platform::Bundle>,
    held: &[String],
    hint: &str,
) {
    let busy = app.busy.is_some();
    let ready = app.scan.is_some();
    if button(ui, Btn::Ghost, Some(crate::icons::ROTATE_CCW), "Revert all", ready && !busy && !held.is_empty())
        .on_hover_text(hint)
        .clicked()
        && let Some(b) = bundle
    {
        let id = b.id.to_string();
        let admin_held = held.iter().any(|h| app.tweak(h).is_some_and(|t| t.privilege == gridlock_core::tweak::Privilege::Admin));
        acts.push(Action::Job(
            "reverting".into(),
            None,
            Box::new(move |p| {
                let user = gridlock_platform::rollback_bundle(p, &id, &p.user_store());
                if !admin_held {
                    return user;
                }
                let admin = p.run_admin(Request::RollbackBundle { id }, None);
                Response { ok: user.ok && admin.ok, message: format!("{} / {}", admin.message, user.message), detail: Value::Null }
            }),
        ));
    }
}

const FPS_SECTIONS: &[(&str, &str)] = &[
    ("pipeline", "Game recording and fullscreen"),
    ("scheduler", "Processor and network priority"),
    ("input", "Input and visuals"),
    ("gaming", "Game compatibility"),
    ("power", "Power plan"),
];

pub fn fps(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let bundle = app.platform.bundles().iter().find(|b| b.name == "Boost everything").copied();
    let ids: Vec<String> = bundle.map(|b| app.platform.bundle_ids(&b)).unwrap_or_default();
    let held: Vec<String> = ids.iter().filter(|id| app.tweak(id).is_some_and(|t| t.has_snapshot)).cloned().collect();
    let on = ids.iter().filter(|id| app.tweak(id).is_some_and(|t| matches!(t.detection, gridlock_core::tweak::Detection::Applied))).count();
    let ready = app.scan.is_some();
    page_header_actions(
        ui,
        "Game boost",
        "Every switch says what tests actually show for it. Boost everything turns on only the ones with evidence; each is reversible on its own.",
        |ui| {
            if let Some(b) = bundle
                && button(ui, Btn::Primary, Some(crate::icons::ZAP), "Boost everything", ready && !busy).clicked()
            {
                acts.push(Action::OpenBundle(b.id.to_string()));
            }
            revert_bundle_button(app, ui, acts, bundle, &held, "Put every setting on this page back exactly as it was");
        },
    );
    app.banners(ui);
    let Some(scan) = &app.scan else {
        loading(ui, "Reading the system");
        return;
    };
    anti_cheat_note(
        ui,
        if cfg!(windows) {
            "Ordinary Windows and graphics-driver settings only — nothing touches Secure Boot, TPM, memory integrity or system drivers. Settings that change how a game itself behaves (like Fullscreen Optimizations) say so."
        } else {
            "Ordinary kernel and power settings only — nothing loads kernel modules, touches Secure Boot or changes game files."
        },
    );
    let x3d = gridlock_platform::winpower::x3d_kind(&scan.cpu_name);
    if x3d == gridlock_platform::winpower::X3dKind::DualCcd {
        callout(
            ui,
            ORANGE,
            "Dual-CCD X3D processor: Game Mode, core parking and the Balanced plan are what keep games on the V-Cache cores, so Boost everything leaves them alone.",
        );
        ui.add_space(8.0);
    }
    callout_lead(
        ui,
        if on == ids.len() && on > 0 { GREEN } else { accent() },
        &format!("Boost everything · {on}/{} on.", ids.len()),
        bundle.map(|b| b.description).unwrap_or("Turns on every switch on this page."),
    );
    ui.add_space(10.0);
    // Rows with evidence, by group; then the ones no test backs; then what
    // GridLock leaves out on purpose.
    let proven = |t: &&crate::app::TweakView| gridlock_platform::evidence::in_bundle(&t.id);
    for (g, title) in FPS_SECTIONS {
        let rows: Vec<_> = tweaks_at(app, "fps", g).into_iter().filter(proven).collect();
        let levers = levers_at(app, "fps", g);
        let n = rows.len() + levers.len();
        if n == 0 {
            continue;
        }
        section(
            ui,
            title,
            |ui| meta(ui, &format!("{n} setting{}", if n == 1 { "" } else { "s" })),
            |ui| {
                for t in &rows {
                    tweak_row_ev(app, ui, t, acts, true);
                }
                for l in &levers {
                    lever_row(app, ui, l, acts);
                }
            },
        );
        ui.add_space(10.0);
    }
    let unproven: Vec<_> = FPS_SECTIONS.iter().flat_map(|(g, _)| tweaks_at(app, "fps", g)).filter(|t| !proven(t)).collect();
    if !unproven.is_empty() {
        section_count(
            ui,
            Some(crate::icons::INFO),
            "No measured FPS gain",
            &format!("{} setting{}", unproven.len(), if unproven.len() == 1 { "" } else { "s" }),
            |_| {},
            |ui| {
                card_sub(
                    ui,
                    "Often recommended. Checked against vendor documentation and published tests, none of them shows more FPS. They are harmless and stay available as switches, but Boost everything leaves them alone.",
                );
                for t in &unproven {
                    tweak_row_ev(app, ui, t, acts, true);
                }
            },
        );
        ui.add_space(10.0);
    }
    section_full_icon(ui, crate::icons::INFO, "Not offered on purpose", "", |ui| {
        card_sub(ui, "Common advice that GridLock leaves out, with the reason.");
        let win = cfg!(windows);
        for n in gridlock_platform::evidence::NOT_SHIPPED.iter().filter(|n| n.windows.is_none_or(|w| w == win)) {
            row(ui, n.name, n.why, |_| {});
        }
    });
    ui.add_space(10.0);
    crate::panels::proofrun::section(app, ui, "fps-boost", "FPS Boost", acts);
}

// Apps
/// `512 MB` / `1.2 GB` from Settings' size estimate in KB.
#[cfg(windows)]
fn size_kb(kb: u64) -> String {
    let mb = kb as f64 / 1024.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{kb} KB")
    }
}

/// Windows: every program in Settings > Apps, each with Remove (the
/// program's own uninstaller, as Settings starts it).
#[cfg(windows)]
fn installed_programs(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    ui.add_space(10.0);
    let busy = app.busy.is_some();
    let data = app.want("debloat.programs", acts).cloned();
    let rows = data.as_ref().map(|v| list(&v["programs"])).unwrap_or_default();
    let filter = app.draft("debloat.programs.filter").unwrap_or("").to_string();
    let needle = filter.to_lowercase();
    let mut f = filter.clone();
    let mut refresh = false;
    section_count(
        ui,
        Some(crate::icons::PACKAGE_MINUS),
        "Installed programs",
        &if data.is_some() { format!("{} programs", rows.len()) } else { String::new() },
        |ui| {
            if button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Refresh", !busy && data.is_some()).clicked() {
                refresh = true;
            }
        },
        |ui| {
            card_sub(
                ui,
                "Every program in Settings > Apps. Remove starts the program's own uninstaller, the one Settings starts; programs installed for the whole PC ask for admin rights first. Runtimes that games need (Visual C++, .NET, DirectX), Edge and WebView2, WSL, WireGuard, the graphics driver and GridLock itself are not listed.",
            );
            let Some(v) = &data else {
                pad(ui, |ui| loading(ui, "Reading Settings > Apps"));
                return;
            };
            if v["ok"] == Value::Bool(false) {
                pad(ui, |ui| note(ui, &s(&v["error"])));
                return;
            }
            pad(ui, |ui| {
                input(ui, &mut f, "Search programs", 260.0);
            });
            let shown: Vec<&Value> = rows
                .iter()
                .filter(|r| {
                    needle.is_empty()
                        || s(&r["name"]).to_lowercase().contains(&needle)
                        || s(&r["publisher"]).to_lowercase().contains(&needle)
                })
                .collect();
            if shown.is_empty() {
                empty(ui, if rows.is_empty() { "No programs GridLock can remove were found." } else { "No program matches the search." });
            }
            for r in shown {
                let name = s(&r["name"]);
                let machine = r["machine"].as_bool().unwrap_or(true);
                let mut desc: Vec<String> = [s(&r["version"]), s(&r["publisher"])].into_iter().filter(|x| !x.is_empty()).collect();
                if let Some(kb) = r["size_kb"].as_u64().filter(|k| *k > 0) {
                    desc.push(size_kb(kb));
                }
                desc.push(if machine { "whole PC".into() } else { "this user".into() });
                row(ui, &name, &desc.join(" · "), |ui| {
                    if button(ui, Btn::Quiet, Some(crate::icons::TRASH_2), "Remove", !busy).clicked() {
                        acts.push(Action::AskActionWith {
                            id: "win.debloat.uninstall".into(),
                            arg: Some(s(&r["id"])),
                            title: format!("Remove {name}?"),
                            body: format!(
                                "GridLock starts {name}'s own uninstaller{} and waits until it is done. Answer its questions in its window. Its settings and saved files may stay on the PC.",
                                if machine { ". Windows asks for admin rights first" } else { "" }
                            ),
                        });
                    }
                });
            }
        },
    );
    if f != filter {
        acts.push(set_draft("debloat.programs.filter", f));
    }
    if refresh {
        acts.push(Action::Refresh("debloat.programs".into()));
    }
}

pub fn debloat(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "Apps",
        if cfg!(windows) {
            "Remove preinstalled Store apps you don't use, uninstall any program from Settings > Apps, or install trusted ones."
        } else {
            "Remove optional preinstalled apps, or install trusted ones from Flathub. Core packages are never touched; an apt removal that would take anything else with it is refused."
        },
    );
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    let items: &[(&'static str, &str)] = &[("manage", "App manager"), ("install", "App installer")];
    if tabs(ui, app, Panel::Debloat, items, acts) == "manage" {
        removable_apps(app, ui, acts);
    } else {
        app_installer(app, ui, acts);
    }
}

fn removable_apps(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    let Some(v) = app.want("debloat.removable", acts).cloned() else {
        loading(ui, "Reading installed apps");
        return;
    };
    if failed(ui, &v) {
        return;
    }
    let rows = list(&v);
    let auto: Vec<&Value> =
        rows.iter().filter(|r| r["auto"].as_bool().unwrap_or(false) && r["installed"].as_bool().unwrap_or(false)).collect();
    let auto_id = if cfg!(windows) { "win.debloat.auto" } else { "linux.debloat.auto" };
    let mut hdr: Vec<Action> = Vec::new();
    let installed_n = rows.iter().filter(|r| r["installed"].as_bool().unwrap_or(false)).count();
    section_count(
        ui,
        Some(crate::icons::PACKAGE_MINUS),
        "Removable apps",
        &if rows.is_empty() { String::new() } else { format!("{installed_n} of {} installed", rows.len()) },
        |ui| {
            if button(
                ui,
                Btn::Danger,
                Some(crate::icons::TRASH_2),
                &format!("Auto-delete bloatware ({})", auto.len()),
                !busy && !auto.is_empty(),
            )
            .clicked()
            {
                hdr.push(Action::AskAction(auto_id.into(), None));
            }
            if button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Refresh", !busy).clicked() {
                hdr.push(Action::Refresh("debloat.removable".into()));
            }
        },
        |ui| {
            card_sub(
                ui,
                if cfg!(windows) {
                    "Hand-picked, safe-to-remove Store apps. Removal is per-user and reinstallable from the Store; Auto-delete removes only the apps marked auto. Edge, WebView2, OneDrive, the Store, Photos and the Xbox sign-in components that games need are never on this list."
                } else {
                    "Hand-picked, safe-to-remove packages from apt, Snap and Flatpak: crash and usage reporters, bundled games and optional apps. Auto-delete removes only the apps marked auto. The desktop, systemd, apt, snapd, NetworkManager, PipeWire and the login screen are refused whatever a list says."
                },
            );
            for r in &rows {
                let installed = r["installed"].as_bool().unwrap_or(false);
                let kind = s(&r["kind"]);
                let action = match kind.as_str() {
                    "Appx" => "win.debloat.remove",
                    "Flatpak" => "linux.debloat.flatpak-remove",
                    "Snap" => "linux.debloat.snap-remove",
                    _ => "linux.debloat.apt-remove",
                };
                let admin = gridlock_platform::actions::spec(action).is_some_and(|a| a.admin);
                let mut desc = s(&r["desc"]);
                if !cfg!(windows) {
                    desc.push_str(&format!("\n{} · {}", kind.to_lowercase(), s(&r["id"])));
                }
                let auto_tag = r["auto"].as_bool().unwrap_or(false);
                let name = s(&r["name"]);
                let spec = RowSpec {
                    name: &name,
                    desc: &desc,
                    tags: if auto_tag { vec![("auto".into(), TEXT3)] } else { Vec::new() },
                    tip: if auto_tag { "Included in Auto-delete bloatware" } else { "" },
                    more: more_for(action),
                    ..Default::default()
                };
                row_with(ui, spec, |ui| {
                    if installed && button(ui, Btn::Quiet, Some(crate::icons::TRASH_2), "Remove", !busy && (!admin || helper_ok)).clicked()
                    {
                        acts.push(Action::AskAction(action.into(), Some(s(&r["id"]))));
                    }
                    tag(ui, if installed { "installed" } else { "not installed" }, if installed { GREEN } else { TEXT3 });
                });
            }
        },
    );
    acts.extend(hdr);
    #[cfg(windows)]
    installed_programs(app, ui, acts);
}

fn app_installer(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let Some(v) = app.want("debloat.catalog", acts).cloned() else { return };
    let filter = app.draft("debloat.filter").unwrap_or("").to_lowercase();
    let mut f = filter.clone();
    input(ui, &mut f, "Search apps", 260.0);
    if f != filter {
        acts.push(set_draft("debloat.filter", f));
    }
    ui.add_space(8.0);
    let apps = list(&v["apps"]);
    let action = if cfg!(windows) { "win.debloat.install" } else { "linux.app.flatpak-install" };
    for cat in list(&v["categories"]) {
        let cat = s(&cat);
        let in_cat: Vec<&Value> = apps
            .iter()
            .filter(|a| s(&a["category"]) == cat)
            .filter(|a| {
                filter.is_empty() || s(&a["name"]).to_lowercase().contains(&filter) || s(&a["desc"]).to_lowercase().contains(&filter)
            })
            .collect();
        if in_cat.is_empty() {
            continue;
        }
        let n = in_cat.len();
        section(
            ui,
            &cat,
            |ui| meta(ui, &n.to_string()),
            |ui| {
                for a in in_cat {
                    let src = s(&a["source"]);
                    let (name, desc) = (s(&a["name"]), s(&a["desc"]));
                    row_with(ui, RowSpec { name: &name, desc: &desc, more: more_for(action), ..Default::default() }, |ui| {
                        let label = match src.as_str() {
                            "steam" => "Open in Steam",
                            "github" | "web" => "Download page",
                            _ => "Install",
                        };
                        if ghost_button(ui, label, !busy).clicked() {
                            acts.push(Action::AskAction(action.into(), Some(s(&a["id"]))));
                        }
                        tag(ui, &src, TEXT3);
                    });
                }
            },
        );
        ui.add_space(10.0);
    }
}
