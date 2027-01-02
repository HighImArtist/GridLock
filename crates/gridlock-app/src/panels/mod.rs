//! The tools' pages and the parts they share: setting rows, value editors, action rows, tabs, findings and small
//! formatting helpers.

pub mod displays;
pub mod games;
pub mod hardware;
pub mod latency;
pub mod nvcpl;
pub mod optimize;
pub mod overview;
pub mod proofrun;
pub mod repair;
pub mod scanner;
pub mod security;

use crate::app::{Action, GridLockApp, LeverView, Panel, TweakView};
use crate::theme::*;
use crate::widgets::*;
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};
use gridlock_core::Refusal;
use gridlock_core::lever::Domain;
use gridlock_core::tweak::{Detection, Persistence, Privilege, Tier};
use gridlock_platform::{Check, CheckState};
use serde_json::Value;

pub fn show(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    match app.panel {
        Panel::Dashboard => overview::dashboard(app, ui, acts),
        Panel::Sysmon => overview::sysmon(app, ui, acts),
        Panel::Security => security::center(app, ui, acts),
        Panel::Exe => security::interceptor(app, ui, acts),
        Panel::Vpn => security::vpn(app, ui, acts),
        Panel::Overclock => hardware::overclock(app, ui, acts),
        Panel::Nvidia => hardware::nvidia(app, ui, acts),
        Panel::Amd => hardware::amd(app, ui, acts),
        Panel::Display => hardware::display(app, ui, acts),
        Panel::Msi => hardware::msi(app, ui, acts),
        Panel::Tweaks => optimize::tweaks(app, ui, acts),
        Panel::Restore => optimize::restore(app, ui, acts),
        Panel::Registry => optimize::registry(app, ui, acts),
        Panel::Latency => optimize::latency(app, ui, acts),
        Panel::Fps => optimize::fps(app, ui, acts),
        Panel::Games => games::page(app, ui, acts),
        Panel::Debloat => optimize::debloat(app, ui, acts),
        Panel::Troubleshoot => repair::troubleshoot(app, ui, acts),
        Panel::Theme => repair::theme(ui, acts),
        Panel::Updates => repair::updates(app, ui, acts),
    }
}

/// A tweak placement → the tab that shows it (palette navigation).
pub fn tab_for(panel: &str, group: &str) -> Option<&'static str> {
    Some(match (panel, group) {
        ("registry", "speed") => "speed",
        ("tweaks" | "registry", "safe") => "safe",
        ("tweaks" | "registry", "advanced") => "advanced",
        ("tweaks" | "registry", "caution") => "caution",
        ("tweaks", "desktop") => "desktop",
        ("nvidia", "perf_gpu" | "perf_win") => "performance",
        ("nvidia", "quality") => "quality",
        ("amd", "cpu") => "cpu",
        ("amd", "gpu") => "gpu",
        _ => return None,
    })
}

// Small helpers
pub fn fmt_bytes(b: u64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if g >= 1.0 { format!("{g:.1} GiB") } else { format!("{:.0} MiB", b as f64 / 1_048_576.0) }
}

pub fn fmt_time(secs: u64) -> String {
    // Civil date from Unix days (UTC), no time-zone database needed.
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, (rem % 3600) / 60)
}

pub fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

pub fn loading(ui: &mut Ui, what: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(format!("{what}…")).size(13.5).color(TEXT3));
}

/// A `{ok:false, error}` value as a callout; true when it was one.
pub fn failed(ui: &mut Ui, v: &Value) -> bool {
    if v["ok"] == Value::Bool(false) {
        callout(ui, ORANGE, &s(&v["error"]).replace("\"", ""));
        true
    } else {
        false
    }
}

pub fn check_color(s: CheckState) -> (Color32, &'static str) {
    match s {
        CheckState::Pass => (GREEN, "ok"),
        CheckState::Warn => (ORANGE, "check"),
        CheckState::Fail => (RED, "off"),
        CheckState::Unknown => (TEXT3, "unknown"),
    }
}

