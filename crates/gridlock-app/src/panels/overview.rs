//! Home: the overview of this PC and the programs that run on it.

use super::*;
use crate::app::{Action, GridLockApp, Panel, area_of};

/// Processes GridLock never ends (Windows' own and the core of a Linux session).
const UNKILLABLE: &[&str] = &[
    // Windows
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

/// The numbers of the processor, the memory, the graphics card and the disk.
fn load_tiles(app: &GridLockApp) -> [Stat<'_>; 4] {
    let (used, all) = app.mem;
    let tel = app.telemetry.iter().flatten().next();
    let gpu = tel.and_then(|t| t.util_pct);
    let heat = tel.and_then(|t| t.temp_c).map(|c| format!("{c:.0} °C"));
    let fan = tel.and_then(|t| t.fan_pct).map(|f| format!("fan {f}%"));
    let cores = app.sys.as_ref().map_or(0, |s| s.cpus().len());
    let (_, disk, free) = disk_cell(app);
    [
        Stat {
            label: "Processor".into(),
            value: format!("{:.0}", app.cpu),
            unit: "%",
            sub: format!("{cores} threads"),
            spark: Some((&app.cpu_hist, accent())),
        },
        Stat {
            label: "Memory".into(),
            value: format!("{:.0}", if all > 0 { used as f64 / all as f64 * 100.0 } else { 0.0 }),
            unit: "%",
            sub: format!("{} of {}", fmt_bytes(used), fmt_bytes(all)),
            spark: Some((&app.mem_hist, accent())),
        },
        Stat {
            label: "Graphics card".into(),
            value: gpu.map_or_else(|| "—".into(), |u| u.to_string()),
            unit: if gpu.is_some() { "%" } else { "" },
            sub: [heat, fan].into_iter().flatten().collect::<Vec<_>>().join(", "),
            spark: Some((&app.gpu_hist, accent())),
        },
        Stat { label: "Disk".into(), unit: if disk == "—" { "" } else { "%" }, value: disk, sub: free, spark: None },
    ]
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

/// The icon of a protection or tool check.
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

/// The gap between the tiles of the overview.
const GAP: f32 = 10.0;

pub fn dashboard(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    app.banners(ui);
    let Some(s) = &app.scan else {
        loading(ui, "Having a look at this PC");
        return;
    };
    let w = ui.available_width();
    let beside = w >= 860.0;

    // how the PC is doing, with its four numbers beside it
    let high = if beside { 254.0 } else { 196.0 };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, if beside { high } else { high * 2.0 + GAP }), egui::Sense::hover());
    let state = egui::Rect::from_min_size(rect.min, egui::vec2(if beside { (w - GAP) * 0.5 } else { w }, high));
    let numbers = if beside { rect.with_min_x(state.right() + GAP) } else { rect.with_min_y(state.bottom() + GAP) };
    state_tile(ui, state, &s.security, acts);
    let size = (numbers.size() - egui::Vec2::splat(GAP)) / 2.0;
    for (i, c) in load_tiles(app).iter().enumerate() {
        let at = numbers.min + egui::vec2((i % 2) as f32, (i / 2) as f32) * (size + egui::Vec2::splat(GAP));
        stat_tile(ui, egui::Rect::from_min_size(at, size), c);
    }

    // one thing to do in each part
    ui.add_space(GAP);
    let doors = doors(app, s);
    let cols = if beside { doors.len() } else { 2 };
    let each = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
    for line in doors.chunks(cols) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 138.0), egui::Sense::hover());
        for (i, d) in line.iter().enumerate() {
            let at = rect.min + egui::vec2(i as f32 * (each + GAP), 0.0);
            if door(ui, egui::Rect::from_min_size(at, egui::vec2(each, rect.height())), d) {
                acts.push(Action::Nav(d.panel));
            }
        }
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }

    ui.add_space(6.0);
    let mut copy = false;
    grid2(
        ui,
        |ui| {
            section(
                ui,
                "This PC",
                |_| {},
                |ui| {
                    for (name, what) in &s.parts {
                        pc_line(ui, name, what);
                    }
                    if let Some(i) = s.vpn.interfaces.first() {
                        pc_line(ui, "VPN", &format!("on, through {}", i.name));
                    } else if let Some(t) = &s.vpn.killswitch {
                        pc_line(ui, "VPN", &format!("off; the kill switch of {t} blocks the internet"));
                    }
                },
            );
            if !s.gaming.is_empty() {
                section_icon(ui, Some(crate::icons::GAMEPAD_2), "Tools for games", |_| {}, |ui| check_rows(ui, &s.gaming));
            }
        },
        |ui| {
            section(
                ui,
                "What GridLock did",
                |ui| {
                    if !app.events.is_empty() {
                        copy = button(ui, Btn::Quiet, Some(crate::icons::COPY), "Copy", true).clicked();
                    }
                },
                |ui| {
                    if app.events.is_empty() {
                        empty(ui, "Nothing yet. What you change, undo or check is listed here.");
                        return;
                    }
                    pad(ui, |ui| {
                        for (i, (t, msg, ok)) in app.events.iter().rev().take(12).enumerate() {
                            let secs = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                            let (word, tone) = if *ok { ("done", GREEN) } else { ("failed", RED) };
                            audit_row(ui, i > 0, &fmt_time(secs), word, tone, msg);
                        }
                    });
                },
            );
        },
    );
    if copy {
        ui.ctx().copy_text(events_text(app));
    }
}

