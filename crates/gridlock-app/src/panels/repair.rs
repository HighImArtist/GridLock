//! Repair: Troubleshooter and Theme Builder.

use super::*;
use crate::app::{Action, GridLockApp, Panel};

pub fn troubleshoot(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "Troubleshooter",
        if cfg!(windows) {
            "Find out what is wrong, then fix it with Windows' own signed tools (sfc, DISM, CHKDSK, netsh, pnputil)."
        } else {
            "Find out what is wrong (journal, failed services, crashes, disk), then fix it with the system's own tools."
        },
    );
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    let items: &[(&'static str, &str)] = if cfg!(windows) {
        &[
            ("diagnose", "Diagnose"),
            ("repair", "Repair"),
            ("drivers", "Drivers"),
            ("packs", "Windows troubleshooters"),
            ("anticheat", "Anti-cheat"),
        ]
    } else {
        &[("diagnose", "Diagnose"), ("repair", "Repair"), ("drivers", "Drivers & firmware")]
    };
    let busy = app.busy.is_some();
    match tabs(ui, app, Panel::Troubleshoot, items, acts) {
        "diagnose" => {
            let v = app.want("diagnose", acts).cloned();
            let mut hdr: Vec<Action> = Vec::new();
            section(
                ui,
                "Health check",
                |ui| {
                    if ghost_button(ui, "Run again", v.is_some()).clicked() {
                        hdr.push(Action::Refresh("diagnose".into()));
                    }
                },
                |ui| match &v {
                    None => loading(ui, "Reading logs and system state (takes a few seconds)"),
                    Some(v) => {
                        if failed(ui, v) {
                            return;
                        }
                        finding_rows(ui, &list(&v["findings"]), acts, busy);
                    }
                },
            );
            acts.extend(hdr);
            #[cfg(windows)]
            if let Some(v) = &v {
                win_diag_extra(ui, v);
            }
        }
        "repair" => {
            action_section(app, ui, if cfg!(windows) { "System repair" } else { "System" }, "troubleshoot", "repair", acts);
            action_section(app, ui, "Network", "troubleshoot", "network", acts);
            action_section(app, ui, "Apps and services", "troubleshoot", "apps", acts);
            action_section(app, ui, "Memory", "troubleshoot", "diagnose", acts);
        }
        "drivers" => drivers(app, ui, acts),
        "packs" => {
            section(
                ui,
                "Windows troubleshooters",
                |_| {},
                |ui| {
                    row(
                        ui,
                        "Built-in troubleshooters",
                        "Launches Windows' own troubleshooter (or its Settings page on builds that retired msdt).",
                        |_| {},
                    );
                    action_rows(app, ui, "troubleshoot", "packs", acts);
                },
            );
        }
        _ => {
            #[cfg(windows)]
            anticheat(app, ui, acts);
        }
    }
}

#[cfg(windows)]
fn win_diag_extra(ui: &mut Ui, v: &Value) {
    let crashes = list(&v["crashes"]);
    if !crashes.is_empty() {
        ui.add_space(10.0);
        section(
            ui,
            "App crashes (last 30 days)",
            |_| {},
            |ui| {
                for c in crashes {
                    row(ui, &s(&c["app"]), &format!("{} crash(es), {} hang(s), last {}", c["crashes"], c["hangs"], s(&c["last"])), |_| {});
                }
            },
        );
    }
}