pub fn check_rows(ui: &mut Ui, checks: &[Check]) {
    for c in checks {
        let (col, word) = check_color(c.state);
        row_icon(ui, overview::check_icon(&c.name), TEXT3, &c.name, &c.detail, |ui| {
            tag(ui, word, col);
        });
    }
}

pub fn score_line(s: &gridlock_platform::Score) -> String {
    let mut t = format!("{} on, {} to check, {} off", s.pass, s.warn, s.fail);
    if s.unknown > 0 {
        t.push_str(&format!(", {} couldn't be read", s.unknown));
    }
    t
}

pub fn score_tag(ui: &mut Ui, s: &gridlock_platform::Score) {
    match s.score {
        Some(v) => tag(
            ui,
            &format!("{v}/100"),
            if v >= 90 {
                GREEN
            } else if v >= 60 {
                ORANGE
            } else {
                RED
            },
        ),
        None => tag(ui, "unknown", TEXT3),
    };
}

pub fn severity_color(sev: &str) -> Color32 {
    match sev {
        "danger" => RED,
        "warn" => ORANGE,
        "ok" => GREEN,
        _ => TEXT2,
    }
}

/// The icon of a tab.
fn tab_icon(id: &str) -> Option<&'static str> {
    use crate::icons::*;
    Some(match id {
        "speed" => ZAP,
        "safe" => SHIELD_CHECK,
        "advanced" => SLIDERS_HORIZONTAL,
        "caution" => TRIANGLE_ALERT,
        "desktop" => MONITOR,
        "apps" | "install" => DOWNLOAD,
        "manage" => PACKAGE_MINUS,
        "diagnose" => STETHOSCOPE,
        "repair" => WRENCH,
        "drivers" => PLUG,
        "packs" => LIFE_BUOY,
        "anticheat" => SHIELD_CHECK,
        "performance" | "cpu" => GAUGE,
        "quality" => SPARKLES,
        "gpu" => CIRCUIT_BOARD,
        "cpl" => SLIDERS_HORIZONTAL,
        "gpusel" | "selector" => MONITOR_PLAY,
        "driver" => INFO,
        "monitors" => MONITOR,
        "dual" => COLUMNS_2,
        "hdr" => SUN_MEDIUM,
        "color" => PALETTE,
        _ => return None,
    })
}

