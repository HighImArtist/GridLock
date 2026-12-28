//! Overview: Dashboard and System Monitor.

use super::*;
use crate::app::{Action, GridLockApp, Panel};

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

fn uptime() -> u64 {
    sysinfo::System::uptime().unwrap_or(0)
}

/// The spec line under the page header (`.sm-specs`): CPU, cores, RAM, GPU,
/// driver, OS.
fn specs_line(app: &GridLockApp, ui: &mut Ui) {
    let Some(s) = &app.scan else { return };
    let cores = app.sys.as_ref().map(|s| s.cpus().len()).unwrap_or(0);
    let phys = sysinfo::System::physical_core_count();
    let gpu = s.gpus.first();
    let os = format!(
        "{} {}",
        sysinfo::System::name().unwrap_or_else(|_| app.platform.os_name().to_string()),
        sysinfo::System::os_version().unwrap_or_default()
    );
    let items = [
        ("CPU", if s.cpu_name.is_empty() { "unknown".to_string() } else { s.cpu_name.clone() }),
        (
            "Cores",
            match phys.ok() {
                Some(p) => format!("{p} cores / {cores} threads"),
                None => format!("{cores} threads"),
            },
        ),
        ("RAM", fmt_bytes(app.mem.1)),
        ("GPU", gpu.map(|g| g.name.clone()).unwrap_or_else(|| "none found".into())),
        (
            "Driver",
            gpu.map(|g| format!("{} {}", g.driver.clone().unwrap_or_default(), g.driver_version.clone().unwrap_or_default()))
                .unwrap_or_default(),
        ),
        ("OS", os),
    ];
    specs(ui, &items);
}

/// The live load strip: CPU, memory, GPU, then disk + uptime (Dashboard) or
/// the process count (System Monitor).
fn load_strip(app: &GridLockApp, ui: &mut Ui, procs: bool) {
    let (u, t) = app.mem;
    let ram = if t > 0 { u as f64 / t as f64 * 100.0 } else { 0.0 };
    let tel = app.telemetry.iter().flatten().next();
    let gpu = tel.and_then(|t| t.util_pct).map(|u| u.to_string()).unwrap_or_else(|| "—".into());
    let temp = tel.and_then(|t| t.temp_c).map(|c| format!("temp {c:.0} °C")).unwrap_or_else(|| "temp —".into());
    let cores = app.sys.as_ref().map(|s| s.cpus().len()).unwrap_or(0);
    let mut cells = vec![
        Stat {
            label: "CPU".into(),
            value: format!("{:.0}", app.cpu),
            unit: "%",
            sub: format!("{cores} threads"),
            spark: Some((&app.cpu_hist, accent())),
        },
        Stat {
            label: "Memory".into(),
            value: format!("{ram:.0}"),
            unit: "%",
            sub: format!("{:.1} of {}", u as f64 / 1_073_741_824.0, fmt_bytes(t)),
            spark: Some((&app.mem_hist, GREEN)),
        },
    ];
    let gpu_unit = if gpu == "—" { "" } else { "%" };
    if procs {
        // The legacy System Monitor strip: GPU load and temperature apart,
        // then the system disk with the uptime.
        let name = app.scan.as_ref().and_then(|s| s.gpus.first()).map(|g| g.name.clone()).unwrap_or_default();
        cells.push(Stat { label: "GPU load".into(), unit: gpu_unit, value: gpu, sub: name, spark: Some((&app.gpu_hist, ORANGE)) });
        let tc = tel.and_then(|t| t.temp_c);
        cells.push(Stat {
            label: "GPU temp".into(),
            value: tc.map_or_else(|| "—".into(), |c| format!("{c:.0}")),
            unit: if tc.is_some() { "°C" } else { "" },
            sub: tel.and_then(|t| t.fan_pct).map(|f| format!("fan {f}%")).unwrap_or_default(),
            spark: Some((&app.temp_hist, RED)),
        });
        let (label, val, _) = disk_cell(app);
        let has = val != "—";
        cells.push(Stat {
            label,
            value: val,
            unit: if has { "%" } else { "" },
            sub: format!("uptime {}", fmt_uptime(uptime())),
            spark: None,
        });
    } else {
        cells.push(Stat { label: "GPU".into(), unit: gpu_unit, value: gpu, sub: temp, spark: Some((&app.gpu_hist, ORANGE)) });
        let (label, val, sub) = disk_cell(app);
        let has = val != "—";
        cells.push(Stat { label, value: val, unit: if has { "%" } else { "" }, sub, spark: None });
        cells.push(Stat { label: "Uptime".into(), value: fmt_uptime(uptime()), unit: "", sub: "since last boot".into(), spark: None });
    }
    stat_strip(ui, &cells);
}