#[cfg(windows)]
fn anticheat(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let Some(v) = app.want("anticheat", acts).cloned() else {
        loading(ui, "Checking for anti-cheat");
        return;
    };
    section(
        ui,
        "Anti-cheat compatibility",
        |_| {},
        |ui| {
            let blocked = v["blocked"].as_bool().unwrap_or(true);
            row(
                ui,
                if blocked { "Kernel-risk tweaks are withheld" } else { "No kernel anti-cheat found" },
                "GridLock uses only Microsoft's signed tools and documented interfaces: no kernel driver, no injection, no game memory. Interrupt affinity, core parking and similar switches are blocked while an anti-cheat is installed.",
                |ui| {
                    tag(ui, if blocked { "blocked" } else { "clear" }, if blocked { ORANGE } else { GREEN });
                },
            );
            for a in list(&v["anticheats"]) {
                row(ui, &s(&a["name"]), &s(&a["evidence"]), |ui| {
                    tag(ui, "detected", ORANGE);
                });
            }
            for e in list(&v["probe_errors"]) {
                row(ui, "Probe error", &s(&e), |ui| {
                    tag(ui, "unknown", RED);
                });
            }
        },
    );
}

/// "6 hours ago" for the age of the package lists.
#[cfg(target_os = "linux")]
fn hours_ago(h: u64) -> String {
    match h {
        0 => "less than an hour ago".into(),
        1 => "an hour ago".into(),
        2..=47 => format!("{h} hours ago"),
        _ => format!("{} days ago", h / 24),
    }
}