/// A page's tabs; gives the id of the open one.
pub fn tabs(ui: &mut Ui, app: &GridLockApp, panel: Panel, items: &[(&'static str, &str)], acts: &mut Vec<Action>) -> &'static str {
    let cur = app.tab(panel, items[0].0);
    let cur = if items.iter().any(|(id, _)| *id == cur) { cur } else { items[0].0 };
    let segs: Vec<(&'static str, &str, Option<&str>)> = items.iter().map(|(id, l)| (*id, *l, tab_icon(id))).collect();
    if let Some(id) = seg(ui, &segs, cur) {
        acts.push(Action::Tab(panel, id));
    }
    cur
}

/// The last minute of a 0 to 100 number, as a filled shape along the foot of a tile.
pub fn sparkline(p: &egui::Painter, rect: egui::Rect, values: &std::collections::VecDeque<f32>, color: Color32) {
    if values.len() < 2 {
        return;
    }
    let n = (crate::app::HISTORY - 1) as f32;
    let off = (crate::app::HISTORY - values.len()) as f32;
    let pts: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = rect.left() + (off + i as f32) / n * rect.width();
            egui::pos2(x, rect.bottom() - 2.0 - (v.clamp(0.0, 100.0) / 100.0) * (rect.height() - 4.0))
        })
        .collect();
    let mut m = egui::Mesh::default();
    for (i, at) in pts.iter().enumerate() {
        m.colored_vertex(*at, color.gamma_multiply(0.26));
        m.colored_vertex(egui::pos2(at.x, rect.bottom()), color.gamma_multiply(0.04));
        if i > 0 {
            let k = i as u32 * 2;
            m.add_triangle(k - 2, k - 1, k);
            m.add_triangle(k - 1, k, k + 1);
        }
    }
    // the tile's corners are round: the shape stays inside them
    p.with_clip_rect(rect.shrink2(egui::vec2(6.0, 0.0))).add(m);
    p.with_clip_rect(rect.shrink2(egui::vec2(6.0, 0.0))).add(egui::Shape::line(pts, Stroke::new(2.0, color)));
}

/// The first sentence of a description: what a row shows. The rest is a click away.
pub fn first_sentence(text: &str) -> &str {
    let line = text.lines().next().unwrap_or("");
    let end = line.match_indices(". ").map(|(i, _)| i).find(|i| {
        let word = line[..*i].rsplit(' ').next().unwrap_or("");
        !matches!(word, "e.g" | "i.e" | "etc" | "vs") && line[*i + 2..].starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
    });
    end.map_or(line, |i| &line[..=i])
}

// Tweaks
fn state_of(t: &TweakView) -> (String, Color32, bool, Option<String>) {
    // (tag, colour, switch on?, reason under the description)
    match &t.detection {
        Detection::Applied if t.has_snapshot => ("on".into(), GREEN, true, None),
        Detection::Applied => ("already on".into(), TEXT2, true, Some("It was on before GridLock, so there is nothing to undo.".into())),
        Detection::NotApplied { pending, total } if pending < total => (format!("{} of {total} on", total - pending), ORANGE, false, None),
        Detection::NotApplied { .. } => ("off".into(), TEXT3, false, None),
        Detection::Refused { refusal } => refusal_state(refusal),
    }
}

fn refusal_state(r: &Refusal) -> (String, Color32, bool, Option<String>) {
    match r {
        Refusal::Unsupported(r) => ("not on this PC".into(), TEXT3, false, Some(r.clone())),
        Refusal::Conflict(r) => ("managed elsewhere".into(), ORANGE, false, Some(r.clone())),
        Refusal::Unknown(r) => ("can't be read".into(), RED, false, Some(r.clone())),
        Refusal::NotAllowed(r) => ("blocked".into(), RED, false, Some(r.clone())),
    }
}

/// Who it is for and how long it lasts, as sentences for the explanation.
fn terms(tier: Tier, privilege: Privilege, persistence: Persistence, reboot: bool, relog: bool) -> String {
    let mut v = vec![match tier {
        Tier::Safe => "Safe: it can't break anything.",
        Tier::Advanced => "For people who know they want it.",
        Tier::Caution => "It gives something up: read the text first.",
    }];
    v.push(if privilege == Privilege::Admin { "It asks for your password." } else { "It needs no password." });
    v.push(if persistence == Persistence::UntilReboot { "It lasts until the PC restarts." } else { "It stays after a restart." });
    if reboot {
        v.push("It works after a restart.");
    } else if relog {
        v.push("It works after you sign in again.");
    }
    v.join(" ")
}

/// The longer explanation for the thing with this id (a switch, lever,
/// action or setting): what it is in everyday words, who it helps and what
/// to keep in mind. Empty when nothing is written for it.
pub fn more_for(id: &str) -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Some(e) = gridlock_platform::explain::of(id) {
        v.push(("In plain words", e.what.to_string()));
        if !e.good.is_empty() {
            v.push(("Good for", e.good.to_string()));
        }
        if !e.watch.is_empty() {
            v.push(("Keep in mind", e.watch.to_string()));
        }
    }
    v
}

/// How a change is undone, in one or two sentences.
fn undo_text(lever: bool, persistence: Persistence) -> String {
    let mut s = if lever {
        "Press Restore. GridLock saved the value from before your first change and puts exactly that back.".to_string()
    } else {
        "Turn the switch off. GridLock saved what was there before and puts exactly that back.".to_string()
    };
    if persistence == Persistence::UntilReboot {
        s.push_str(" It also goes back by itself when the PC restarts.");
    }
    s
}

fn more_for_tweak(t: &TweakView) -> Vec<(&'static str, String)> {
    let mut v = more_for(&t.id);
    if first_sentence(&t.desc) != t.desc {
        v.push(("In full", t.desc.clone()));
    }
    if let Some(e) = gridlock_platform::evidence::of(&t.id) {
        v.push(("What tests show", format!("{} Source: {}.", e.finding, e.source)));
    }
    v.push(("Good to know", terms(t.tier, t.privilege, t.persistence, t.needs_reboot, t.needs_relog)));
    if !t.changes.is_empty() {
        v.push(("What changes on this PC", t.changes.join("\n")));
    }
    v.push(("To undo", undo_text(false, t.persistence)));
    v
}

pub fn tweak_row(app: &GridLockApp, ui: &mut Ui, t: &TweakView, acts: &mut Vec<Action>) {
    tweak_row_ev(app, ui, t, acts, false);
}

/// A setting's row: its name, one sentence and the switch. With `evidence` it
/// also says how well tests back it. All the rest opens with a click on the
/// text.
pub fn tweak_row_ev(app: &GridLockApp, ui: &mut Ui, t: &TweakView, acts: &mut Vec<Action>, evidence: bool) {
    use gridlock_platform::evidence::Level;
    let (tag_text, tag_color, on, reason) = state_of(t);
    let ev = if evidence { gridlock_platform::evidence::of(&t.id) } else { None };
    let mut desc = first_sentence(&t.desc).to_string();
    if let Some(r) = &reason {
        desc.push('\n');
        desc.push_str(r);
    }
    let helper = app.scan.as_ref().map(|s| s.helper.clone()).unwrap_or(Ok(()));
    let needs_helper = t.privilege == Privilege::Admin && helper.is_err();
    let busy = app.busy.is_some();
    let mut tags = Vec::new();
    if let Some(e) = ev {
        tags.push((e.level.label().to_string(), if e.level == Level::Measured { GREEN } else { TEXT3 }));
    }
    if needs_helper {
        tags.push(("needs admin".to_string(), ORANGE));
    }
    if t.needs_reboot {
        tags.push(("restart".to_string(), TEXT3));
    } else if t.needs_relog {
        tags.push(("sign out".to_string(), TEXT3));
    }
    row_with(ui, RowSpec { name: &t.name, desc: &desc, tags, more: more_for_tweak(t), ..Default::default() }, |ui| {
        let can_toggle = !busy
            && !needs_helper
            && match &t.detection {
                Detection::Applied => t.has_snapshot,
                Detection::NotApplied { .. } => true,
                Detection::Refused { .. } => false,
            };
        let resp = switch(ui, on, can_toggle, &t.name);
        let resp = if needs_helper { resp.on_hover_text(helper.clone().err().unwrap_or_default()) } else { resp };
        if resp.clicked() {
            acts.push(if on { Action::OpenRestore(t.id.clone()) } else { Action::OpenPreview(t.id.clone()) });
        }
        // plain on and off is what the switch says already
        if !matches!(tag_text.as_str(), "on" | "off") {
            tag(ui, &tag_text, tag_color);
        }
    });
}

/// The settings of a page's group, the ones this PC can't use last.
pub fn tweaks_at<'a>(app: &'a GridLockApp, panel: &str, group: &str) -> Vec<&'a TweakView> {
    let Some(s) = &app.scan else { return Vec::new() };
    let mut v: Vec<&TweakView> = s.tweaks.iter().filter(|t| t.shown_in(panel, group)).collect();
    v.sort_by_key(|t| matches!(t.detection, Detection::Refused { refusal: Refusal::Unsupported(_) }));
    v
}

