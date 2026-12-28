//! Before/after FPS proof (legacy `ProofRun.tsx`): capture a baseline with
//! the game running, apply the lever, capture again in the same spot, and
//! keep the verdict GridLock derives from the frame data. Windows captures
//! with PresentMon; Linux reads MangoHud's logs. Shown on FPS Boost, MSI
//! Mode, Overclock and NVIDIA, each with its own saved measurements.

use super::*;
use crate::app::{Action, GridLockApp};
use gridlock_platform::proofrun;
use serde_json::json;
use std::time::Duration;

fn verdict(v: &str) -> (&'static str, Color32) {
    match v {
        "improved" => ("Measured gain", GREEN),
        "regressed" => ("Regression", RED),
        "mixed" => ("Mixed", ORANGE),
        "inconclusive" => ("Inconclusive", TEXT3),
        _ => ("No change", TEXT3),
    }
}

fn bound(b: &str) -> &str {
    match b {
        "gpu" => "GPU-bound (GPU busy ≥95%)",
        "capped" => "frame-capped by VSync — gains won't show",
        "cpu_or_limit" => "GPU not saturated: CPU, a frame limiter or another wait",
        "unknown" => "GPU load not reported",
        "cpu" => "GPU not saturated",
        other => other,
    }
}

/// The state of one before/after measurement.
struct Capture<'a> {
    lever: &'a str,
    label: &'a str,
    phase: &'a str,
    proc_: &'a str,
    secs_raw: &'a str,
    secs: u32,
    base_key: &'a str,
    after_key: &'a str,
    base: &'a Value,
    after: &'a Value,
}

pub fn section(app: &mut GridLockApp, ui: &mut Ui, lever: &str, label: &str, acts: &mut Vec<Action>) {
    let Some(avail) = app.want("proofrun.avail", acts).cloned() else { return };
    let available = avail["available"].as_bool().unwrap_or(false);
    // Windows hides the card without PresentMon (no proof = no dead control);
    // Linux explains how to set MangoHud up.
    if !available && cfg!(windows) {
        return;
    }
    let k = |s: &str| format!("pr.{lever}.{s}");
    let base_key = format!("result:pr.{lever}.base");
    let after_key = format!("result:pr.{lever}.after");
    let phase = app.draft(&k("phase")).unwrap_or("").to_string();
    // Reconcile the phase with finished captures.
    if phase == "base" && !app.loading(&base_key) && app.data.contains_key(&base_key) {
        let ok = app.data[&base_key]["ok"].as_bool().unwrap_or(false);
        acts.push(set_draft(&k("phase"), if ok { "ready".into() } else { String::new() }));
    }
    if phase == "after" && !app.loading(&after_key) && app.data.contains_key(&after_key) {
        acts.push(set_draft(&k("phase"), String::new()));
        acts.push(Action::Refresh("proofrun.reports".into()));
    }
    let busy = matches!(phase.as_str(), "base" | "after");
    if busy {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    let reports: Vec<Value> = app
        .want("proofrun.reports", acts)
        .and_then(|v| v["reports"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r["lever"] == lever)
        .collect();
    let proc_ = app.draft(&k("proc")).unwrap_or("").to_string();
    let secs_raw = app.draft(&k("secs")).unwrap_or("60").to_string();
    let secs: u32 = secs_raw.trim().parse::<u32>().unwrap_or(60).clamp(5, 600);
    let base = app.data.get(&base_key).cloned().unwrap_or(Value::Null);
    let after = app.data.get(&after_key).cloned().unwrap_or(Value::Null);

    let capture = Capture {
        lever,
        label,
        phase: &phase,
        proc_: &proc_,
        secs_raw: &secs_raw,
        secs,
        base_key: &base_key,
        after_key: &after_key,
        base: &base,
        after: &after,
    };
    section_frame(ui, avail["tool"].as_str().unwrap_or(proofrun::TOOL), |ui| {
        ui.label(
            RichText::new(if cfg!(windows) {
                "Measure it instead of trusting it. Capture a baseline with your game running, apply the lever, then capture again in the same spot. GridLock reads only that game's frames, splits each capture into 5-second windows, and calls it a gain only when the change is larger than the run's own ups and downs. One before/after pair is still one sample: repeat it to be sure. FPS and frame pacing are not input lag, and a VSync or frame-rate cap hides any gain."
            } else {
                "Measure it instead of trusting it. Start the game with MangoHud, click Capture, then press MangoHud's log key in the game (Shift+F2 by default) and again after the set time. Apply the lever and repeat in the same spot. GridLock reads only that program's log, splits each capture into 5-second windows, and calls it a gain only when the change is larger than the run's own ups and downs. One before/after pair is still one sample: repeat it to be sure. FPS and frame pacing are not input lag, and a VSync or frame-rate cap hides any gain."
            })
            .size(12.0)
            .color(TEXT3),
        );
        ui.add_space(6.0);
        if !available {
            callout(ui, ORANGE, avail["why"].as_str().unwrap_or("Captures aren't available on this PC."));
            return;
        }
        if let Some(f) = avail["folder"].as_str() {
            ui.label(RichText::new(format!("MangoHud logs: {f}")).size(11.0).color(TEXT4));
        }
        capture_row(ui, &capture, acts);
        capture_status(ui, &capture);
        saved_reports(ui, &reports, busy, acts);
    });
    ui.add_space(10.0);
}

fn capture_row(ui: &mut Ui, c: &Capture, acts: &mut Vec<Action>) {
    let Capture { lever, label, phase, proc_, secs_raw, secs, base_key, after_key, base, .. } = *c;
    let k = |s: &str| format!("pr.{lever}.{s}");
    let busy = matches!(phase, "base" | "after");
    let locked = busy || phase == "ready";
    let proc_ok = proofrun::valid_process(proc_);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(if cfg!(windows) { "Game exe" } else { "Program" }).size(12.0).color(TEXT2));
        let mut p = proc_.to_string();
        ui.add_enabled(
            !locked,
            egui::TextEdit::singleline(&mut p)
                .hint_text(if cfg!(windows) { "game.exe (required)" } else { "cs2, or game.exe for Proton" })
                .desired_width(200.0)
                .char_limit(64),
        );
        if p != proc_ {
            acts.push(set_draft(&k("proc"), p));
        }
        ui.label(RichText::new("Seconds").size(12.0).color(TEXT2));
        let mut s = secs_raw.to_string();
        ui.add_enabled(!locked, egui::TextEdit::singleline(&mut s).desired_width(48.0).char_limit(3));
        if s != secs_raw {
            acts.push(set_draft(&k("secs"), s.chars().filter(|c| c.is_ascii_digit()).collect()));
        }
        ui.add_space(8.0);
        let lv = lever.to_string();
        let lb = label.to_string();
        let pr = proc_.trim().to_string();
        if phase == "ready" || phase == "after" {
            if ghost_button(ui, "Cancel", !busy).clicked() {
                acts.push(set_draft(&k("phase"), String::new()));
            }
            let text = if phase == "after" { format!("Capturing {secs}s…") } else { "2. Capture after".into() };
            if ink_button(ui, &text, !busy).clicked() {
                let base_id = base["run"]["id"].as_str().unwrap_or("").to_string();
                acts.push(set_draft(&k("phase"), "after".into()));
                acts.push(Action::Load(
                    after_key.to_string(),
                    Box::new(move |p| {
                        let a = proofrun::capture(p, secs, &pr, "after");
                        let Some(after_id) = a["run"]["id"].as_str().map(str::to_string) else { return a };
                        let mut r = proofrun::finalize(p, &lv, &lb, &base_id, &after_id);
                        if let Some(rep) = r.get("report").cloned() {
                            let v = rep["verdict"].as_str().unwrap_or("");
                            r["audit"] =
                                json!({ "text": format!("{lb}: {}", rep["summary"].as_str().unwrap_or("")), "ok": v != "regressed" });
                        }
                        r
                    }),
                ));
            }
        } else {
            let text = if phase == "base" { format!("Capturing {secs}s…") } else { "1. Capture baseline".into() };
            let b = ink_button(ui, &text, !busy && proc_ok);
            let b = if proc_ok {
                b
            } else {
                b.on_hover_text(if cfg!(windows) { "Enter the game exe first" } else { "Enter the program name first" })
            };
            if b.clicked() {
                acts.push(set_draft(&k("phase"), "base".into()));
                acts.push(Action::Load(base_key.to_string(), Box::new(move |p| proofrun::capture(p, secs, &pr, "baseline"))));
            }
        }
    });
}