/// NVIDIA's driver: the version in use, the newest one, and the update.
fn nvidia_driver(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    use gridlock_platform::nvdriver;
    let Some(card) = app.scan.as_ref().and_then(|s| s.gpus.iter().find(|g| g.vendor == gridlock_gpu::Vendor::Nvidia)).cloned() else {
        return;
    };
    let busy = app.busy.is_some();
    let online = app.data.get("nvidia.driver").cloned();
    let asking = app.loading("nvidia.driver");
    #[cfg(target_os = "linux")]
    let local = app.want("nvidia.local", acts).cloned();
    #[cfg(target_os = "linux")]
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    let mut hdr: Vec<Action> = Vec::new();
    section(
        ui,
        "NVIDIA graphics driver",
        |ui| {
            if ghost_button(ui, if online.is_some() { "Check again" } else { "Check NVIDIA" }, !busy && !asking).clicked() {
                hdr.push(Action::Refresh("nvidia.driver".into()));
            }
        },
        |ui| {
            let in_use = card.driver_version.as_deref().map(nvdriver::nvidia_version).filter(|v| !v.is_empty());
            row(
                ui,
                &card.name,
                &match &in_use {
                    Some(v) => format!("Driver {v} is in use."),
                    None => "No NVIDIA driver is in use for this card right now.".into(),
                },
                |_| {},
            );
            #[cfg(target_os = "linux")]
            match &local {
                None => loading(ui, "Reading the installed driver packages"),
                Some(v) => {
                    let l = &v["linux"];
                    if l["managed"].as_bool() == Some(true) {
                        let ups = list(&l["upgrades"]);
                        let (series, version) = (s(&l["series"]), s(&l["version"]));
                        let age = l["lists_age_hours"]
                            .as_u64()
                            .map(|h| format!(" The package lists were refreshed {}.", hours_ago(h)))
                            .unwrap_or_default();
                        let (desc, tags) = if ups.is_empty() {
                            (
                                format!("Version {version} is the newest your distribution offers.{age}"),
                                vec![("Up to date".to_string(), GREEN)],
                            )
                        } else {
                            (
                                format!(
                                    "Version {} is ready. {} would be installed or updated.{age}",
                                    l["candidate"].as_str().unwrap_or("(newer)"),
                                    if ups.len() == 1 { "1 package".to_string() } else { format!("{} packages", ups.len()) }
                                ),
                                vec![("Update available".to_string(), accent())],
                            )
                        };
                        let mut more = more_for("linux.nvidia.driver-update");
                        if !ups.is_empty() {
                            let lines: Vec<String> = ups
                                .iter()
                                .take(40)
                                .map(|u| match s(&u["from"]).as_str() {
                                    "" => format!("{}: new, {}", s(&u["name"]), s(&u["to"])),
                                    from => format!("{}: {from} → {}", s(&u["name"]), s(&u["to"])),
                                })
                                .collect();
                            more.push(("What would change on this PC", lines.join("\n")));
                        }
                        let name = if series.is_empty() {
                            "From your distribution".to_string()
                        } else {
                            format!("From your distribution: {series}")
                        };
                        row_with(ui, RowSpec { name: &name, desc: &desc, tags, more, ..Default::default() }, |ui| {
                            if ghost_button(ui, "Update", !busy && helper_ok).clicked() {
                                acts.push(Action::AskAction("linux.nvidia.driver-update".into(), None));
                            }
                        });
                        let rec = s(&l["recommended"]);
                        if !rec.is_empty() && !series.is_empty() && rec != series {
                            row_icon(
                                ui,
                                crate::icons::INFO,
                                TEXT3,
                                &format!("Ubuntu recommends {rec} for this card"),
                                &format!(
                                    "You use {series}. Changing to another series is done in Ubuntu's \"Additional Drivers\". GridLock only updates the series you have."
                                ),
                                |_| {},
                            );
                        }
                    } else if s(&l["reason"]) == "no-apt" {
                        row(
                            ui,
                            "Updates come from your distribution",
                            "This system does not use apt, so GridLock can't update the driver here. Use your distribution's own updater: it installs the driver together with the kernel parts that fit.",
                            |_| {},
                        );
                    } else {
                        row(
                            ui,
                            "No NVIDIA driver package is installed",
                            "The card runs on the open nouveau driver, or on a driver that was installed by hand. On Ubuntu, NVIDIA's driver is installed with \"Additional Drivers\".",
                            |_| {},
                        );
                    }
                }
            }
            match &online {
                None if asking => loading(ui, "Asking NVIDIA for its newest driver"),
                None => row(
                    ui,
                    "NVIDIA's newest driver: not checked yet",
                    "NVIDIA is asked only when you press Check NVIDIA. GridLock sends the model of your card and which system you run, nothing else.",
                    |_| {},
                ),
                Some(v) => {
                    if failed(ui, v) {
                        return;
                    }
                    if let Some(e) = v["latest_error"].as_str() {
                        row_icon(ui, crate::icons::INFO, TEXT3, "NVIDIA's newest driver could not be read", e, |_| {});
                        return;
                    }
                    let l = &v["latest"];
                    let name = format!("NVIDIA's newest driver: {}", s(&l["version"]));
                    let facts: Vec<String> = [s(&l["name"]), s(&l["date"]), s(&l["size"])].into_iter().filter(|t| !t.is_empty()).collect();
                    #[cfg(windows)]
                    {
                        let update = v["update"].as_bool();
                        let tags = match update {
                            Some(true) => vec![("Update available".to_string(), accent())],
                            Some(false) => vec![("Up to date".to_string(), GREEN)],
                            None => Vec::new(),
                        };
                        row_with(
                            ui,
                            RowSpec {
                                name: &name,
                                desc: &facts.join(" · "),
                                tags,
                                more: more_for("win.nvidia.driver-install"),
                                ..Default::default()
                            },
                            |ui| {
                                if update != Some(false) && ghost_button(ui, "Download and install", !busy).clicked() {
                                    acts.push(Action::AskAction("win.nvidia.driver-install".into(), None));
                                }
                            },
                        );
                    }
                    #[cfg(not(windows))]
                    {
                        let mine = v["linux"]["version"].as_str().map(str::to_string).or(in_use.clone()).unwrap_or_default();
                        let tags = match nvdriver::is_newer(&s(&l["version"]), &mine) {
                            Some(true) => vec![("Not in your distribution yet".to_string(), TEXT2)],
                            Some(false) => vec![("You have it".to_string(), GREEN)],
                            None => Vec::new(),
                        };
                        let desc = format!(
                            "{}. A distribution packages a new driver some days or weeks after NVIDIA publishes it. GridLock installs your distribution's package and not NVIDIA's own installer file: that one does not work with Secure Boot and breaks at the next kernel update.",
                            facts.join(" · ")
                        );
                        row_with(ui, RowSpec { name: &name, desc: &desc, tags, ..Default::default() }, |_| {});
                    }
                }
            }
            if let Some((done, total)) = nvdriver::progress() {
                row(ui, "Downloading from NVIDIA", &format!("{} of {}", nvdriver::human(done), nvdriver::human(total)), |_| {});
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
            }
        },
    );
    acts.extend(hdr);
    ui.add_space(10.0);
}