/// The system disk: label, used %, and how much is free.
fn disk_cell(app: &GridLockApp) -> (String, String, String) {
    match &app.disk {
        Some((m, total, avail)) => (
            format!("Disk {m}"),
            format!("{:.0}", (1.0 - *avail as f64 / (*total).max(1) as f64) * 100.0),
            format!("{} free of {}", fmt_bytes(*avail), fmt_bytes(*total)),
        ),
        None => ("Disk".into(), "—".into(), String::new()),
    }
}

/// Which icon a protection or tool check had in the old app.
pub fn check_icon(name: &str) -> &'static str {
    use crate::icons::*;
    let n = name.to_ascii_lowercase();
    let has = |k: &str| n.contains(k);
    if has("firewall") {
        BRICK_WALL
    } else if has("encrypt") || has("bitlocker") {
        FILE_LOCK_2
    } else if has("secure boot") || has("tpm") {
        SHIELD_CHECK
    } else if has("lockdown") || has("tamper") {
        LOCK
    } else if has("apparmor") || has("selinux") || has("memory integrity") || has("core isolation") {
        CPU
    } else if has("update") || has("definition") {
        DATABASE
    } else if has("ssh") || has("remote") {
        SQUARE_TERMINAL
    } else if has("account control") || has("uac") || has("sudo") {
        USER_CHECK
    } else if has("vpn") {
        NETWORK
    } else if has("scan") {
        SCAN_SEARCH
    } else if has("threat") || has("malware") || has("clamav") || has("antivirus") {
        BUG
    } else if has("cloud") {
        CLOUD
    } else if has("gamemode") || has("game") {
        GAMEPAD_2
    } else if has("mangohud") || has("overlay") || has("fps") {
        GAUGE
    } else if has("hardening") || has("score") {
        SHIELD_CHECK
    } else {
        SHIELD
    }
}

