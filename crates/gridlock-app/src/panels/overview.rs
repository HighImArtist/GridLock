//! Overview: Dashboard and System Monitor.

use super::*;
use crate::app::{Action, GridLockApp, Panel};
use eframe::egui::{Frame, Margin};

/// Processes GridLock never ends (legacy list + the Linux session's core).
const UNKILLABLE: &[&str] = &[
    // Windows (legacy metrics.rs)
    "system",
    "registry",
    "memory compression",
    "secure system",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "gridlock-svc.exe",
    "gridlock-helper.exe",
    // Linux
    "systemd",
    "init",
    "kthreadd",
    "dbus-daemon",
    "dbus-broker",
    "kwin_wayland",
    "kwin_x11",
    "plasmashell",
    "xorg",
    "xwayland",
    "sddm",
    "gdm",
    "gnome-shell",
    "pipewire",
    "wireplumber",
    "polkitd",
    "gridlock-helper",
];

pub fn unkillable(name: &str) -> bool {
    UNKILLABLE.contains(&name.to_ascii_lowercase().as_str())
}

fn stat_card(ui: &mut Ui, label: &str, value: &str, hist: Option<&std::collections::VecDeque<f32>>, color: Color32) {
    Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER)).corner_radius(CornerRadius::same(R_LG)).inner_margin(Margin::same(10)).show(
        ui,
        |ui| {
            ui.set_width(164.0);
            ui.set_height(64.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(egui::Label::new(RichText::new(label).size(11.0).color(TEXT3)).truncate());
                ui.add(egui::Label::new(RichText::new(value).size(14.0).monospace().color(TEXT)).truncate());
                if let Some(h) = hist {
                    sparkline(ui, h, color);
                }
            });
        },
    );
}

fn stat_strip(app: &GridLockApp, ui: &mut Ui, procs: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        stat_card(ui, "CPU", &format!("{:.0}%", app.cpu), Some(&app.cpu_hist), accent());
        let (u, t) = app.mem;
        stat_card(ui, "Memory", &format!("{:.1} / {}", u as f64 / 1_073_741_824.0, fmt_bytes(t)), Some(&app.mem_hist), GREEN);
        let gpu = app.telemetry.iter().flatten().find_map(|t| t.util_pct).map(|u| format!("{u}%")).unwrap_or_else(|| "—".into());
        stat_card(ui, "GPU", &gpu, Some(&app.gpu_hist), ORANGE);
        if procs {
            stat_card(ui, "Processes", &app.procs.iter().map(|p| p.pids.len()).sum::<usize>().to_string(), None, TEXT2);
        } else {
            let (label, val) = match &app.disk {
                Some((m, total, avail)) => (format!("Disk {m}"), format!("{} free / {}", fmt_bytes(*avail), fmt_bytes(*total))),
                None => ("Disk".into(), "—".into()),
            };
            stat_card(ui, &label, &val, None, TEXT2);
            stat_card(ui, "Uptime", &fmt_uptime(uptime()), None, TEXT2);
        }
    });
}

fn uptime() -> u64 {
    sysinfo::System::uptime().unwrap_or(0)
}

pub fn specs_grid(app: &GridLockApp, ui: &mut Ui) {
    let Some(s) = &app.scan else { return };
    let cores = app.sys.as_ref().map(|s| s.cpus().len()).unwrap_or(0);
    let phys = sysinfo::System::physical_core_count();
    let gpu = s.gpus.first();
    section(
        ui,
        "This PC",
        |_| {},
        |ui| {
            Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                egui::Grid::new("specs").num_columns(2).spacing(egui::vec2(24.0, 6.0)).show(ui, |ui| {
                    kv(ui, "CPU", if s.cpu_name.is_empty() { "unknown" } else { &s.cpu_name });
                    kv(
                        ui,
                        "Cores",
                        &match phys.ok() {
                            Some(p) => format!("{p} cores / {cores} threads"),
                            None => format!("{cores} threads"),
                        },
                    );
                    kv(ui, "RAM", &fmt_bytes(app.mem.1));
                    kv(ui, "GPU", gpu.map(|g| g.name.as_str()).unwrap_or("none found"));
                    kv(
                        ui,
                        "Driver",
                        &gpu.map(|g| format!("{} {}", g.driver.clone().unwrap_or_default(), g.driver_version.clone().unwrap_or_default()))
                            .unwrap_or_default(),
                    );
                    let os = format!(
                        "{} {}",
                        sysinfo::System::name().unwrap_or_else(|_| app.platform.os_name().to_string()),
                        sysinfo::System::os_version().unwrap_or_default()
                    );
                    kv(ui, "OS", &os);
                });
            });
        },
    );
}