/// The large light tile: whether anything needs a look, what, and the way there.
fn state_tile(ui: &mut Ui, rect: egui::Rect, checks: &[Check], acts: &mut Vec<Action>) {
    let mut open: Vec<&Check> = checks.iter().filter(|c| matches!(c.state, CheckState::Fail | CheckState::Warn)).collect();
    open.sort_by_key(|c| c.state != CheckState::Fail);
    let p = ui.painter().clone();
    p.rect_filled(rect, CornerRadius::same(R_XL), area_colour(IVORY));
    let left = rect.left() + 26.0;
    let room = rect.width() - 52.0;
    let (glyph, line) = match open.len() {
        0 => (crate::icons::SHIELD_CHECK, "This PC is in good shape".to_string()),
        1 => (crate::icons::SHIELD_ALERT, "One thing needs a look".to_string()),
        n => (crate::icons::SHIELD_ALERT, format!("{n} things need a look")),
    };
    let text = p.layout(line, wide(33.0), ON_INK, room - 54.0);
    let mut y = rect.top() + 22.0;
    p.galley(egui::pos2(left, y), text.clone(), ON_INK);
    paint_icon(ui, rect.right_top() + egui::vec2(-42.0, 42.0), glyph, 34.0, ON_INK);
    y += text.size().y + 12.0;
    let quiet = ON_INK.gamma_multiply(0.74);
    let names: Vec<String> = match open.len() {
        0 => vec!["Firewall, updates and the other protections GridLock can see are on.".into()],
        _ => open.iter().take(3).map(|c| format!("{}: {}", c.name, first_sentence(&c.detail))).collect(),
    };
    for n in names {
        let mut job = egui::text::LayoutJob::simple(n, medium(14.0), quiet, room);
        job.wrap.max_rows = if open.is_empty() { 2 } else { 1 };
        let g = p.layout_job(job);
        p.galley(egui::pos2(left, y), g.clone(), quiet);
        y += g.size().y + 6.0;
    }
    let text = p.layout_no_wrap(if open.is_empty() { "See all of it" } else { "Show me" }.into(), semibold(14.5), area_colour(IVORY));
    let key = egui::Rect::from_min_size(egui::pos2(left, rect.bottom() - 62.0), text.size() + egui::vec2(36.0, 20.0));
    let resp = ui.interact(key, ui.scope_id().with("state"), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Show me"));
    p.rect_filled(key, CornerRadius::same(R + 2), if resp.hovered() { BG4 } else { ON_INK });
    p.galley(key.center() - text.size() / 2.0, text, area_colour(IVORY));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.push(Action::Nav(Panel::Security));
    }
}

/// A way into one of the parts, with how things stand there.
struct Door {
    panel: Panel,
    title: &'static str,
    state: String,
}

fn doors(app: &GridLockApp, s: &crate::app::Scan) -> [Door; 4] {
    let on = |panel: &str| {
        let usable = |t: &&TweakView| t.places.iter().any(|(p, _)| p == panel) && !matches!(t.detection, Detection::Refused { .. });
        let all: Vec<&TweakView> = s.tweaks.iter().filter(usable).collect();
        format!("{} of {} settings on", all.iter().filter(|t| t.detection == Detection::Applied).count(), all.len())
    };
    let mut changed: Vec<String> = [false, true].iter().flat_map(|admin| app.entries(*admin)).map(|e| e.tweak_id).collect();
    changed.sort();
    changed.dedup();
    let undo = match changed.len() {
        0 => "Nothing is changed yet".to_string(),
        1 => "One change, one click back".to_string(),
        n => format!("{n} changes, each with a way back"),
    };
    [
        Door { panel: Panel::Fps, title: "Boost my games", state: on("fps") },
        Door { panel: Panel::Tweaks, title: "Tune this PC", state: on("tweaks") },
        Door { panel: Panel::Exe, title: "Check a download", state: "Before you open it".into() },
        Door { panel: Panel::Restore, title: "Undo a change", state: undo },
    ]
}

