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

fn drivers(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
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
                        row_with(ui, RowSpec { name: &title, desc: &sub, more: more_for("win.drivers.install"), ..Default::default() }, |ui| {
                            if ghost_button(ui, "Install", !busy && app.scan.as_ref().is_some_and(|s| s.helper.is_ok())).clicked() {
                                acts.push(Action::AskAction("win.drivers.install".into(), Some(id.clone())));
                            }
                        });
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
                        "Comes from your distribution: Discover / software updates for Mesa (AMD, Intel), or the nvidia-driver package (NVIDIA). GridLock doesn't install kernel drivers.",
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