pub fn dashboard(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "Dashboard", "Live state of this machine. Everything GridLock changes can be put back from Restore Points.");
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    specs_grid(app, ui);
    ui.add_space(10.0);
    stat_strip(app, ui, false);
    ui.add_space(10.0);
    let s = app.scan.as_ref().unwrap();
    let sc = gridlock_platform::hardening_score(&s.security);
    let total = s.security.len();
    let active = s.security.iter().filter(|c| c.state == CheckState::Pass).count();
    section(
        ui,
        "Protection",
        |ui| {
            if ghost_button(ui, "Open Security Center", true).clicked() {
                acts.push(Action::Nav(Panel::Security));
            }
            ui.label(RichText::new(format!("{active} of {total} on")).size(11.0).color(TEXT3));
        },
        |ui| {
            row(ui, "Hardening score", &score_line(&sc), |ui| score_tag(ui, &sc));
            let mut worst: Vec<&Check> = s.security.iter().filter(|c| c.state != CheckState::Pass).collect();
            worst.sort_by_key(|c| match c.state {
                CheckState::Fail => 0,
                CheckState::Unknown => 1,
                CheckState::Warn => 2,
                CheckState::Pass => 3,
            });
            let top: Vec<Check> = worst.into_iter().take(5).cloned().collect();
            check_rows(ui, &top);
            let vpn = match (&s.vpn.interfaces.first(), &s.vpn.killswitch) {
                (Some(i), ks) => {
                    (format!("Connected via {}{}", i.name, if ks.is_some() { ", kill switch armed" } else { "" }), GREEN, "on")
                }
                (None, Some(t)) => (format!("Disconnected — kill switch armed for {t} (traffic blocked)"), ORANGE, "blocked"),
                (None, None) => ("Not connected".into(), TEXT3, "off"),
            };
            row(ui, "VPN", &vpn.0, |ui| {
                tag(ui, vpn.2, vpn.1);
            });
        },
    );
    ui.add_space(10.0);
    section(ui, "Gaming tools", |_| {}, |ui| check_rows(ui, &s.gaming));
    ui.add_space(10.0);
    let mut copy = false;
    let events = &app.events;
    section(
        ui,
        "Recent events",
        |ui| {
            copy = ghost_button(ui, "Copy", !events.is_empty()).on_hover_text("Copy every recent event to the clipboard").clicked();
            ui.label(
                RichText::new(if events.is_empty() { String::new() } else { format!("{} logged", events.len()) }).size(11.0).color(TEXT3),
            );
        },
        |ui| {
            if events.is_empty() {
                row(ui, "Nothing yet", "Changes, restores, scans and repairs you run appear here.", |_| {});
            }
            for (t, msg, ok) in events.iter().rev().take(12) {
                let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                row(ui, msg, &fmt_time(secs), |ui| {
                    tag(ui, if *ok { "ok" } else { "failed" }, if *ok { GREEN } else { RED });
                });
            }
        },
    );
    if copy {
        ui.ctx().copy_text(events_text(app));
    }
}

pub fn events_text(app: &GridLockApp) -> String {
    app.events
        .iter()
        .map(|(t, m, ok)| {
            let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            format!("{}  {}  {}", fmt_time(secs), if *ok { "OK  " } else { "FAIL" }, m)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn sysmon(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "System Monitor", "What is running and what it costs. End a misbehaving app; system processes are protected.");
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    specs_grid(app, ui);
    ui.add_space(10.0);
    stat_strip(app, ui, true);
    ui.add_space(10.0);
    let filter = app.draft("sysmon.filter").unwrap_or("").to_string();
    let sort = app.draft("sysmon.sort").unwrap_or("cpu").to_string();
    let paused = app.procs_paused;
    let mut hdr: Vec<Action> = Vec::new();
    section(
        ui,
        "Processes",
        |ui| {
            if ghost_button(ui, if paused { "Resume" } else { "Pause" }, true).clicked() {
                app.procs_paused = !paused;
            }
            for (id, label) in [("name", "Name"), ("mem", "Memory"), ("cpu", "CPU")] {
                if ui.selectable_label(sort == id, label).clicked() {
                    hdr.push(set_draft("sysmon.sort", id.into()));
                }
            }
            let mut f = filter.clone();
            ui.add(egui::TextEdit::singleline(&mut f).hint_text("Filter").desired_width(160.0));
            if f != filter {
                hdr.push(set_draft("sysmon.filter", f));
            }
        },
        |ui| {
            let q = filter.to_lowercase();
            let mut rows: Vec<&crate::app::ProcRow> =
                app.procs.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q)).collect();
            match sort.as_str() {
                "name" => rows.sort_by_key(|p| p.name.to_lowercase()),
                "mem" => rows.sort_by_key(|p| std::cmp::Reverse(p.mem)),
                _ => {}
            }
            if rows.is_empty() {
                row(ui, if app.procs.is_empty() { "Reading processes…" } else { "No process matches" }, "", |_| {});
            }
            for p in rows.into_iter().take(50) {
                let n = p.pids.len();
                let desc = format!(
                    "{} · {:.1}% CPU · {}{}",
                    if n == 1 { format!("PID {}", p.pids[0]) } else { format!("{n} processes") },
                    p.cpu,
                    fmt_bytes(p.mem),
                    if p.mine { "" } else { " · another user's" }
                );
                row(ui, &p.name, &desc, |ui| {
                    let protected = unkillable(&p.name) || p.pids.contains(&std::process::id());
                    if danger_button(ui, "End", !protected && p.mine)
                        .on_hover_text(if protected { "Protected system process" } else { "" })
                        .clicked()
                    {
                        acts.push(Action::AskKill(p.name.clone(), p.pids.clone()));
                    }
                });
            }
        },
    );
    acts.extend(hdr);
}