fn drivers(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    nvidia_driver(app, ui, acts);
    #[cfg(windows)]
    {
        action_section(app, ui, "Device health", "troubleshoot", "drivers", acts);
        if let Some(v) = app.want("drivers", acts).cloned() {
            let mut dm = Vec::new();
            section(
                ui,
                "Installed drivers",
                |ui| {
                    if ghost_button(ui, "Device Manager", true).clicked() {
                        dm.push(Action::RunAction("win.open-page".into(), Some("device_manager".into())));
                    }
                },
                |ui| {
                    if failed(ui, &v) {
                        return;
                    }
                    for d in list(&v["drivers"]).iter().take(60) {
                        row(ui, &s(&d["name"]), &format!("{} · {} · {}", s(&d["class"]), s(&d["provider"]), s(&d["version"])), |ui| {
                            if let Some(p) = d["problem"].as_str() {
                                tag(ui, p, ORANGE);
                            }
                        });
                    }
                },
            );
            acts.extend(dm);
            ui.add_space(10.0);
        }
        let wu = app.data.get("drivers.wu").cloned();
        let mut hdr: Vec<Action> = Vec::new();
        section(
            ui,
            "Driver updates from Windows Update",
            |ui| {
                if ghost_button(ui, "Optional updates in Settings", true).clicked() {
                    hdr.push(Action::RunAction("win.open-page".into(), Some("optional_updates".into())));
                }
                if ghost_button(ui, if wu.is_some() { "Search again" } else { "Search" }, !busy && !app.loading("drivers.wu")).clicked() {
                    hdr.push(Action::Refresh("drivers.wu".into()));
                }
            },
            |ui| match &wu {
                None if app.loading("drivers.wu") => loading(ui, "Asking Windows Update (can take a minute)"),
                None => row(ui, "Not searched yet", "Windows Update is asked only when you press Search.", |_| {}),
                Some(v) => {
                    if failed(ui, v) {
                        return;
                    }
                    let ups = list(&v["updates"]);
                    if ups.is_empty() {
                        row(ui, "No driver updates offered", "", |_| {});
                    }
                    for u in ups {
                        let id = s(&u["id"]);
                        let (title, sub) = (s(&u["title"]), format!("{} · {}", s(&u["size"]), s(&u["date"])));
                        row_with(
                            ui,
                            RowSpec { name: &title, desc: &sub, more: more_for("win.drivers.install"), ..Default::default() },
                            |ui| {
                                if ghost_button(ui, "Install", !busy && app.scan.as_ref().is_some_and(|s| s.helper.is_ok())).clicked() {
                                    acts.push(Action::AskAction("win.drivers.install".into(), Some(id.clone())));
                                }
                            },
                        );
                    }
                }
            },
        );
        acts.extend(hdr);
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(s) = &app.scan {
            section(
                ui,
                "Graphics drivers",
                |_| {},
                |ui| {
                    for g in &s.gpus {
                        row(
                            ui,
                            &g.name,
                            &format!(
                                "{} {}",
                                g.driver.clone().unwrap_or_else(|| "no driver".into()),
                                g.driver_version.clone().unwrap_or_default()
                            ),
                            |ui| {
                                tag(ui, g.vendor.label(), TEXT2);
                            },
                        );
                    }
                    row(
                        ui,
                        "Updating graphics drivers",
                        "AMD and Intel drivers (Mesa) come with your distribution's normal updates: Discover or your software updater. NVIDIA's driver has its own section on this page when the PC has an NVIDIA card.",
                        |_| {},
                    );
                },
            );
            ui.add_space(10.0);
        }
        let v = app.want("firmware", acts).cloned();
        let mut hdr: Vec<Action> = Vec::new();
        section(
            ui,
            "Firmware updates (fwupd / LVFS)",
            |ui| {
                if ghost_button(ui, "Check again", v.is_some()).clicked() {
                    hdr.push(Action::Refresh("firmware".into()));
                }
            },
            |ui| match &v {
                None => loading(ui, "Asking fwupd"),
                Some(v) => {
                    if failed(ui, v) {
                        return;
                    }
                    let ups = list(&v["updates"]);
                    if ups.is_empty() {
                        row(ui, "Everything is up to date", "fwupd offers no firmware update for this PC's devices.", |_| {});
                    }
                    for u in ups {
                        let id = s(&u["device_id"]);
                        row_with(
                            ui,
                            RowSpec {
                                name: &format!("{} {}", s(&u["vendor"]), s(&u["name"])),
                                desc: &format!("{} → {} · {}", s(&u["current"]), s(&u["new"]), s(&u["summary"])),
                                more: more_for("linux.fw.update"),
                                ..Default::default()
                            },
                            |ui| {
                                if ghost_button(ui, "Install", !busy).clicked() {
                                    acts.push(Action::AskAction("linux.fw.update".into(), Some(id.clone())));
                                }
                            },
                        );
                    }
                }
            },
        );
        acts.extend(hdr);
    }
}