pub fn dashboard(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "Dashboard", "Live state of this machine. Everything GridLock changes can be put back from Restore Points.");
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    specs_line(app, ui);
    load_strip(app, ui, false);
    ui.add_space(12.0);
    let s = app.scan.as_ref().unwrap();
    let sc = gridlock_platform::hardening_score(&s.security);
    let total = s.security.len();
    let active = s.security.iter().filter(|c| c.state == CheckState::Pass).count();
    let mut copy = false;
    let events = &app.events;
    grid2(
        ui,
        |ui| {
            section_icon(
                ui,
                Some(crate::icons::SHIELD_CHECK),
                "Protection",
                |ui| {
                    if button(ui, Btn::Quiet, Some(crate::icons::SHIELD_CHECK), "Open Security Center", true).clicked() {
                        acts.push(Action::Nav(Panel::Security));
                    }
                    meta(ui, &format!("{active} of {total} on"));
                },
                |ui| {
                    row_icon(ui, crate::icons::SHIELD_CHECK, TEXT3, "Hardening score", &score_line(&sc), |ui| score_tag(ui, &sc));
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
                    row_icon(ui, crate::icons::NETWORK, TEXT3, "VPN", &vpn.0, |ui| {
                        tag(ui, vpn.2, vpn.1);
                    });
                },
            );
            if !s.gaming.is_empty() {
                ui.add_space(12.0);
                section_icon(ui, Some(crate::icons::GAMEPAD_2), "Gaming tools", |_| {}, |ui| check_rows(ui, &s.gaming));
            }
        },
        |ui| {
            section_icon(
                ui,
                Some(crate::icons::SCROLL_TEXT),
                "Recent events",
                |ui| {
                    if !events.is_empty() {
                        copy = button(ui, Btn::Quiet, Some(crate::icons::COPY), "Copy", true)
                            .on_hover_text("Copy every recent event to the clipboard")
                            .clicked();
                        meta(ui, &format!("{} logged", events.len()));
                    }
                },
                |ui| {
                    if events.is_empty() {
                        empty(ui, "Nothing yet. Changes, restores, scans and repairs you run appear here.");
                    } else {
                        pad(ui, |ui| {
                            for (i, (t, msg, ok)) in events.iter().rev().take(12).enumerate() {
                                let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                                audit_row(
                                    ui,
                                    i > 0,
                                    &fmt_time(secs),
                                    if *ok { "ok" } else { "failed" },
                                    if *ok { GREEN } else { RED },
                                    msg,
                                );
                            }
                        });
                    }
                },
            );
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
    specs_line(app, ui);
    load_strip(app, ui, true);
    ui.add_space(12.0);
    let filter = app.draft("sysmon.filter").unwrap_or("").to_string();
    let sort = app.draft("sysmon.sort").unwrap_or("cpu").to_string();
    let paused = app.procs_paused;
    let mut hdr: Vec<Action> = Vec::new();
    let q = filter.to_lowercase();
    let mut rows: Vec<&crate::app::ProcRow> = app.procs.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q)).collect();
    match sort.as_str() {
        "name" => rows.sort_by_key(|p| p.name.to_lowercase()),
        "mem" => rows.sort_by_key(|p| std::cmp::Reverse(p.mem)),
        _ => {}
    }
    let shown = rows.len();
    let mut toggle_pause = false;
    let mut refresh = false;
    section_icon(
        ui,
        Some(crate::icons::APP_WINDOW),
        "Processes",
        |ui| {
            refresh = button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Refresh", true).clicked();
            let (g, l) = if paused { (crate::icons::PLAY, "Resume") } else { (crate::icons::PAUSE, "Pause") };
            toggle_pause = button(ui, Btn::Quiet, Some(g), l, true).clicked();
            let mut f = filter.clone();
            input(ui, &mut f, "Filter…", 160.0);
            if f != filter {
                acts.push(set_draft("sysmon.filter", f));
            }
            meta(ui, &shown.to_string());
        },
        |ui| {
            // Table (`.sm-table`): 28px rows, sortable headers.
            let cols = proc_cols(ui.available_width());
            table_head(ui, &cols, &sort, &mut hdr);
            if rows.is_empty() {
                empty(ui, if app.procs.is_empty() { "Reading processes…" } else { "No process matches." });
            }
            for p in rows.into_iter().take(50) {
                let protected = unkillable(&p.name) || p.pids.contains(&std::process::id());
                let status = if protected {
                    ("protected", TEXT3)
                } else if !p.mine {
                    ("another user's", TEXT3)
                } else {
                    ("", TEXT3)
                };
                if proc_row(ui, &cols, p, status, !protected && p.mine) {
                    hdr.push(Action::AskKill(p.name.clone(), p.pids.clone()));
                }
            }
        },
    );
    if toggle_pause {
        app.procs_paused = !paused;
    }
    if refresh {
        app.refresh_procs();
    }
    acts.extend(hdr);
}

/// Column x-offsets and widths of the process table: Name, PID, CPU, RAM,
/// Status, End.
struct Cols {
    x: [f32; 6],
    w: [f32; 6],
}

fn proc_cols(total: f32) -> Cols {
    let w = [0.0, 90.0, 80.0, 90.0, 120.0, 40.0];
    let name = (total - w[1..].iter().sum::<f32>()).max(140.0);
    let w = [name, w[1], w[2], w[3], w[4], w[5]];
    let mut x = [0.0; 6];
    for i in 1..6 {
        x[i] = x[i - 1] + w[i - 1];
    }
    Cols { x, w }
}

fn table_head(ui: &mut Ui, c: &Cols, sort: &str, hdr: &mut Vec<Action>) {
    flush_block(ui, |ui| table_head_inner(ui, c, sort, hdr));
}