/// One tier of a page as a section: what the tier means, then each of its
/// settings; or that there are none for this system.
#[allow(clippy::too_many_arguments)]
pub fn tier_section(
    app: &GridLockApp,
    ui: &mut Ui,
    title: &str,
    glyph: &str,
    sub: &str,
    panel: &str,
    group: &str,
    acts: &mut Vec<Action>,
) -> usize {
    let list = tweaks_at(app, panel, group);
    let levers = levers_at(app, panel, group);
    let n = list.len() + levers.len();
    section_icon(
        ui,
        Some(glyph),
        title,
        |ui| {
            if n > 0 {
                meta(ui, &format!("{n} setting{}", if n == 1 { "" } else { "s" }));
            }
        },
        |ui| {
            card_sub(ui, sub);
            for t in &list {
                tweak_row(app, ui, t, acts);
            }
            for l in &levers {
                lever_row(app, ui, l, acts);
            }
            if n == 0 && !gridlock_platform::actions::for_this_os().any(|a| a.panel == panel && a.group == group) {
                empty(ui, "There are none of these for this system.");
            }
        },
    );
    ui.add_space(10.0);
    n
}

pub fn tweak_section(app: &GridLockApp, ui: &mut Ui, title: &str, panel: &str, group: &str, acts: &mut Vec<Action>) -> usize {
    let list = tweaks_at(app, panel, group);
    let levers = levers_at(app, panel, group);
    if list.is_empty() && levers.is_empty() {
        return 0;
    }
    let n = list.len() + levers.len();
    section(
        ui,
        title,
        |ui| meta(ui, &format!("{n} setting{}", if n == 1 { "" } else { "s" })),
        |ui| {
            for t in &list {
                tweak_row(app, ui, t, acts);
            }
            for l in &levers {
                lever_row(app, ui, l, acts);
            }
        },
    );
    ui.add_space(10.0);
    list.len() + levers.len()
}