// ── Theme Builder ───────────────────────────────────────────

pub fn theme(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "Theme Builder", "Recolour GridLock live. The accent is saved and re-applied on every launch.");
    let cur = accent();
    let mut hdr: Vec<Action> = Vec::new();
    section(
        ui,
        "Accent colour",
        |ui| {
            if button(ui, Btn::Quiet, Some(crate::icons::ROTATE_CCW), "Reset to default", cur != DEFAULT_ACCENT).clicked() {
                hdr.push(Action::SetAccent(DEFAULT_ACCENT));
            }
        },
        |ui| {
            row_icon(
                ui,
                crate::icons::SWATCH_BOOK,
                TEXT3,
                "Presets",
                "Tuned for the graphite surfaces — text in the accent stays readable.",
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (name, hex) in PRESETS.iter().rev() {
                        let Some(c) = parse_hex(hex) else { continue };
                        // `.color-swatch`: 24px, radius 4, border2; the active one
                        // gets a bg3 gap and a text ring, and a check in on-ink.
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, c == cur, format!("{name} accent")));
                        let p = ui.painter();
                        if c == cur {
                            p.rect_filled(rect.expand(4.0), CornerRadius::same(R_SM + 4), TEXT);
                            p.rect_filled(rect.expand(2.0), CornerRadius::same(R_SM + 2), BG3);
                        }
                        p.rect_filled(rect, CornerRadius::same(R_SM), c);
                        p.rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.0, BORDER2), egui::StrokeKind::Inside);
                        if c == cur {
                            paint_icon(ui, rect.center(), crate::icons::CHECK, 14.0, ON_INK);
                        }
                        if resp.on_hover_text(format!("{name} {hex}")).clicked() {
                            acts.push(Action::SetAccent(c));
                        }
                    }
                },
            );
            row_icon(
                ui,
                crate::icons::PIPETTE,
                TEXT3,
                "Custom colour",
                "Any colour. Mid-luminance colours work best on dark surfaces.",
                |ui| {
                    let mut c = app.accent_draft;
                    let r = egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque);
                    ui.label(RichText::new(to_hex(cur)).font(mono(12.0)).color(TEXT2));
                    if c != app.accent_draft {
                        app.accent_draft = c;
                    }
                    if (r.changed() || r.clicked_elsewhere()) && app.accent_draft != cur {
                        acts.push(Action::SetAccent(app.accent_draft));
                    }
                },
            );
            row_icon(ui, crate::icons::EYE, TEXT3, "Preview", "How the accent reads on controls and state.", |ui| {
                ink_button(ui, "Primary", true);
                ghost_button(ui, "Secondary", true);
                switch(ui, true, true, "Preview switch");
                tag(ui, "on", GREEN);
                tag(ui, "selected", accent());
            });
        },
    );
    acts.extend(hdr);
    ui.add_space(10.0);
    let desktop: &[(&str, &str, &str)] = if cfg!(windows) {
        &[
            (
                "Wallpaper Engine",
                "Steam only · paid",
                "Live, animated wallpapers from the Steam Workshop. Set it to pause on battery and when a game is fullscreen so it never costs FPS.",
            ),
            (
                "MyDockFinder",
                "Steam only",
                "A macOS-style Dock and top menu bar. Install from Steam, then right-click the Dock to set size and pinned apps.",
            ),
            (
                "Rainmeter",
                "free · DeBloater",
                "Desktop widgets (clocks, CPU/RAM/GPU meters, music controls). Install from DeBloater → App installer → Customization.",
            ),
            (
                "Windhawk",
                "free · DeBloater",
                "A mod marketplace for Windows itself — old taskbar, Start menu and Explorer tweaks, toggled live. Enable one mod at a time so it is easy to back out.",
            ),
        ]
    } else {
        &[
            (
                "System Settings → Colors & Themes",
                "built in · KDE",
                "Accent colour, global theme, window decorations and icons for the whole Plasma desktop. Plasma can also take the accent from the wallpaper.",
            ),
            (
                "Kvantum",
                "free · distro package",
                "SVG-based Qt widget themes for apps that look out of place; pick a Kvantum theme, then select kvantum as the application style.",
            ),
            (
                "Wallpaper Engine for KDE",
                "free plugin · needs the Steam app",
                "Plays Wallpaper Engine scenes and videos as the Plasma wallpaper. Pause it for fullscreen apps so it never costs FPS.",
            ),
            (
                "Get New… (KDE Store)",
                "built in · KDE",
                "Every theming page in System Settings has a Get New button for community themes, cursors, splash screens and widgets.",
            ),
        ]
    };
    section(
        ui,
        if cfg!(windows) { "Theming the rest of Windows" } else { "Theming the rest of the desktop" },
        |ui| meta(ui, "third-party"),
        |ui| {
            for (name, src, desc) in desktop {
                let glyph = {
                    use crate::icons::*;
                    match *name {
                        n if n.starts_with("Wallpaper Engine") => IMAGE,
                        "MyDockFinder" => PANEL_BOTTOM,
                        "Rainmeter" => LAYOUT_DASHBOARD,
                        "Windhawk" => PUZZLE,
                        "Kvantum" => BRUSH,
                        n if n.starts_with("System Settings") => SETTINGS_2,
                        n if n.starts_with("Get New") => DOWNLOAD,
                        _ => MONITOR,
                    }
                };
                row_icon(ui, glyph, TEXT3, name, desc, |ui| {
                    tag(ui, src, if src.starts_with("free") { GREEN } else { TEXT3 });
                });
            }
        },
    );
}