fn door(ui: &mut Ui, rect: egui::Rect, d: &Door) -> bool {
    let area = area_of(d.panel);
    let resp = ui.interact(rect, ui.scope_id().with(d.title), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, d.title));
    let near = ui.ctx().animate_bool(resp.id.with("near"), resp.hovered() || resp.has_focus());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_LG), mix(Color32::WHITE, 0.28 * near, area_colour(area.colour)));
    paint_icon(ui, rect.left_top() + egui::vec2(30.0, 32.0), area.icon, 24.0, ON_INK);
    let arrow = rect.right_top() + egui::vec2(-28.0 + 4.0 * near, 32.0);
    paint_icon(ui, arrow, crate::icons::CHEVRON_RIGHT, 20.0, ON_INK);
    let fit = |text: &str, font: egui::FontId, ink: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 34.0);
        p.layout_job(job)
    };
    p.galley(rect.left_bottom() + egui::vec2(18.0, -61.0), fit(d.title, wide(18.0), ON_INK), ON_INK);
    let quiet = ON_INK.gamma_multiply(0.78);
    p.galley(rect.left_bottom() + egui::vec2(18.0, -34.0), fit(&d.state, medium(13.5), quiet), quiet);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn pc_line(ui: &mut Ui, name: &str, what: &str) {
    flush_block(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::hover());
        let p = ui.painter();
        p.text(rect.left_center(), egui::Align2::LEFT_CENTER, name, regular(13.5), TEXT3);
        let mut job = egui::text::LayoutJob::simple_singleline(what.to_string(), medium(13.5), TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 120.0);
        let g = p.layout_job(job);
        p.galley(egui::pos2(rect.left() + 120.0, rect.center().y - g.size().y / 2.0), g, TEXT);
    });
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
    page_header(ui, "What's running", "Programs and what they use. End one that misbehaves; the system's own are protected.");
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    stat_strip(ui, &load_tiles(app));
    ui.add_space(6.0);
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
        "Programs",
        |ui| {
            refresh = button(ui, Btn::Quiet, Some(crate::icons::REFRESH_CW), "Refresh", true).clicked();
            let (g, l) = if paused { (crate::icons::PLAY, "Resume") } else { (crate::icons::PAUSE, "Pause") };
            toggle_pause = button(ui, Btn::Quiet, Some(g), l, true).clicked();
            let mut f = filter.clone();
            input(ui, &mut f, "Find a program", 180.0);
            if f != filter {
                acts.push(set_draft("sysmon.filter", f));
            }
            meta(ui, &shown.to_string());
        },
        |ui| {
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
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
    let heads = [
        ("Name", Some("name"), false),
        ("PID", None, false),
        ("CPU", Some("cpu"), true),
        ("RAM", Some("mem"), true),
        ("Status", None, false),
    ];
    for (i, (label, key, right)) in heads.iter().enumerate() {
        let cell = egui::Rect::from_min_size(rect.min + egui::vec2(c.x[i], 0.0), egui::vec2(c.w[i] - 10.0, 34.0));
        let active = key.is_some_and(|k| k == sort);
        let mut text = label.to_string();
        if active {
            text.push_str(if *key == Some("name") { " ▴" } else { " ▾" });
        }
        let align = if *right { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER };
        let indent = if *label == "Status" { 18.0 } else { 0.0 };
        let pos = if *right { cell.right_center() } else { cell.left_center() + egui::vec2(indent, 0.0) };
        if let Some(k) = key {
            let r = ui.interact(cell, ui.scope_id().with(("th", i)), egui::Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Sort by {label}")));
            if r.clicked() {
                hdr.push(set_draft("sysmon.sort", k.to_string()));
            }
        }
        ui.painter().text(pos, align, text, medium(13.0), if active { TEXT } else { TEXT3 });
    }
}

/// One process row; true when its End button was clicked.
fn proc_row(ui: &mut Ui, c: &Cols, p: &crate::app::ProcRow, status: (&str, Color32), can_end: bool) -> bool {
    flush_block(ui, |ui| proc_row_inner(ui, c, p, status, can_end))
}

fn proc_row_inner(ui: &mut Ui, c: &Cols, p: &crate::app::ProcRow, status: (&str, Color32), can_end: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
    let hot = resp.hovered() || ui.rect_contains_pointer(rect);
    if hot {
        let x = bleed().unwrap_or(rect.x_range());
        ui.painter().rect_filled(egui::Rect::from_x_y_ranges(x, rect.y_range()), 0.0, SURFACE);
    }
    let cell = |i: usize| egui::Rect::from_min_size(rect.min + egui::vec2(c.x[i], 0.0), egui::vec2(c.w[i] - 10.0, 34.0));
    let n = p.pids.len();
    let name_col = TEXT;
    let galley = ui.painter().layout_no_wrap(p.name.clone(), medium(14.0), name_col);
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
            regular(12.5),
            TEXT3,
        );
    }
    let pid = if n == 1 { p.pids[0].to_string() } else { "—".into() };
    ui.painter().text(cell(1).left_center(), egui::Align2::LEFT_CENTER, pid, regular(13.5), TEXT2);
    ui.painter().text(cell(2).right_center(), egui::Align2::RIGHT_CENTER, format!("{:.1}%", p.cpu), regular(13.5), TEXT2);
    ui.painter().text(cell(3).right_center(), egui::Align2::RIGHT_CENTER, fmt_bytes(p.mem), regular(13.5), TEXT2);
    ui.painter().text(cell(4).left_center() + egui::vec2(18.0, 0.0), egui::Align2::LEFT_CENTER, status.0, regular(13.0), status.1);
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