fn table_head_inner(ui: &mut Ui, c: &Cols, sort: &str, hdr: &mut Vec<Action>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    let heads = [
        ("Name", Some("name"), false),
        ("PID", None, false),
        ("CPU", Some("cpu"), true),
        ("RAM", Some("mem"), true),
        ("Status", None, false),
    ];
    for (i, (label, key, right)) in heads.iter().enumerate() {
        let cell = egui::Rect::from_min_size(rect.min + egui::vec2(c.x[i], 0.0), egui::vec2(c.w[i] - 10.0, 28.0));
        let active = key.is_some_and(|k| k == sort);
        let mut text = label.to_string();
        if active {
            text.push_str(if *key == Some("name") { " ▴" } else { " ▾" });
        }
        let align = if *right { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER };
        let pos = if *right { cell.right_center() } else { cell.left_center() };
        if let Some(k) = key {
            let r = ui.interact(cell, ui.scope_id().with(("th", i)), egui::Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Sort by {label}")));
            if r.clicked() {
                hdr.push(set_draft("sysmon.sort", k.to_string()));
            }
        }
        ui.painter().text(pos, align, text, medium(11.0), if active { TEXT } else { TEXT3 });
    }
}

/// One process row; true when its End button was clicked.
fn proc_row(ui: &mut Ui, c: &Cols, p: &crate::app::ProcRow, status: (&str, Color32), can_end: bool) -> bool {
    flush_block(ui, |ui| proc_row_inner(ui, c, p, status, can_end))
}

fn proc_row_inner(ui: &mut Ui, c: &Cols, p: &crate::app::ProcRow, status: (&str, Color32), can_end: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    let hot = resp.hovered() || ui.rect_contains_pointer(rect);
    if hot {
        let x = bleed().unwrap_or(rect.x_range());
        ui.painter().rect_filled(egui::Rect::from_x_y_ranges(x, rect.y_range()), 0.0, SURFACE);
    }
    let cell = |i: usize| egui::Rect::from_min_size(rect.min + egui::vec2(c.x[i], 0.0), egui::vec2(c.w[i] - 10.0, 28.0));
    let n = p.pids.len();
    let name_col = TEXT;
    let galley = ui.painter().layout_no_wrap(p.name.clone(), medium(12.0), name_col);
    let name_rect = cell(0);
    ui.painter().with_clip_rect(name_rect).galley(
        name_rect.left_center() - egui::vec2(0.0, galley.size().y / 2.0),
        galley.clone(),
        name_col,
    );
    if n > 1 {
        ui.painter().text(
            name_rect.left_center() + egui::vec2(galley.size().x + 6.0, 0.0),
            egui::Align2::LEFT_CENTER,
            n.to_string(),
            mono(11.0),
            TEXT3,
        );
    }
    let pid = if n == 1 { p.pids[0].to_string() } else { "—".into() };
    ui.painter().text(cell(1).left_center(), egui::Align2::LEFT_CENTER, pid, mono(12.0), TEXT2);
    ui.painter().text(cell(2).right_center(), egui::Align2::RIGHT_CENTER, format!("{:.1}%", p.cpu), mono(12.0), TEXT2);
    ui.painter().text(cell(3).right_center(), egui::Align2::RIGHT_CENTER, fmt_bytes(p.mem), mono(12.0), TEXT2);
    ui.painter().text(cell(4).left_center(), egui::Align2::LEFT_CENTER, status.0, regular(12.0), status.1);
    // `.sm-kill`: a 24px X, red on hover; hidden for protected processes.
    let k = egui::Rect::from_center_size(cell(5).left_center() + egui::vec2(12.0, 0.0), egui::vec2(24.0, 24.0));
    let mut clicked = false;
    if can_end {
        let r = ui.interact(k, ui.scope_id().with(("kill", &p.name)), egui::Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("End {}", p.name)));
        let kh = r.hovered();
        if kh {
            ui.painter().rect_stroke(k, CornerRadius::same(R_SM), Stroke::new(1.0, RED.gamma_multiply(0.4)), egui::StrokeKind::Inside);
        }
        let col = if kh {
            RED
        } else if hot {
            TEXT3
        } else {
            TEXT3.gamma_multiply(0.6)
        };
        paint_icon(ui, k.center(), crate::icons::X, 14.0, col);
        clicked = r.on_hover_text("End this program").clicked();
    }
    clicked
}