/// What to do next, and why a capture failed.
fn capture_status(ui: &mut Ui, c: &Capture) {
    let Capture { label, phase, proc_, secs, base, after, .. } = *c;
    if phase == "base" && !cfg!(windows) {
        ui.label(
            RichText::new(format!(
                "Waiting for a MangoHud log from {}: press the log key in the game now, and again after {secs} seconds.",
                proc_.trim()
            ))
            .size(12.0)
            .color(accent()),
        );
    }
    if phase == "ready" && base["ok"].as_bool().unwrap_or(false) {
        let st = &base["run"]["stats"];
        callout(
            ui,
            accent(),
            &format!(
                "Baseline captured: {:.0} fps avg · {:.0} fps 1% low · {}. Apply {label} now, then click Capture after in the same place in the game.",
                st["avg_fps"].as_f64().unwrap_or(0.0),
                st["p1_low_fps"].as_f64().unwrap_or(0.0),
                bound(st["bound"].as_str().unwrap_or("unknown"))
            ),
        );
    }
    if phase.is_empty() {
        for v in [&base, &after] {
            if v["ok"] == false
                && let Some(e) = v["error"].as_str()
            {
                callout(ui, ORANGE, e);
            }
        }
    }
}

fn saved_reports(ui: &mut Ui, reports: &[Value], busy: bool, acts: &mut Vec<Action>) {
    if !reports.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Saved measurements").strong().color(TEXT));
        for r in reports {
            let (vl, vc) = verdict(r["verdict"].as_str().unwrap_or(""));
            let id = r["id"].as_str().unwrap_or("").to_string();
            let name = r["process"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("all processes (older measurement, other apps mixed in)")
                .to_string();
            row(ui, &name, r["summary"].as_str().unwrap_or(""), |ui| {
                if ghost_button(ui, "Delete", !busy).on_hover_text("Delete this measurement").clicked() {
                    acts.push(Action::Load(
                        "proofrun.reports".into(),
                        Box::new(move |p| {
                            let _ = proofrun::delete_report(p, &id);
                            proofrun::list_reports(p)
                        }),
                    ));
                }
                tag(ui, vl, vc);
            });
        }
    }
}

fn section_frame(ui: &mut Ui, tool: &str, body: impl FnOnce(&mut Ui)) {
    crate::widgets::section(
        ui,
        "Before / after FPS proof",
        |ui| {
            meta(ui, tool);
        },
        |ui| {
            pad(ui, |ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
        },
    );
}