// Levers
pub fn levers_at<'a>(app: &'a GridLockApp, panel: &str, group: &str) -> Vec<&'a LeverView> {
    app.scan.as_ref().map(|s| s.levers.iter().filter(|l| l.shown_in(panel, group)).collect()).unwrap_or_default()
}

pub fn more_for_lever(l: &LeverView) -> Vec<(&'static str, String)> {
    let mut v = more_for(&l.id);
    if first_sentence(&l.desc) != l.desc {
        v.push(("In full", l.desc.clone()));
    }
    v.push(("Good to know", terms(l.tier, l.privilege, l.persistence, l.needs_reboot, false)));
    v.push(("To undo", undo_text(true, l.persistence)));
    v
}

pub fn lever_row(app: &GridLockApp, ui: &mut Ui, l: &LeverView, acts: &mut Vec<Action>) {
    lever_row_with(app, ui, l, None, acts);
}

/// A lever row with an optional leading state icon. Its editor sits under
/// the text (sliders and core pickers don't fit beside it), followed by
/// Preview & apply and, when GridLock holds the original, Restore.
pub fn lever_row_with(app: &GridLockApp, ui: &mut Ui, l: &LeverView, icon: Option<(&str, Color32)>, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let mut desc = first_sentence(&l.desc).to_string();
    if let Err(r) = &l.domain {
        let (_, _, _, why) = refusal_state(r);
        desc.push('\n');
        desc.push_str(&why.unwrap_or_default());
    }
    let mut tags = Vec::new();
    if l.needs_reboot {
        tags.push(("restart".to_string(), TEXT3));
    }
    if let Err(r) = &l.domain {
        let (t, c, _, _) = refusal_state(r);
        tags.push((t, c));
        row_with(ui, RowSpec { icon, name: &l.name, desc: &desc, tags, tip: "", more: more_for_lever(l) }, |_| {});
        return;
    }
    row_stacked(ui, RowSpec { icon, name: &l.name, desc: &desc, tags, tip: "", more: more_for_lever(l) }, |ui| {
        if let Ok(d) = &l.domain {
            let arg = lever_editor(app, ui, &l.id, d, acts);
            if let Some(a) = arg
                && ghost_button(ui, "Preview & apply", !busy).clicked()
            {
                acts.push(Action::PreviewLever(l.id.clone(), a));
            }
        }
        if l.has_snapshot && ghost_button(ui, "Restore", !busy).clicked() {
            acts.push(Action::OpenRestore(l.id.clone()));
        }
    });
}