// ── Updates ─────────────────────────────────────────────────

/// The update action for this system (Linux installs through the helper).
fn update_action() -> &'static str {
    if cfg!(windows) { "win.update.install" } else { "linux.update.install" }
}

/// Above every page but Updates: a new version, or (Linux) one that waits
/// for a restart.
pub fn update_banner(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    if app.panel == Panel::Updates {
        return;
    }
    let busy = app.busy.is_some();
    if let Some(v) = &app.update_restart {
        callout_lead(ui, GREEN, &format!("GridLock {v} is installed."), "Restart GridLock to use it.");
        ui.horizontal(|ui| {
            if button(ui, Btn::Primary, Some(crate::icons::ROTATE_CCW), "Restart GridLock", !busy).clicked() {
                acts.push(Action::RestartApp);
            }
        });
        ui.add_space(12.0);
        return;
    }
    let Some(u) = app.data.get("update") else { return };
    if app.update_hidden || u["available"] != true {
        return;
    }
    let latest = s(&u["latest"]);
    callout_lead(
        ui,
        accent(),
        &format!("GridLock {latest} is available."),
        &format!("You have {}. It is only installed after its signature and checksum check out.", env!("CARGO_PKG_VERSION")),
    );
    ui.horizontal(|ui| {
        if button(ui, Btn::Primary, Some(crate::icons::DOWNLOAD), "Install update", !busy).clicked() {
            acts.push(Action::AskAction(update_action().into(), Some(latest.clone())));
        }
        if button(ui, Btn::Quiet, None, "Later", true).clicked() {
            acts.push(Action::HideUpdate);
        }
    });
    ui.add_space(12.0);
}