/// An editor for one domain, bound to `drafts[id]`; returns the argument to apply.
pub fn lever_editor(app: &GridLockApp, ui: &mut Ui, id: &str, d: &Domain, acts: &mut Vec<Action>) -> Option<String> {
    match d {
        Domain::Range { min, max, step, unit, current, default } => {
            let mut v: i64 = app.draft(id).and_then(|s| s.parse().ok()).or(*current).or(*default).unwrap_or(*min);
            let before = v;
            slider(ui, &mut v, *min, *max, *step, 220.0, id);
            ui.label(RichText::new(format!("{v} {unit}")).font(mono(12.0)).color(TEXT));
            if v != before || app.draft(id).is_none() {
                acts.push(set_draft(id, v.to_string()));
            }
            Some(v.to_string())
        }
        Domain::Choice { options, current } => {
            let cur = app.draft(id).map(str::to_string).or(current.clone()).unwrap_or_default();
            let mut pick = cur.clone();
            egui::ComboBox::from_id_salt(("choice", id)).selected_text(&pick).show_ui(ui, |ui| {
                for o in options {
                    ui.selectable_value(&mut pick, o.clone(), o);
                }
            });
            if pick != cur || app.draft(id).is_none() {
                acts.push(set_draft(id, pick.clone()));
            }
            (!pick.is_empty()).then_some(pick)
        }
        Domain::CpuSet { cpus, current } => {
            let cur = app.draft(id).map(str::to_string).unwrap_or_else(|| current.clone());
            let mut on: Vec<bool> = (0..*cpus).map(|_| false).collect();
            if let Ok(list) = gridlock_core::lever::parse_cpu_list(&cur, *cpus) {
                for c in list {
                    on[c as usize] = true;
                }
            }
            let before = on.clone();
            ui.label(RichText::new("Cores").size(13.5).color(TEXT3));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (i, b) in on.iter_mut().enumerate() {
                    if chip(ui, &i.to_string(), *b, true).clicked() {
                        *b = !*b;
                    }
                }
            });
            let chosen: Vec<u32> = on.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| i as u32).collect();
            if on != before || app.draft(id).is_none() {
                acts.push(set_draft(id, gridlock_core::lever::format_cpu_list(&chosen)));
            }
            (!chosen.is_empty()).then(|| gridlock_core::lever::format_cpu_list(&chosen))
        }
    }
}

/// An action that stores a UI draft value (no side effect on the system).
pub fn set_draft(key: &str, v: String) -> Action {
    Action::Draft(key.to_string(), v)
}

// File picker
/// File-type filters for the file dialog: (label, extensions). Empty = all.
pub type PickFilters = &'static [(&'static str, &'static [&'static str])];

/// "Browse…": the system's file dialog (Explorer's on Windows, the desktop
/// portal's on Linux) on a worker thread, so the window keeps drawing. The
/// chosen path comes back through `take_pick` with the same key.
pub fn pick_file(key: &str, title: &'static str, filters: PickFilters) -> Action {
    Action::Load(
        format!("pick:{key}"),
        Box::new(move |_| {
            let mut d = rfd::FileDialog::new().set_title(title);
            for (name, ext) in filters {
                d = d.add_filter(*name, ext);
            }
            d.pick_file().map_or(Value::Null, |f| serde_json::json!({ "path": f.to_string_lossy() }))
        }),
    )
}

/// Whether the dialog for `key` is still open.
pub fn picking(app: &GridLockApp, key: &str) -> bool {
    app.loading(&format!("pick:{key}"))
}

/// The path the last `pick_file(key)` returned, handed out once.
pub fn take_pick(app: &mut GridLockApp, key: &str) -> Option<String> {
    let k = format!("pick:{key}");
    if app.loading(&k) {
        return None;
    }
    app.data.remove(&k).and_then(|v| v["path"].as_str().map(str::to_string))
}

// Actions
/// Rows for every action placed at (panel, group) on this OS.
pub fn action_rows(app: &GridLockApp, ui: &mut Ui, panel: &str, group: &str, acts: &mut Vec<Action>) -> usize {
    let specs: Vec<_> = gridlock_platform::actions::for_this_os().filter(|a| a.panel == panel && a.group == group).collect();
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    let busy = app.busy.is_some();
    for a in &specs {
        let mut desc = a.desc.to_string();
        if let Some(r) = app.data.get(&format!("result:{}", a.id)) {
            let out = s(&r["detail"]["output"]);
            desc.push_str(&format!("\n→ {}", s(&r["message"])));
            if !out.is_empty() {
                desc.push_str(&format!(
                    "\n{}",
                    out.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
                ));
            }
        }
        row_with(ui, RowSpec { name: a.label, desc: &desc, more: more_for(a.id), ..Default::default() }, |ui| {
            let enabled = !busy && (!a.admin || helper_ok);
            if a.takes_arg {
                let key = format!("arg:{}", a.id);
                let opts: Vec<(&str, &str)> =
                    gridlock_platform::actions::CURATED_ARGS.iter().filter(|(i, _, _)| *i == a.id).map(|(_, v, l)| (*v, *l)).collect();
                let cur = app.draft(&key).map(str::to_string).or_else(|| opts.first().map(|o| o.0.to_string())).unwrap_or_default();
                if ink_button(ui, "Run", enabled && !cur.is_empty()).clicked() {
                    acts.push(Action::AskAction(a.id.to_string(), Some(cur.clone())));
                }
                let mut pick = cur.clone();
                let label = opts.iter().find(|o| o.0 == cur).map(|o| o.1).unwrap_or(&cur);
                egui::ComboBox::from_id_salt(("arg", a.id)).selected_text(label).show_ui(ui, |ui| {
                    for (v, l) in &opts {
                        ui.selectable_value(&mut pick, v.to_string(), *l);
                    }
                });
                if pick != cur {
                    acts.push(set_draft(&key, pick));
                }
            } else if ghost_button(ui, "Run", enabled).clicked() {
                acts.push(Action::AskAction(a.id.to_string(), None));
            }
            if a.admin {
                tag(ui, "admin", TEXT3);
            }
        });
    }
    specs.len()
}

pub fn action_section(app: &GridLockApp, ui: &mut Ui, title: &str, panel: &str, group: &str, acts: &mut Vec<Action>) {
    if gridlock_platform::actions::for_this_os().any(|a| a.panel == panel && a.group == group) {
        section(
            ui,
            title,
            |_| {},
            |ui| {
                action_rows(app, ui, panel, group, acts);
            },
        );
        ui.add_space(10.0);
    }
}

// Findings (Fix problems / health checks)
pub fn finding_rows(ui: &mut Ui, findings: &[Value], acts: &mut Vec<Action>, busy: bool) {
    for f in findings {
        let sev = s(&f["severity"]);
        let glyph = match sev.as_str() {
            "ok" => crate::icons::CIRCLE_CHECK,
            "warn" => crate::icons::TRIANGLE_ALERT,
            "danger" => crate::icons::OCTAGON_ALERT,
            _ => crate::icons::INFO,
        };
        let tone = if matches!(sev.as_str(), "ok" | "warn" | "danger") { severity_color(&sev) } else { TEXT3 };
        row_icon(ui, glyph, tone, &s(&f["title"]), &s(&f["detail"]), |ui| {
            let fix = &f["fix"];
            match s(&fix["kind"]).as_str() {
                "action" => {
                    if ghost_button(ui, &s(&fix["label"]), !busy).clicked() {
                        acts.push(Action::AskAction(s(&fix["action"]), None));
                    }
                }
                "page" => {
                    if ghost_button(ui, &s(&fix["label"]), true).clicked() {
                        acts.push(Action::RunAction("win.open-page".into(), Some(s(&fix["page"]))));
                    }
                }
                "tab" if ghost_button(ui, &s(&fix["label"]), true).clicked() => {
                    let tab: &'static str = match s(&fix["tab"]).as_str() {
                        "drivers" => "drivers",
                        "repair" => "repair",
                        _ => "diagnose",
                    };
                    acts.push(Action::Tab(Panel::Troubleshoot, tab));
                }
                _ => {}
            }
            tag(ui, if sev.is_empty() { "info" } else { &sev }, severity_color(&sev));
        });
    }
}