pub fn updates(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "Updates",
        "GridLock asks its GitHub releases for a newer version over HTTPS and only installs one that is signed with GridLock's release key.",
    );
    let busy = app.busy.is_some();
    let checking = app.loading("update");
    let data = app.data.get("update").cloned();
    let mut check = false;
    section(
        ui,
        "GridLock",
        |ui| {
            if button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Check now", !busy && !checking && !app.platform.is_simulated())
                .clicked()
            {
                check = true;
            }
        },
        |ui| {
            row(ui, "This version", &format!("GridLock {}", env!("CARGO_PKG_VERSION")), |_| {});
            if let Some(done) = &app.update_restart {
                row(ui, "Installed", &format!("GridLock {done} is installed. Restart GridLock to use it."), |ui| {
                    if button(ui, Btn::Primary, Some(crate::icons::ROTATE_CCW), "Restart GridLock", !busy).clicked() {
                        acts.push(Action::RestartApp);
                    }
                });
                return;
            }
            match &data {
                None if checking => pad(ui, |ui| loading(ui, "Asking GitHub for the newest version")),
                None => row(ui, "Newest version", "Not checked yet. Press Check now.", |_| {}),
                Some(v) if v["ok"] == false => pad(ui, |ui| note(ui, &format!("The check failed: {}", s(&v["error"])))),
                Some(v) if v["simulated"] == true => row(ui, "Newest version", "Simulation: GridLock does not check for updates.", |_| {}),
                Some(v) => {
                    let latest = s(&v["latest"]);
                    if v["available"] == true {
                        row(ui, "Newest version", &format!("GridLock {latest} is available."), |ui| {
                            if button(ui, Btn::Primary, Some(crate::icons::DOWNLOAD), "Install update", !busy).clicked() {
                                acts.push(Action::AskAction(update_action().into(), Some(latest.clone())));
                            }
                        });
                    } else {
                        row(ui, "Newest version", &format!("GridLock {latest}. You have the newest version."), |ui| {
                            tag(ui, "up to date", GREEN);
                        });
                    }
                }
            }
        },
    );
    if check {
        acts.push(Action::Refresh("update".into()));
    }
    ui.add_space(10.0);
    let auto = app.update_auto;
    section(
        ui,
        "Automatic check",
        |_| {},
        |ui| {
            row(
                ui,
                "Check for updates automatically",
                "When GridLock starts and every six hours while it is open. Nothing is installed until you press Install update.",
                |ui| {
                    if switch(ui, auto, true, "Check for updates automatically").clicked() {
                        acts.push(Action::SetUpdateAuto(!auto));
                    }
                },
            );
            card_sub(
                ui,
                if cfg!(windows) {
                    "Install update downloads the new Setup, keeps it locked while GridLock checks it, and starts it. Windows asks for admin rights; GridLock closes and opens again when the update is in."
                } else {
                    "Install update asks for your password. GridLock's helper then downloads the new version itself, checks it and puts the files where the installer puts them."
                },
            );
        },
    );
}
