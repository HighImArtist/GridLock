//! Connection: a
//! bufferbloat test (idle → download under load → upload under load, latency
//! probed every 100 ms) against Cloudflare's public speed-test endpoints,
//! graded on the latency ADDED under load; the connection it ran on; the last
//! ten results; reversible switches sized only from a valid, recent run on
//! the connection in use now; the game-server A/B test; router guidance.
//! The evidence rules live in `gridlock_platform::latency::model`.

use super::*;
use crate::app::{Action, GridLockApp};
use eframe::egui::{Frame, Margin, Pos2, Rect, Sense};
use gridlock_platform::latency::{self, abtest, gamedetect, gamepath, model, model::Control, saved};
use std::time::Duration;

const PHASES: &[(&str, &str, u64)] =
    &[("idle", "Idle", 5), ("download", "Download", 12), ("cooldown", "Cooldown", 2), ("upload", "Upload", 12)];
const TOTAL_SECS: u64 = 31;

fn sub(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.5).color(TEXT3));
}

fn bullets(ui: &mut Ui, tone: Color32, title: &str, items: &[String]) {
    Frame::new()
        .fill(BG4)
        .stroke(Stroke::new(1.0, tone.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                dot(ui, tone);
                ui.label(RichText::new(title).strong().color(TEXT));
            });
            for i in items {
                ui.label(RichText::new(format!("• {i}")).size(13.5).color(TEXT2));
            }
        });
    ui.add_space(6.0);
}

/// A name and its value, in a line of them.
fn spec(ui: &mut Ui, k: &str, v: Option<String>) {
    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
    ui.label(RichText::new(k).size(13.5).color(TEXT3));
    ui.label(RichText::new(v.filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".into())).font(medium(13.5)).color(TEXT));
    ui.add_space(14.0);
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite())
}

fn ms(v: &Value) -> String {
    model::fmt_opt(f(v))
}

/// "≥12 ms" when the figure rests on lost probes.
fn bound(v: &Value, at_least: bool) -> String {
    f(v).map(|x| format!("{}{} ms", if at_least { "≥" } else { "" }, model::fmt(x))).unwrap_or_else(|| "—".into())
}

fn grade_tone(verdict: Option<&str>, grade: &str) -> Color32 {
    if !matches!(verdict, Some("delay" | "low_at_load")) {
        return TEXT3;
    }
    match grade {
        "A+" | "A" => GREEN,
        "B" | "C" => ORANGE,
        "D" | "F" => RED,
        _ => TEXT3,
    }
}

fn medium_label(m: &str) -> &'static str {
    match m {
        "wifi" => "Wi-Fi",
        "ethernet" => "Ethernet",
        "tunnel" => "VPN / tunnel",
        _ => "Other",
    }
}

pub fn show(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "Connection",
        if cfg!(windows) {
            "Measures bufferbloat, the delay your connection adds when it's busy, and suggests changes to try. When a home connection has it, the queue is usually at the router/modem or ISP, not in Windows."
        } else {
            "Finds out if your lag comes from your own connection, and what you can do about it."
        },
    );
    app.banners(ui);
    let det = app.want("latency.detect", acts).cloned().unwrap_or(Value::Null);
    let detecting = app.loading("latency.detect");
    let Some(store) = app.want("result:latency", acts).cloned() else {
        loading(ui, "Reading saved results");
        return;
    };
    let gp = app.want("result:gamepath", acts).cloned().unwrap_or(Value::Null);
    let lat_busy = app.loading("result:latency") && app.draft("lat.run") == Some("1");
    let gp_busy = app.loading("result:gamepath") && app.draft("gp.run") == Some("1");
    let gp_detecting = app.loading("result:gamedetect");
    if lat_busy || gp_busy || gp_detecting || detecting {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    let last = store["last"].clone();
    let hist: Vec<Value> = store["history"].as_array().cloned().unwrap_or_default();
    let (verdict, doubts) = model::shown_verdict(&last, &hist);
    let ident = model::connection_identity(&det, &last);

    connection_card(ui, &det, detecting, &last, &ident, acts);
    ui.add_space(10.0);
    test_card(app, ui, &store, &last, verdict, &doubts, lat_busy, gp_busy, acts);
    ui.add_space(10.0);
    if !hist.is_empty() {
        history_card(ui, &hist, acts);
        ui.add_space(10.0);
    }
    suggestions_card(app, ui, &det, &last, ident.medium.as_deref(), verdict, acts);
    ui.add_space(10.0);
    gamepath_card(app, ui, &gp, gp_busy, lat_busy, gp_detecting, acts);
    ui.add_space(10.0);
    let show_router = model::is_graded(verdict) && verdict == Some("delay") && last["bottleneck"] != "lan";
    router_card(ui, show_router, &last, &det);
    ui.add_space(10.0);
    myths_card(ui);
}

// Connection
fn connection_card(ui: &mut Ui, det: &Value, detecting: bool, last: &Value, id: &model::Identity, acts: &mut Vec<Action>) {
    section(
        ui,
        "Connection",
        |ui| {
            if ghost_button(ui, if detecting { "Detecting…" } else { "Refresh" }, !detecting).clicked() {
                acts.push(Action::Refresh("latency.detect".into()));
            }
        },
        |ui| {
            pad(ui, |ui| {
                if !det["ok"].as_bool().unwrap_or(false) {
                    sub(
                        ui,
                        if detecting { "Reading adapter, Wi-Fi link and background traffic…" } else { "Connection details unavailable." },
                    );
                    return;
                }
                let w = &id.wifi;
                let bg = f(&det["rx_bps"]).map(|rx| (rx + f(&det["tx_bps"]).unwrap_or(0.0)) / 1e6);
                ui.horizontal_wrapped(|ui| {
                    spec(ui, "Adapter", id.adapter.clone());
                    spec(
                        ui,
                        "Type",
                        id.medium
                            .as_deref()
                            .map(|m| format!("{}{}", medium_label(m), if id.source == Some("test") { " (last test)" } else { "" })),
                    );
                    spec(ui, "Link", det["adapter"]["link"].as_str().map(str::to_string));
                    if id.medium.as_deref() == Some("wifi") {
                        spec(ui, "Band", w["band"].as_str().map(str::to_string));
                        spec(ui, "Channel", w["channel"].as_u64().map(|c| c.to_string()));
                        spec(ui, "Standard", w["radio_type"].as_str().map(str::to_string));
                        spec(ui, "Signal", w["signal_pct"].as_u64().map(|s| format!("{s}%")));
                        spec(ui, "Rate", f(&w["rx_mbps"]).map(|rx| format!("{} / {} Mbps", model::fmt(rx), ms(&w["tx_mbps"]))));
                    }
                    spec(ui, "Gateway", det["gateway"].as_str().map(str::to_string));
                    spec(ui, "Traffic now", bg.map(|b| format!("{} Mbps", model::fmt(b))));
                    spec(ui, "Cloudflare edge", last["colo"].as_str().map(str::to_string));
                    if !cfg!(windows) {
                        spec(ui, "Queue", det["qdisc"].as_str().map(str::to_string));
                    }
                });
                if id.medium.is_none() {
                    sub(
                        ui,
                        "The system didn't report which adapter carries internet traffic, so the connection type is unknown and no Wi-Fi or Ethernet advice is given.",
                    );
                }
                if id.other_wifi {
                    sub(
                        ui,
                        &format!(
                            "Wi-Fi is also connected on this PC, but internet traffic is routed over {}, so the Wi-Fi link isn't shown or advised on.",
                            id.adapter.as_deref().unwrap_or("another adapter")
                        ),
                    );
                }
                if let Some(t) = &id.tested_elsewhere {
                    sub(ui, &format!("The last test ran over {t}, not the adapter routing traffic now."));
                }
                if det["wifi_blocked_by_location"].as_bool().unwrap_or(false) {
                    sub(ui, "Wi-Fi details need the Windows Location permission (Settings → Privacy & security → Location) on this build.");
                }
            });
        },
    );
}

// Latency under load
#[allow(clippy::too_many_arguments)]
fn test_card(
    app: &GridLockApp,
    ui: &mut Ui,
    store: &Value,
    last: &Value,
    verdict: Option<&str>,
    doubts: &[String],
    running: bool,
    gp_busy: bool,
    acts: &mut Vec<Action>,
) {
    let confirm = app.draft("lat.confirm") == Some("1");
    let mut head: Vec<Action> = Vec::new();
    section(
        ui,
        "Latency under load",
        |ui| {
            if running {
                if ghost_button(ui, "Cancel", true).clicked() {
                    let _ = latency::cancel();
                }
            } else {
                let b = ink_button(ui, if last.is_null() { "Start test" } else { "Run again" }, !gp_busy && !confirm);
                let b = if gp_busy { b.on_hover_text("An A/B round is running") } else { b };
                if b.clicked() {
                    head.push(set_draft("lat.confirm", "1".into()));
                }
            }
            meta(ui, "uses Cloudflare's public speed-test servers");
        },
        |ui| {
            pad(ui, |ui| {
                sub(
                    ui,
                    "About 30 seconds of downloading and uploading at full speed, to see how much slower your connection answers when it is busy. That extra delay is what you feel as lag.",
                );
                let how = egui::CollapsingHeader::new(RichText::new("How it measures").size(13.5).color(TEXT2));
                how.id_salt("lat-how").show(ui, |ui| sub(
                    ui,
                    &format!(
                        "Idle 5 s, then 6 parallel downloads for 12 s, a 2 s pause, then 4 parallel uploads for 12 s. Every 100 ms GridLock times a TCP connect to the Cloudflare edge (not your game server) and pings your router. The timing is taken in {} user space, so a busy PC can add delay of its own. Grade = median latency added under load, worse direction, on Waveform's thresholds (A+ <5 ms, A <30, B <60, C <200, D <400, F ≥400), with the same scale on the 90th percentile beside it. Same thresholds, different method: it isn't interchangeable with Waveform's or Cloudflare's own test. A low result only covers the speed GridLock reached, which may be below your line's capacity. Nothing is uploaded except filler data; no results are sent anywhere.",
                        if cfg!(windows) { "Windows" } else { "Linux" }
                    ),
                ));
                ui.add_space(6.0);
                if confirm && !running {
                    callout(
                        ui,
                        ORANGE,
                        &format!(
                            "Run the latency test? About {TOTAL_SECS} seconds. GridLock loads your connection through Cloudflare's public speed-test servers (speed.cloudflare.com), first downloading, then uploading, while measuring latency. On a fast line this can use up to about 1.5 GB down and 0.75 GB up; on a 100 Mbps line roughly 150 MB. Pause games, calls and big downloads first for a clean result."
                        ),
                    );
                    ui.horizontal(|ui| {
                        if ink_button(ui, "Start test", !gp_busy).clicked() {
                            acts.push(set_draft("lat.confirm", String::new()));
                            acts.push(set_draft("lat.run", "1".into()));
                            acts.push(Action::Load("result:latency".into(), Box::new(saved::run_and_record)));
                        }
                        if ghost_button(ui, "Not now", true).clicked() {
                            acts.push(set_draft("lat.confirm", String::new()));
                        }
                    });
                    ui.add_space(6.0);
                }
                if running {
                    live_progress(ui, latency::progress());
                } else if let Some(e) = store["error"].as_str() {
                    callout(ui, ORANGE, e);
                }
                if !running && last.is_object() {
                    result_view(ui, last, verdict, doubts);
                } else if !running && store["error"].is_null() {
                    sub(ui, "No test yet. Results are kept on this PC so you can compare before and after a router change.");
                }
            });
        },
    );
    acts.extend(head);
}

fn live_progress(ui: &mut Ui, p: Option<Value>) {
    let p = p.unwrap_or(Value::Null);
    let phase = p["phase"].as_str().unwrap_or("");
    ui.horizontal(|ui| {
        for (id, label, secs) in PHASES {
            tag(ui, &format!("{label} {secs}s"), if *id == phase { accent() } else { TEXT4 });
        }
    });
    let elapsed = p["elapsed_ms"].as_f64().unwrap_or(0.0) / 1000.0;
    ui.add(egui::ProgressBar::new((elapsed / TOTAL_SECS as f64).min(1.0) as f32).desired_height(6.0));
    ui.horizontal_wrapped(|ui| {
        let label = PHASES.iter().find(|x| x.0 == phase).map(|x| x.1).unwrap_or(if p.is_null() { "Starting" } else { phase });
        let t = if p.is_null() {
            String::new()
        } else {
            format!("{}/{} s", p["phase_ms"].as_u64().unwrap_or(0) / 1000, (p["phase_total_ms"].as_f64().unwrap_or(0.0) / 1000.0).round())
        };
        ui.label(RichText::new(format!("{label} {t}")).size(13.5).color(TEXT2));
        ui.label(RichText::new(format!("Internet {} ms", ms(&p["rtt_ms"]))).size(13.5).color(TEXT2));
        ui.label(RichText::new(format!("Router {} ms", ms(&p["gw_ms"]))).size(13.5).color(TEXT2));
        if f(&p["mbps"]).is_some() {
            ui.label(RichText::new(format!("Throughput (GridLock's streams) {} Mbps", ms(&p["mbps"]))).size(13.5).color(TEXT2));
        }
    });
}

const WHERE: &[(&str, &str)] = &[
    (
        "router",
        "Most likely past your router: the router answered ping about as fast as at idle while the internet probe slowed, so the queue was probably in the router/modem uplink or the ISP. SQM on the router targets that queue.",
    ),
    ("lan", "Most likely your Wi-Fi/LAN link: the router itself got clearly slower to answer under load."),
    ("both", "Likely both: the router got slower to answer under load, and the internet path added clearly more on top."),
    ("unknown", "Can't tell where the delay builds up from this run."),
];

fn result_view(ui: &mut Ui, r: &Value, verdict: Option<&str>, doubts: &[String]) {
    let legacy = verdict == Some("legacy");
    let graded = model::is_graded(verdict);
    headline(ui, r, verdict, graded);
    if verdict == Some("incomplete") {
        let mut why: Vec<String> = r["incomplete_reasons"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        if why.is_empty() {
            why.push("Latency under load couldn't be measured in both directions.".into());
        }
        bullets(ui, ORANGE, "Why there's no grade", &why);
    }
    if graded && !doubts.is_empty() {
        let delay = verdict == Some("delay");
        bullets(
            ui,
            if delay { TEXT3 } else { ORANGE },
            if delay { "Caveats (they don't undo the delay that was measured)" } else { "Why the load may not have filled the line" },
            doubts,
        );
    }
    let bn = r["bottleneck"].as_str().unwrap_or("unknown");
    if graded && verdict == Some("delay") && bn != "none" {
        let text = WHERE.iter().find(|w| w.0 == bn).map(|w| w.1).unwrap_or(WHERE[3].1);
        let mut s = text.to_string();
        if let Some(g) = f(&r["gw_added_ms"]) {
            s.push_str(&format!(
                " Router ping rose +{} ms{}.",
                model::fmt(g),
                r["bottleneck_dir"].as_str().map(|d| format!(" during {d}")).unwrap_or_default()
            ));
        }
        if bn == "unknown"
            && let Some(n) = r["bottleneck_note"].as_str()
        {
            s.push(' ');
            s.push_str(n);
        }
        s.push(' ');
        s.push_str(model::WHERE_CAVEAT);
        ui.horizontal_wrapped(|ui| {
            tag(ui, "where the delay likely is", if bn == "unknown" { TEXT3 } else { ORANGE });
            ui.label(RichText::new(s).size(13.5).color(TEXT2));
        });
        ui.add_space(6.0);
    }
    phase_table(ui, r, legacy);
    sub(
        ui,
        "Median, 90th % and max include probes that got no answer within 1 s as \"at least 1 s\" (marked ≥); jitter uses answered probes only. About 100 probes per load phase support a median and a 90th percentile, not a 99th.",
    );
    ui.add_space(6.0);
    timeline(ui, r);
    let mut notes: Vec<String> = Vec::new();
    if !legacy {
        for d in ["down_load", "up_load"] {
            notes.extend(r[d]["notes"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)));
        }
    }
    notes.extend(r["warnings"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)));
    for n in &notes {
        callout(ui, ORANGE, n);
        ui.add_space(4.0);
    }
    sub(
        ui,
        "This measures TCP connection time to a Cloudflare edge while GridLock loads your line. It does not measure your game server's ping, game packet delivery, server tick, frame times or input lag.",
    );
}

fn headline(ui: &mut Ui, r: &Value, verdict: Option<&str>, graded: bool) {
    let grade = r["grade"].as_str().unwrap_or("—");
    let g90 = r["grade_p90"].as_str().unwrap_or("—");
    ui.horizontal_top(|ui| {
        // Fixed-width grade boxes, so the sentence beside them keeps the rest of the row.
        let big = |ui: &mut Ui, g: &str, small: &str, tone: Color32, worse: bool| {
            ui.allocate_ui_with_layout(egui::vec2(92.0, 96.0), Layout::top_down(Align::Min), |ui| {
                Frame::new().fill(BG4).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(8, 8)).show(ui, |ui| {
                    ui.set_width(76.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(g).size(30.0).strong().color(tone));
                        if worse {
                            ui.label(RichText::new("or worse").size(12.0).color(tone));
                        }
                        ui.label(RichText::new(small).size(12.5).color(TEXT3));
                    });
                });
            });
        };
        if graded {
            let label = match verdict {
                Some("provisional") => "provisional",
                Some("low_at_load") => "at speed reached",
                _ => "median",
            };
            big(ui, grade, label, grade_tone(verdict, grade), r["grade_is_bound"].as_bool().unwrap_or(false));
            big(ui, g90, "p90", grade_tone(verdict, g90), r["grade_p90_is_bound"].as_bool().unwrap_or(false));
        } else if verdict == Some("legacy") {
            big(ui, grade, "old rules", TEXT3, false);
        } else {
            big(ui, "—", "no grade", TEXT3, false);
        }
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let speeds = format!("{} Mbps down / {} Mbps up", ms(&r["down_mbps"]), ms(&r["up_mbps"]));
            let mut rise = format!("median latency rose by +{} ms on download and +{} ms on upload", ms(&r["down_added_ms"]), ms(&r["up_added_ms"]));
            if f(&r["down_added_p90_ms"]).is_some() || f(&r["up_added_p90_ms"]).is_some() {
                rise.push_str(&format!(" (90th percentile +{} / +{} ms)", ms(&r["down_added_p90_ms"]), ms(&r["up_added_p90_ms"])));
            }
            let sentence = match verdict {
                Some("legacy") => "Saved by an older version of GridLock. It was checked with weaker rules (adapter-wide speeds, no baseline or coverage checks), so it's shown for history only: it isn't graded, compared or used to size any change. Run the test again.".to_string(),
                Some("incomplete") => "Incomplete test: no grade. The evidence below isn't enough for one, and a grade would be misleading.".to_string(),
                Some("delay") => format!("Under GridLock's load ({speeds}) your {rise}. That delay was measured, whatever the line's full capacity."),
                Some("low_at_load") => format!("At {speeds} your {rise}. GridLock can't confirm those speeds are your line's full capacity: if your plan is clearly faster, the line wasn't full and this grade may be optimistic."),
                Some("provisional") => format!("At {speeds} your {rise}, but the load may not have filled the line (see below), so treat this low grade as provisional, not as a clean result."),
                _ => String::new(),
            };
            ui.label(RichText::new(sentence).color(TEXT));
            ui.horizontal(|ui| {
                for (k, v, u) in [("idle", ms(&r["idle"]["p50"]), "ms"), ("down", ms(&r["down_mbps"]), "Mbps"), ("up", ms(&r["up_mbps"]), "Mbps")] {
                    ui.label(RichText::new(k).size(12.5).color(TEXT4));
                    ui.label(RichText::new(v).size(18.0).monospace().color(TEXT));
                    ui.label(RichText::new(u).size(12.5).color(TEXT4));
                    ui.add_space(10.0);
                }
            });
            if graded && r["grade_capped_by_loss"].as_bool().unwrap_or(false) {
                sub(ui, "Median grade capped at C: more than 2% of probes were lost under load.");
            }
            if graded && r["grade_is_bound"].as_bool().unwrap_or(false) {
                sub(ui, "\"Or worse\": the grade rests on probes that got no answer within 1 s, whose real delay is unknown.");
            }
            sub(
                ui,
                &format!(
                    "{} · TCP connect time to Cloudflare {} ({}), not to your game server{}",
                    fmt_time(r["finished_at"].as_u64().unwrap_or(0)),
                    r["colo"].as_str().unwrap_or("edge"),
                    r["server_ip"].as_str().unwrap_or("?"),
                    if verdict != Some("legacy") { " · speeds are GridLock's own test traffic" } else { "" }
                ),
            );
        });
    });
    ui.add_space(8.0);
}

fn phase_table(ui: &mut Ui, r: &Value, legacy: bool) {
    egui::ScrollArea::horizontal().id_salt("lat-phases").show(ui, |ui| {
        egui::Grid::new("lat-phase-grid").num_columns(11).striped(true).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
            for h in [
                "Phase",
                "Median",
                "90th %",
                "Max",
                "Jitter",
                "Spikes",
                "Lost",
                "Failed / skipped",
                "Added (median)",
                "Test speed",
                "Router ping",
            ] {
                ui.label(RichText::new(h).size(12.5).color(TEXT3));
            }
            ui.end_row();
            for (label, s, gw, added, added90, load, mbps) in [
                ("Idle", &r["idle"], &r["gw_idle"], None, None, None, None),
                (
                    "Download",
                    &r["download"],
                    &r["gw_download"],
                    Some(&r["down_added_ms"]),
                    Some(&r["down_added_p90_ms"]),
                    Some(&r["down_load"]),
                    Some(&r["down_mbps"]),
                ),
                (
                    "Upload",
                    &r["upload"],
                    &r["gw_upload"],
                    Some(&r["up_added_ms"]),
                    Some(&r["up_added_p90_ms"]),
                    Some(&r["up_load"]),
                    Some(&r["up_mbps"]),
                ),
            ] {
                let invalid = !legacy && load.is_some_and(|l| !l["valid"].as_bool().unwrap_or(false));
                let al = &s["at_least"];
                let b = |k: &str| al[k].as_bool().unwrap_or(false);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(if invalid { TEXT3 } else { TEXT }));
                    if invalid {
                        tag(ui, "not valid", ORANGE);
                    }
                });
                ui.label(RichText::new(bound(&s["p50"], b("p50"))).monospace());
                ui.label(RichText::new(bound(&s["p90"], b("p90"))).monospace());
                ui.label(RichText::new(bound(&s["max"], b("max") || (legacy && s["lost"].as_u64().unwrap_or(0) > 0))).monospace());
                ui.label(RichText::new(format!("{} ms", ms(&s["jitter"]))).monospace());
                ui.label(RichText::new(s["spikes"].as_u64().map(|x| x.to_string()).unwrap_or_else(|| "—".into())).monospace());
                let loss = f(&s["loss_pct"]).unwrap_or(0.0);
                ui.label(
                    RichText::new(format!(
                        "{}%",
                        if loss == 0.0 {
                            "0".into()
                        } else if loss < 1.0 {
                            format!("{loss:.1}")
                        } else {
                            format!("{}", loss.round())
                        }
                    ))
                    .monospace(),
                );
                let n = |k: &str| s[k].as_u64().map(|x| x.to_string()).unwrap_or_else(|| "—".into());
                ui.label(RichText::new(format!("{} / {}", n("errors"), n("skipped"))).monospace());
                let add = match added.and_then(f) {
                    Some(a) if !legacy => {
                        let mut t = format!("{}+{} ms", if b("p50") { "≥" } else { "" }, model::fmt(a));
                        if let Some(a90) = added90.and_then(f) {
                            t.push_str(&format!("  p90 {}+{}", if b("p90") { "≥" } else { "" }, model::fmt(a90)));
                        }
                        t
                    }
                    _ => "—".into(),
                };
                ui.label(RichText::new(add).monospace());
                let speed = match mbps.and_then(f) {
                    None => "—".into(),
                    Some(m) => {
                        let mut t = format!("{} Mbps", model::fmt(m));
                        if legacy {
                            t.push_str(" adapter");
                        } else if let Some(o) = load.and_then(|l| f(&l["other_mbps"])) {
                            t.push_str(&format!(" +{} other", model::fmt(o)));
                        }
                        t
                    }
                };
                ui.label(RichText::new(speed).monospace());
                ui.label(
                    RichText::new(if gw.is_object() {
                        bound(&gw["p50"], gw["at_least"]["p50"].as_bool().unwrap_or(false))
                    } else {
                        "—".into()
                    })
                    .monospace(),
                );
                ui.end_row();
            }
        });
    });
}

fn timeline(ui: &mut Ui, r: &Value) {
    if r["timeline"].as_array().is_none_or(|a| a.is_empty()) {
        return;
    }
    let m = model::timeline(r);
    let w = ui.available_width().max(200.0);
    let h = 72.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, BG2);
    let x = |t: f64| rect.left() + (t / m.end) as f32 * w;
    let y = |v: f64| rect.bottom() - (v / m.top).min(1.0) as f32 * (h - 8.0) - 2.0;
    for ph in r["phases"].as_array().into_iter().flatten() {
        let name = ph["name"].as_str().unwrap_or("");
        if name == "download" || name == "upload" {
            let (s, e) = (ph["start_ms"].as_f64().unwrap_or(0.0), ph["end_ms"].as_f64().unwrap_or(0.0));
            let c = if name == "download" { accent().gamma_multiply(0.12) } else { GREEN.gamma_multiply(0.12) };
            p.rect_filled(Rect::from_min_max(Pos2::new(x(s), rect.top()), Pos2::new(x(e), rect.bottom())), 0.0, c);
        }
    }
    for seg in &m.segments {
        let pts: Vec<Pos2> = seg.iter().map(|(t, v)| Pos2::new(x(*t), y(*v))).collect();
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts, Stroke::new(1.25, accent())));
        } else if let Some(pt) = pts.first() {
            p.circle_filled(*pt, 1.2, accent());
        }
    }
    for (t, _) in &m.overflow {
        p.line_segment([Pos2::new(x(*t), rect.top()), Pos2::new(x(*t), rect.top() + 6.0)], Stroke::new(1.0, ORANGE));
    }
    for t in &m.lost {
        p.line_segment([Pos2::new(x(*t), rect.top()), Pos2::new(x(*t), rect.bottom())], Stroke::new(1.0, RED.gamma_multiply(0.7)));
    }
    for (list, c) in [(&m.errors, TEXT3), (&m.skipped, TEXT4)] {
        for t in list {
            p.line_segment([Pos2::new(x(*t), rect.bottom() - 5.0), Pos2::new(x(*t), rect.bottom())], Stroke::new(1.0, c));
        }
    }
    for ph in r["phases"].as_array().into_iter().flatten() {
        let name = ph["name"].as_str().unwrap_or("");
        if name != "cooldown" {
            let label = PHASES.iter().find(|q| q.0 == name).map(|q| q.1).unwrap_or(name);
            p.text(
                Pos2::new(x(ph["start_ms"].as_f64().unwrap_or(0.0)) + 3.0, rect.top() + 2.0),
                Align2::LEFT_TOP,
                label,
                egui::FontId::proportional(10.0),
                TEXT3,
            );
        }
    }
    let scale = format!(
        "{} ms{}",
        m.top.round(),
        if m.overflow.is_empty() {
            String::new()
        } else {
            format!(" · {} above, max {}", m.overflow.len(), model::fmt_opt(m.max_answered))
        }
    );
    p.text(Pos2::new(rect.right() - 4.0, rect.top() + 2.0), Align2::RIGHT_TOP, scale, egui::FontId::monospace(10.0), TEXT3);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("— answered (line breaks at every gap)").size(12.5).color(accent()));
        if !m.overflow.is_empty() {
            ui.label(RichText::new("' above the scale").size(12.5).color(ORANGE));
        }
        ui.label(RichText::new("| no answer within 1 s (real delay unknown, at least 1 s)").size(12.5).color(RED));
        if !m.errors.is_empty() {
            ui.label(RichText::new(", failed immediately (no observation)").size(12.5).color(TEXT3));
        }
        if !m.skipped.is_empty() {
            ui.label(RichText::new(", skipped slot (no observation)").size(12.5).color(TEXT4));
        }
        if m.partial_record {
            ui.label(RichText::new("older result: failed and skipped probes weren't recorded").size(12.5).color(TEXT3));
        }
    });
    ui.add_space(6.0);
}

use eframe::egui::Align2;

// History
fn path_label(h: &Value) -> String {
    let kind = match h["medium"].as_str() {
        Some("wifi") => Some(format!("Wi-Fi{}", h["band"].as_str().map(|b| format!(" {b}")).unwrap_or_default())),
        Some("ethernet") => Some("Ethernet".into()),
        Some("tunnel") => Some("Tunnel".into()),
        _ => None,
    };
    let name = h["adapter_desc"].as_str().filter(|s| !s.is_empty()).or_else(|| h["adapter"].as_str()).map(str::to_string);
    let v: Vec<String> = [kind, name, h["vpn"].as_bool().unwrap_or(false).then(|| "VPN".into())].into_iter().flatten().collect();
    if v.is_empty() { "unknown".into() } else { v.join(" · ") }
}

fn history_card(ui: &mut Ui, hist: &[Value], acts: &mut Vec<Action>) {
    section(
        ui,
        "Recent tests",
        |ui| {
            if ghost_button(ui, "Clear", true).clicked() {
                acts.push(Action::Load(
                    "result:latency".into(),
                    Box::new(|p| {
                        let _ = saved::clear_history(p);
                        saved::load(p)
                    }),
                ));
            }
            meta(ui, &format!("last {} on this PC · results vary between runs: compare several runs over the same path", hist.len()));
        },
        |ui| {
            pad(ui, |ui| {
                egui::ScrollArea::horizontal().id_salt("lat-hist").show(ui, |ui| {
                    egui::Grid::new("lat-hist-grid").num_columns(8).striped(true).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
                        for h in ["When", "Grade", "Idle", "+Down", "+Up", "Test speed down / up", "Delay likely at", "Path"] {
                            ui.label(RichText::new(h).size(12.5).color(TEXT3));
                        }
                        ui.end_row();
                        let reference = &hist[0];
                        for (i, h) in hist.iter().enumerate() {
                            let cmp = (i > 0).then(|| model::compare_paths(h, reference));
                            let v = model::history_verdict(h);
                            let dim = cmp.as_ref().is_some_and(|c| c.status == "different") || v == "legacy";
                            ui.label(RichText::new(fmt_time(h["t"].as_u64().unwrap_or(0) / 1000)).monospace().color(if dim {
                                TEXT3
                            } else {
                                TEXT
                            }));
                            ui.horizontal(|ui| match v {
                                "incomplete" => {
                                    tag(ui, "incomplete", TEXT3);
                                }
                                "legacy" => {
                                    if let Some(g) = h["grade"].as_str() {
                                        ui.label(RichText::new(g).size(13.5).color(TEXT3));
                                    }
                                    tag(ui, "old rules", TEXT3);
                                }
                                _ => {
                                    let g = h["grade"].as_str().unwrap_or("—");
                                    let bound = if h["grade_is_bound"].as_bool().unwrap_or(false) { " or worse" } else { "" };
                                    ui.label(RichText::new(format!("{g}{bound}")).strong().color(grade_tone(Some(v), g)));
                                    if let Some(g9) = h["grade_p90"].as_str() {
                                        ui.label(RichText::new(format!("/ {g9}")).color(grade_tone(Some(v), g9)));
                                    }
                                    if v == "provisional" {
                                        tag(ui, "provisional", ORANGE);
                                    }
                                }
                            });
                            ui.label(RichText::new(format!("{} ms", ms(&h["idle"]))).monospace());
                            for k in ["down_added", "up_added"] {
                                ui.label(
                                    RichText::new(if v == "legacy" || f(&h[k]).is_none() {
                                        "—".into()
                                    } else {
                                        format!("+{} ms", ms(&h[k]))
                                    })
                                    .monospace(),
                                );
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} / {} Mbps{}",
                                    ms(&h["down_mbps"]),
                                    ms(&h["up_mbps"]),
                                    if v == "legacy" { " adapter" } else { "" }
                                ))
                                .monospace(),
                            );
                            let at = if v != "delay" {
                                "—"
                            } else {
                                match h["bottleneck"].as_str() {
                                    Some("none") => "no bloat",
                                    Some("router") => "router/ISP",
                                    Some("lan") => "Wi-Fi/LAN",
                                    Some("both") => "both",
                                    _ => "unknown",
                                }
                            };
                            ui.label(at);
                            ui.horizontal(|ui| {
                                ui.label(format!("{}{}", h["colo"].as_str().map(|c| format!("{c} · ")).unwrap_or_default(), path_label(h)));
                                if let Some(c) = &cmp {
                                    match c.status {
                                        "different" => {
                                            tag(ui, "different path", ORANGE).on_hover_text(c.differences.join(", "));
                                            ui.label(RichText::new(c.differences.join(" · ")).size(12.5).color(TEXT3));
                                        }
                                        "unknown" => {
                                            tag(ui, "same path not confirmed", TEXT3)
                                                .on_hover_text(format!("Not recorded or not comparable: {}", c.unknown.join(", ")));
                                        }
                                        _ => {}
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    });
                });
            });
        },
    );
}

// Things to try
fn suggestions_card(
    app: &GridLockApp,
    ui: &mut Ui,
    det: &Value,
    last: &Value,
    medium: Option<&str>,
    verdict: Option<&str>,
    acts: &mut Vec<Action>,
) {
    let list = model::suggestions(det, last, medium, verdict, model::now_ms());
    section(
        ui,
        "Things to try",
        |ui| {
            meta(ui, "ranked by likely impact");
        },
        |ui| {
            {
                card_sub(
                    ui,
                    if cfg!(windows) {
                        "Detected from your connection and your last complete test. Switches are reversible: Windows settings are saved under Undo first, and the upload throttle lasts only until Windows restarts. None of them removes bufferbloat on the internet link; re-run the test after a change to see what it did."
                    } else {
                        "Detected from your connection and your last complete test. Switches are reversible: GridLock keeps the original under Undo first, and both reset when you restart. None of them removes bufferbloat on the internet link; re-run the test after a change to see what it did."
                    },
                );
            }
            if list.is_empty() {
                pad(ui, |ui| {
                    sub(
                        ui,
                        if det.is_object() || last.is_object() {
                            "Nothing specific to suggest from what GridLock can see. That is not a clean bill of health: it can only see this PC and its last test."
                        } else {
                            "Detecting…"
                        },
                    );
                });
            }
            for s in &list {
                suggestion_row(app, ui, s, acts);
            }
        },
    );
}

fn suggestion_row(app: &GridLockApp, ui: &mut Ui, s: &model::Suggestion, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let helper = app.scan.as_ref().map(|x| x.helper.clone()).unwrap_or(Ok(()));
    let mut desc = s.desc.clone();
    // (on, enabled, click, why-not)
    let mut control: Option<(bool, bool, Option<Action>, Option<String>)> = None;
    match &s.control {
        None => {}
        Some(Control::Tweak { id, on, disabled }) => {
            let tv = app.scan.as_ref().and_then(|x| x.tweaks.iter().find(|t| t.id == *id));
            let why = disabled.clone().or_else(|| match tv {
                None => Some("Not available on this system.".into()),
                Some(t) if t.privilege == Privilege::Admin && helper.is_err() => helper.clone().err(),
                Some(t) if *on && !t.has_snapshot => Some("Set outside GridLock: there is no GridLock backup to restore.".into()),
                Some(t) => match &t.detection {
                    Detection::Refused { refusal } => refusal_state(refusal).3,
                    _ => None,
                },
            });
            let click = if *on { Action::OpenRestore((*id).into()) } else { Action::OpenPreview((*id).into()) };
            control = Some((*on, why.is_none() && !busy, Some(click), why));
        }
        Some(Control::Lever { id, on, arg, disabled }) => {
            let lv = app.scan.as_ref().and_then(|x| x.levers.iter().find(|l| l.id == *id));
            let why = disabled.clone().or_else(|| match lv {
                None => Some("Not available on this system.".into()),
                Some(l) if l.privilege == Privilege::Admin && helper.is_err() => helper.clone().err(),
                Some(l) if *on && !l.has_snapshot => Some("Set outside GridLock: there is no GridLock backup to restore.".into()),
                Some(l) if !*on => l.domain.as_ref().err().and_then(|r| refusal_state(r).3),
                Some(_) => None,
            });
            let click =
                if *on { Some(Action::OpenRestore((*id).into())) } else { arg.clone().map(|a| Action::PreviewLever((*id).into(), a)) };
            let ok = why.is_none() && click.is_some();
            control = Some((*on, ok && !busy, click, why));
        }
        Some(Control::Action { on_id, off_id, on, arg, disabled }) => {
            let why = disabled.clone().or_else(|| helper.clone().err());
            let click = if *on { Action::AskAction((*off_id).into(), None) } else { Action::AskAction((*on_id).into(), arg.clone()) };
            control = Some((*on, why.is_none() && !busy, Some(click), why));
        }
    }
    if let Some((_, _, _, Some(why))) = &control {
        desc.push_str("\n→ ");
        desc.push_str(why);
    }
    let more = match &s.control {
        Some(Control::Tweak { id, .. } | Control::Lever { id, .. }) => more_for(id),
        Some(Control::Action { on_id, .. }) => more_for(on_id),
        None => Vec::new(),
    };
    row_with(ui, RowSpec { name: &s.title, desc: &desc, more, ..Default::default() }, |ui| {
        if let Some((on, enabled, click, why)) = control {
            let r = switch(ui, on, enabled, &s.title);
            let r = match &why {
                Some(w) => r.on_hover_text(w),
                None => r,
            };
            if r.clicked()
                && let Some(a) = click
            {
                acts.push(a);
            }
            ui.add_space(8.0);
        }
        tag(
            ui,
            &format!("{} impact", s.impact),
            match s.impact {
                "high" => RED,
                "medium" => ORANGE,
                _ => TEXT3,
            },
        );
    });
}

// Game server A/B test
const LOAD_HINT: &[(&str, &str, &str)] = &[
    (
        "none",
        "Your own traffic",
        "GridLock adds nothing. To test while a download runs, start it (Steam, a game update) before each round and keep it running. Use this for download caps and upload throttles: they limit other apps, not GridLock's own traffic.",
    ),
    (
        "download",
        "GridLock download",
        "6 downloads from Cloudflare during each round, up to 1.5 GB per round on a fast line. Use this for changes to this PC's own downloads, like TCP auto-tuning.",
    ),
    (
        "upload",
        "GridLock upload",
        "4 uploads to Cloudflare during each round, up to 0.75 GB per round. Use this to see what a busy upload does to your ping.",
    ),
];

fn load_label(l: &str) -> &'static str {
    match l {
        "download" => "GridLock download",
        "upload" => "GridLock upload",
        _ => "your own traffic",
    }
}

fn gamepath_card(app: &GridLockApp, ui: &mut Ui, gp: &Value, running: bool, other: bool, detecting: bool, acts: &mut Vec<Action>) {
    let s = &gp["session"];
    let has = s.is_object();
    let asking_reset = app.draft("gp.reset") == Some("1");
    let mut head: Vec<Action> = Vec::new();
    section(
        ui,
        "Game server A/B test",
        |ui| {
            if has && !running && ghost_button(ui, "New comparison", !asking_reset).clicked() {
                if s["rounds"].as_array().is_some_and(|r| !r.is_empty()) {
                    head.push(set_draft("gp.reset", "1".into()));
                } else {
                    head.push(Action::Load("result:gamepath".into(), Box::new(saved::gamepath_reset)));
                }
            }
            meta(ui, "does a change lower your ping?");
        },
        |ui| {
            pad(ui, |ui| {
                sub(
                    ui,
                    "Pings the server your game plays on while you compare two setups, A and B, in the order A B B A … so slow changes in your connection hit both equally. Each round is 20 seconds. A difference only counts when every pair agrees on it and it's bigger than the spread between rounds of the same setup. The server's operating system answers the probes, not the game, so this measures the network path to it: not tick rate, in-game packet loss or input lag.",
                );
                ui.add_space(6.0);
                if asking_reset {
                    callout(ui, ORANGE, "Start a new comparison? The rounds recorded so far will be discarded.");
                    ui.horizontal(|ui| {
                        if danger_button(ui, "Discard rounds", true).clicked() {
                            acts.push(set_draft("gp.reset", String::new()));
                            acts.push(Action::Load("result:gamepath".into(), Box::new(saved::gamepath_reset)));
                        }
                        if ghost_button(ui, "Keep them", true).clicked() {
                            acts.push(set_draft("gp.reset", String::new()));
                        }
                    });
                    ui.add_space(6.0);
                }
                if has {
                    session_view(ui, gp, s, running, other, acts);
                } else {
                    setup(app, ui, other, detecting, acts);
                }
            });
        },
    );
    acts.extend(head);
}

fn seg(ui: &mut Ui, app: &GridLockApp, key: &str, default: &str, options: &[(&str, &str)], acts: &mut Vec<Action>) -> String {
    let cur = app.draft(key).unwrap_or(default).to_string();
    ui.horizontal(|ui| {
        for (v, label) in options {
            if ui.selectable_label(cur == *v, *label).clicked() && cur != *v {
                acts.push(set_draft(key, (*v).to_string()));
            }
        }
    });
    cur
}

fn field(ui: &mut Ui, app: &GridLockApp, key: &str, default: &str, hint: &str, width: f32, acts: &mut Vec<Action>) -> String {
    let cur = app.draft(key).unwrap_or(default).to_string();
    let mut t = cur.clone();
    ui.add(egui::TextEdit::singleline(&mut t).hint_text(hint).desired_width(width).char_limit(120));
    if t != cur {
        acts.push(set_draft(key, t.clone()));
    }
    t
}

fn setup(app: &GridLockApp, ui: &mut Ui, other: bool, detecting: bool, acts: &mut Vec<Action>) {
    egui::Grid::new("gp-setup").num_columns(2).spacing(egui::vec2(14.0, 8.0)).show(ui, |ui| {
        ui.label(RichText::new("Game server").size(13.5).color(TEXT2));
        field(ui, app, "gp.target", "", "203.0.113.7, eu1.example.net or host:port", 320.0, acts);
        ui.end_row();
        ui.label(RichText::new("Probe").size(13.5).color(TEXT2));
        ui.vertical(|ui| {
            let m = seg(ui, app, "gp.method", "icmp", &[("icmp", "Ping"), ("tcp", "TCP connect")], acts);
            sub(
                ui,
                if m == "icmp" {
                    "ICMP echo. Many game servers ignore ping; if yours does, use TCP connect."
                } else {
                    "Times a TCP handshake to a port the server accepts (a TCP port, not the game's UDP port)."
                },
            );
        });
        ui.end_row();
        if app.draft("gp.method") == Some("tcp") {
            ui.label(RichText::new("Port").size(13.5).color(TEXT2));
            field(ui, app, "gp.port", "", "443", 80.0, acts);
            ui.end_row();
        }
        ui.label(RichText::new("Background during each round").size(13.5).color(TEXT2));
        ui.vertical(|ui| {
            let opts: Vec<(&str, &str)> = LOAD_HINT.iter().map(|(v, l, _)| (*v, *l)).collect();
            let l = seg(ui, app, "gp.load", "none", &opts, acts);
            sub(ui, LOAD_HINT.iter().find(|x| x.0 == l).map(|x| x.2).unwrap_or(""));
        });
        ui.end_row();
        ui.label(RichText::new("Setup A").size(13.5).color(TEXT2));
        field(ui, app, "gp.a", "Before", "", 220.0, acts);
        ui.end_row();
        ui.label(RichText::new("Setup B").size(13.5).color(TEXT2));
        field(ui, app, "gp.b", "After", "e.g. CAKE upload shaper on", 220.0, acts);
        ui.end_row();
        ui.label(RichText::new("Pairs").size(13.5).color(TEXT2));
        let cur: usize = app.draft("gp.pairs").and_then(|s| s.parse().ok()).unwrap_or(abtest::SOLID_PAIRS);
        egui::ComboBox::from_id_salt("gp-pairs")
            .selected_text(format!("{cur} pairs · {} rounds{}", cur * 2, if cur < abtest::SOLID_PAIRS { " (tentative)" } else { "" }))
            .show_ui(ui, |ui| {
                for n in abtest::MIN_PAIRS..=abtest::MAX_PAIRS {
                    if ui
                        .selectable_label(
                            n == cur,
                            format!("{n} pairs · {} rounds{}", n * 2, if n < abtest::SOLID_PAIRS { " (tentative)" } else { "" }),
                        )
                        .clicked()
                    {
                        acts.push(set_draft("gp.pairs", n.to_string()));
                    }
                }
            });
        ui.end_row();
    });
    ui.add_space(6.0);
    detect_view(app, ui, detecting, acts);
    ui.add_space(6.0);

    let target = app.draft("gp.target").unwrap_or("").trim().to_string();
    let method = app.draft("gp.method").unwrap_or("icmp").to_string();
    let load = app.draft("gp.load").unwrap_or("none").to_string();
    let (a, b) = (app.draft("gp.a").unwrap_or("Before").trim().to_string(), app.draft("gp.b").unwrap_or("After").trim().to_string());
    let pairs: usize = app.draft("gp.pairs").and_then(|s| s.parse().ok()).unwrap_or(abtest::SOLID_PAIRS);
    let typed_port = gamepath::parse_target(&target).ok().and_then(|(_, p)| p).is_some();
    let port_text = app.draft("gp.port").unwrap_or("").trim().to_string();
    let port: Option<u16> = port_text.parse().ok().filter(|p| *p >= 1);
    let port_bad = !port_text.is_empty() && port.is_none();
    let need_port = method == "tcp" && !typed_port && port.is_none();
    let session = abtest::new_session(&target, &method, if method == "tcp" { port } else { None }, &load, &a, &b, pairs);
    let can = session.is_ok() && !port_bad && !need_port;
    let confirm = app.draft("gp.confirm") == Some("1");
    if confirm && can {
        let secs = if load == "none" { 20 } else { 23 };
        let mins = (pairs * 2 * secs).div_ceil(60);
        callout(
            ui,
            ORANGE,
            &format!(
                "Start the A/B comparison? {} rounds of about {secs} seconds ({mins} min of measuring, plus the time you take to switch). Set up {a} (A) now: round 1 measures it. {}GridLock sends about 10 probes a second to this one server and nowhere else.",
                pairs * 2,
                match load.as_str() {
                    "download" => "Each round also downloads up to 1.5 GB from Cloudflare's speed-test servers. ",
                    "upload" => "Each round also uploads up to 0.75 GB to Cloudflare's speed-test servers. ",
                    _ => "",
                }
            ),
        );
        ui.horizontal(|ui| {
            if ink_button(ui, "Run round 1", !other).clicked()
                && let Ok(s) = session.clone()
            {
                acts.push(set_draft("gp.confirm", String::new()));
                acts.push(set_draft("gp.run", "1".into()));
                acts.push(Action::Load("result:gamepath".into(), Box::new(move |p| saved::gamepath_start(p, s))));
            }
            if ghost_button(ui, "Cancel", true).clicked() {
                acts.push(set_draft("gp.confirm", String::new()));
            }
        });
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ink_button(ui, "Start with A", can && !other).clicked() {
            acts.push(set_draft("gp.confirm", "1".into()));
        }
        if other {
            sub(ui, "Waiting for the latency test to finish.");
        }
        if port_bad {
            sub(ui, "Port must be 1–65535.");
        } else if need_port {
            sub(ui, "TCP needs a port.");
        }
        if !a.is_empty() && a == b {
            sub(ui, "Give A and B different names.");
        }
    });
}

fn detect_view(app: &GridLockApp, ui: &mut Ui, detecting: bool, acts: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        if ghost_button(ui, if detecting { "Listening for 8 seconds…" } else { "Find it from a running game" }, !detecting).clicked() {
            acts.push(set_draft("gp.picked", String::new()));
            acts.push(Action::Load("result:gamedetect".into(), Box::new(gamedetect::detect)));
        }
        sub(
            ui,
            if cfg!(windows) {
                "Alt-Tab out during a match (not a lobby) and click: GridLock watches which servers each app sends game traffic to. It reads Windows' network events, so it needs administrator rights, and it only counts packets: nothing is recorded or sent."
            } else {
                "Alt-Tab out during a match (not a lobby) and click: GridLock lists the servers your apps hold an open UDP connection to for the next 8 seconds. Linux has no per-connection packet counters without root, so there are no rates, and a game that doesn't connect its UDP socket won't show. Nothing is recorded or sent."
            },
        );
    });
    if detecting {
        ui.add(egui::ProgressBar::new(0.0).animate(true).desired_height(4.0));
        return;
    }
    let Some(r) = app.data.get("result:gamedetect") else { return };
    if !r["ok"].as_bool().unwrap_or(false) {
        callout(ui, ORANGE, r["error"].as_str().unwrap_or("Detection failed."));
        return;
    }
    let list = r["candidates"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        sub(
            ui,
            if r["events"].as_u64().unwrap_or(0) > 0 {
                "No app was sending a steady stream of game traffic. Make sure a match is running, then try again."
            } else if cfg!(windows) {
                "Windows reported no outgoing UDP at all while GridLock listened. Make sure a match is running; if it was, detection may not work on this PC: use Resource Monitor → Network instead."
            } else {
                "No app held an open UDP connection while GridLock looked. Make sure a match is running; if it was, the game sends without connecting its socket: look the server up in the game's network overlay instead."
            },
        );
        return;
    }
    let picked = app.draft("gp.picked").unwrap_or("").to_string();
    egui::Grid::new("gp-cands").num_columns(5).striped(true).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
        for h in ["App", "Server", "Packets/s", "Sent", ""] {
            ui.label(RichText::new(h).size(12.5).color(TEXT3));
        }
        ui.end_row();
        for (i, c) in list.iter().enumerate() {
            let ip = c["ip"].as_str().unwrap_or("");
            let key = format!("{}-{}-{}", c["pid"], ip, c["port"]);
            ui.horizontal(|ui| {
                ui.label(c["process"].as_str().map(str::to_string).unwrap_or_else(|| format!("PID {}", c["pid"])));
                if i == 0 && c["packets_per_s"].is_number() {
                    tag(ui, "busiest", GREEN);
                }
            });
            ui.horizontal(|ui| {
                let shown = if ip.contains(':') { format!("[{ip}]:{}", c["port"]) } else { format!("{ip}:{}", c["port"]) };
                ui.label(RichText::new(shown).monospace());
                if c["private"].as_bool().unwrap_or(false) {
                    ui.label(RichText::new("local network").size(12.5).color(TEXT3));
                }
            });
            ui.label(
                RichText::new(c["packets_per_s"].as_f64().map(|p| format!("{}", p.round())).unwrap_or_else(|| "—".into())).monospace(),
            );
            ui.label(
                RichText::new(
                    c["kbps"]
                        .as_f64()
                        .map(|k| if k < 1000.0 { format!("{} kbps", k.round()) } else { format!("{:.1} Mbps", k / 1000.0) })
                        .unwrap_or_else(|| "—".into()),
                )
                .monospace(),
            );
            if ghost_button(ui, if picked == key { "Using" } else { "Use" }, true).clicked() {
                acts.push(set_draft("gp.picked", key));
                acts.push(set_draft("gp.target", ip.to_string()));
            }
            ui.end_row();
        }
    });
    sub(
        ui,
        "The game's own process with the most packets is usually the match server; voice chat is often a second, smaller stream. The port shown is the game's UDP port: it's not a TCP port, so use Ping (or TCP with a port the server accepts).",
    );
}

fn session_view(ui: &mut Ui, gp: &Value, s: &Value, running: bool, other: bool, acts: &mut Vec<Action>) {
    let rounds = s["rounds"].as_array().cloned().unwrap_or_default();
    let done = rounds.len();
    let total = abtest::total_rounds(s);
    let finished = done >= total;
    let label = |k: &str| s["labels"][k].as_str().unwrap_or(k).to_string();
    let c = abtest::compare(s);

    round_plan(ui, s, done, total, running);
    ui.add_space(4.0);
    round_controls(ui, s, done, running, other, acts);
    round_status(ui, gp, s, done, running);
    ui.add_space(6.0);
    rounds_table(ui, s, &rounds);
    if c.pairs_done >= abtest::MIN_PAIRS || c.status == "blocked" {
        comparison_view(ui, &c, s, &label("A"), &label("B"), finished);
    }
}

fn round_plan(ui: &mut Ui, s: &Value, done: usize, total: usize, running: bool) {
    ui.horizontal_wrapped(|ui| {
        let target = s["target"].as_str().unwrap_or("");
        let ip = s["ip"].as_str().filter(|ip| *ip != target).map(|ip| format!(" ({ip})")).unwrap_or_default();
        sub(ui, &format!("Server {target}{ip}"));
        sub(
            ui,
            &if s["method"] == "icmp" {
                "Ping".to_string()
            } else {
                format!("TCP connect :{}", s["port"].as_u64().map(|p| p.to_string()).unwrap_or_else(|| "?".into()))
            },
        );
        sub(ui, &format!("Background: {}", load_label(s["load"].as_str().unwrap_or("none"))));
    });
    ui.horizontal_wrapped(|ui| {
        for i in 0..total {
            let k = abtest::cond_at(i);
            let (text, tone) = if i < done {
                (format!("{} {k} ✓", i + 1), GREEN)
            } else if i == done {
                (format!("{} {k}", i + 1), if running { accent() } else { TEXT })
            } else {
                (format!("{} {k}", i + 1), TEXT4)
            };
            tag(ui, &text, tone);
        }
    });
}

fn round_controls(ui: &mut Ui, s: &Value, done: usize, running: bool, other: bool, acts: &mut Vec<Action>) {
    let finished = done >= abtest::total_rounds(s);
    let next = abtest::cond_at(done);
    let label = |k: &str| s["labels"][k].as_str().unwrap_or(k).to_string();
    let name = |k: &str| format!("{k} · {}", label(k));
    if !finished && !running {
        let text = if done == 0 {
            format!("Set up {}, then run round 1.", label("A"))
        } else if abtest::switch_before(done) {
            format!("Switch to {} now{}, then run round {}.", label(next), if next == "A" { " (undo the change)" } else { "" }, done + 1)
        } else {
            format!("Keep {} as it is and run round {}.", label(next), done + 1)
        };
        callout(ui, accent(), &format!("{next}: {text}"));
        ui.add_space(4.0);
    }
    ui.horizontal_wrapped(|ui| {
        if running {
            if ghost_button(ui, "Cancel round", true).clicked() {
                let _ = latency::cancel();
            }
        } else if !finished && ink_button(ui, &format!("Run round {} ({})", done + 1, name(next)), !other).clicked() {
            acts.push(set_draft("gp.run", "1".into()));
            acts.push(Action::Load("result:gamepath".into(), Box::new(saved::gamepath_round)));
        }
        if !running
            && done > 0
            && ghost_button(ui, &format!("Discard round {done}"), true).on_hover_text("For a round run with the wrong setup").clicked()
        {
            acts.push(Action::Load("result:gamepath".into(), Box::new(saved::gamepath_discard)));
        }
        if other && !running {
            sub(ui, "Waiting for the latency test to finish.");
        }
    });
}

/// Live numbers while a round runs, or why the last one was thrown out.
fn round_status(ui: &mut Ui, gp: &Value, s: &Value, done: usize, running: bool) {
    let next = abtest::cond_at(done);
    let name = |k: &str| format!("{k} · {}", s["labels"][k].as_str().unwrap_or(k));
    if running {
        let p = gamepath::progress().unwrap_or(Value::Null);
        let pct = p["ms"].as_f64().unwrap_or(0.0) / p["total_ms"].as_f64().unwrap_or(1.0).max(1.0);
        ui.horizontal_wrapped(|ui| {
            sub(ui, &format!("Round {} {}", done + 1, name(next)));
            sub(
                ui,
                &format!(
                    "{} {}",
                    if p["stage"] == "ramp" { "Starting the load" } else { "Measuring" },
                    if p.is_null() {
                        String::new()
                    } else {
                        format!("{}/{} s", p["ms"].as_u64().unwrap_or(0) / 1000, (p["total_ms"].as_f64().unwrap_or(0.0) / 1000.0).round())
                    }
                ),
            );
            sub(ui, &format!("Ping {} ms", ms(&p["rtt_ms"])));
            if f(&p["mbps"]).is_some() {
                sub(ui, &format!("GridLock load {} Mbps", ms(&p["mbps"])));
            }
        });
        ui.add(egui::ProgressBar::new(pct.min(1.0) as f32).desired_height(6.0));
    } else if let Some(e) = gp["error"].as_str() {
        let rejected: Vec<String> =
            gp["rejected"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if rejected.is_empty() {
            callout(ui, ORANGE, e);
        } else {
            let mut items = rejected;
            items.push("Run it again with the same setup.".into());
            bullets(ui, ORANGE, e, &items);
        }
    }
}

fn rounds_table(ui: &mut Ui, s: &Value, rounds: &[Value]) {
    let done = rounds.len();
    let label = |k: &str| s["labels"][k].as_str().unwrap_or(k).to_string();
    if done > 0 {
        let with_load = s["load"] != "none";
        egui::Grid::new("gp-rounds").num_columns(if with_load { 7 } else { 6 }).striped(true).spacing(egui::vec2(14.0, 4.0)).show(
            ui,
            |ui| {
                let mut heads = vec!["Round", "Median", "90th %", "Jitter", "No answer", "Adapter traffic"];
                if with_load {
                    heads.push("GridLock load");
                }
                for h in heads {
                    ui.label(RichText::new(h).size(12.5).color(TEXT3));
                }
                ui.end_row();
                for (i, r) in rounds.iter().enumerate() {
                    let k = r["cond"].as_str().unwrap_or("?");
                    ui.label(format!("{} {k} {}", i + 1, label(k)));
                    let st = &r["stats"];
                    ui.label(RichText::new(format!("{} ms", ms(&st["p50"]))).monospace());
                    ui.label(
                        RichText::new(format!(
                            "{}{} ms",
                            if st["at_least"]["p90"].as_bool().unwrap_or(false) { "≥" } else { "" },
                            ms(&st["p90"])
                        ))
                        .monospace(),
                    );
                    ui.label(RichText::new(format!("{} ms", ms(&st["jitter"]))).monospace());
                    ui.label(RichText::new(format!("{}%", ms(&st["loss_pct"]))).monospace());
                    let tr = f(&r["iface_in_mbps"])
                        .map(|i| format!("{} Mbps", model::fmt(i + f(&r["iface_out_mbps"]).unwrap_or(0.0))))
                        .unwrap_or_else(|| "—".into());
                    ui.label(RichText::new(tr).monospace());
                    if with_load {
                        ui.label(
                            RichText::new(f(&r["load_mbps"]).map(|m| format!("{} Mbps", model::fmt(m))).unwrap_or_else(|| "—".into()))
                                .monospace(),
                        );
                    }
                    ui.end_row();
                }
            },
        );
        ui.add_space(8.0);
    }
}

fn comparison_view(ui: &mut Ui, c: &abtest::Comparison, s: &Value, a: &str, b: &str, finished: bool) {
    ui.label(RichText::new(abtest::headline(c, a, b)).strong().color(TEXT));
    if c.status == "tentative" {
        sub(ui, &format!("Tentative: {} pairs. {}+ pairs make a firmer result.", c.pairs_done, abtest::SOLID_PAIRS));
    }
    let planned = s["pairs"].as_u64().unwrap_or(0) as usize;
    if !finished && c.status != "blocked" {
        let left = planned.saturating_sub(c.pairs_done);
        sub(ui, &format!("So far; {left} more pair{} planned.", if left == 1 { "" } else { "s" }));
    }
    ui.add_space(4.0);
    if !c.blockers.is_empty() {
        bullets(ui, ORANGE, "Why these rounds can't be compared", &c.blockers);
    }
    if !c.metrics.is_empty() {
        egui::Grid::new("gp-compare").num_columns(5).striped(true).spacing(egui::vec2(14.0, 4.0)).show(ui, |ui| {
            for h in [String::new(), format!("{a} (A)"), format!("{b} (B)"), "B − A per pair".into(), "Result".into()] {
                ui.label(RichText::new(h).size(12.5).color(TEXT3));
            }
            ui.end_row();
            for m in &c.metrics {
                let u = if m.unit == "%" { "%" } else { " ms" };
                ui.label(m.label);
                for v in [&m.a, &m.b] {
                    ui.label(
                        RichText::new(abtest::median_of(v).map(|x| format!("{}{u}", model::fmt(x))).unwrap_or_else(|| "—".into()))
                            .monospace(),
                    );
                }
                let signed = |d: &f64| {
                    format!(
                        "{}{}",
                        if *d > 0.0 {
                            "+"
                        } else if *d < 0.0 {
                            "−"
                        } else {
                            "±"
                        },
                        model::fmt(d.abs())
                    )
                };
                ui.label(
                    RichText::new(if m.deltas.is_empty() {
                        "—".into()
                    } else {
                        m.deltas.iter().map(signed).collect::<Vec<_>>().join(" · ")
                    })
                    .monospace(),
                );
                ui.vertical(|ui| {
                    let (text, tone) = match m.verdict {
                        "lower" => ("lower in B", GREEN),
                        "higher" => ("higher in B", RED),
                        "no_clear" => ("no clear difference", TEXT3),
                        _ => ("can't compare", TEXT3),
                    };
                    let eff = match (m.effect, m.verdict) {
                        (Some(e), "lower" | "higher") => format!(" {}{}", model::fmt(e.abs()), if m.unit == "%" { " pts" } else { " ms" }),
                        _ => String::new(),
                    };
                    tag(ui, &format!("{text}{eff}"), tone);
                    if let Some(n) = &m.note {
                        ui.label(RichText::new(n).size(12.5).color(TEXT3));
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(6.0);
    }
    if !c.cautions.is_empty() {
        bullets(ui, TEXT3, "Read the result with these in mind", &c.cautions);
    }
    if c.status != "blocked" && !c.metrics.is_empty() {
        ui.label(RichText::new("What GridLock saw change between A and B").strong().color(TEXT));
        if c.settings_diff.is_empty() {
            sub(ui, c.settings_note.as_deref().unwrap_or(""));
        } else {
            for d in &c.settings_diff {
                ui.label(RichText::new(format!("• {}: {} → {}", d.label, d.a, d.b)).size(13.5).color(TEXT2));
            }
        }
    }
    sub(
        ui,
        "Look at the 90th percentile as well as the median: the occasional spike is what you feel in a match. \"No answer\" can be the server limiting probes rather than real loss; it's the same for A and B, so the comparison still holds.",
    );
}

// Router guidance and common tweaks
fn router_card(ui: &mut Ui, open: bool, last: &Value, det: &Value) {
    let ctx = model::Sizing { live: &det["route"], now_ms: model::now_ms() };
    let down = model::sizing_mbps(last, "down", Some(ctx));
    let up = model::sizing_mbps(last, "up", Some(ctx));
    Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(RichText::new(format!("Reducing bufferbloat on your router   {}", if open { "relevant to your result" } else { "SQM, CAKE, FQ-CoDel" })).strong().color(TEXT))
            .id_salt(("router-guide", open))
            .default_open(open)
            .show(ui, |ui| {
                let t = |ui: &mut Ui, s: &str| {
                    ui.label(RichText::new(s).size(13.5).color(TEXT2));
                };
                t(ui, &format!("Bufferbloat is a queue that grows when the line is full. On most home connections that queue sits at the slowest link, usually the router/modem uplink or the ISP's equipment, where {} can't reach it. The usual remedy is a router feature called Smart Queue Management (SQM), using CAKE or FQ-CoDel: the router limits traffic slightly below the line's speed so the queue forms where it can manage it, and it serves small, latency-sensitive flows (game traffic, calls) ahead of bulk downloads.", if cfg!(windows) { "Windows" } else { "this PC" }));
                ui.add_space(4.0);
                t(ui, "1. Find your real download and upload speeds: your plan, or several speed tests at different times.");
                let figures = match (down, up) {
                    (Some((d, dd)), Some((u, ud))) => format!(
                        " GridLock's last valid test reached about {} down / {} Mbps up (90%: {} / {}). That is one run of GridLock's own traffic and may be below your line's speed{}; prefer a figure you've seen repeatedly.",
                        model::fmt(d),
                        model::fmt(u),
                        model::fmt(d * 0.9),
                        model::fmt(u * 0.9),
                        if dd || ud { ", and that run's load was in doubt" } else { "" }
                    ),
                    _ => " GridLock has no valid measurement of both directions to suggest figures from.".into(),
                };
                t(ui, &format!("2. In your router, turn on SQM / Smart Queues and set the download and upload limits to about 90% of those speeds.{figures} Try anywhere from 85% to 95%: lower means less lag, higher means more speed. The limit has to sit below your real line speed, or the modem's queue fills first and SQM never kicks in."));
                t(ui, "3. Run this test again and compare the added delay, ideally over the same path and at a similar time of day.");
                ui.add_space(4.0);
                for (brand, text) in [
                    ("OpenWrt", "Network → SQM QoS, queue cake with piece_of_cake.qos."),
                    ("ASUS with Merlin firmware", "QoS → type Cake. On stock ASUS firmware try Traditional QoS or Bandwidth Limiter. Adaptive QoS alone often doesn't help with bloat, and QoS turns off hardware acceleration."),
                    ("UniFi", "Settings → Internet → Smart Queues. Older gateways may not keep up above roughly 300 Mbps."),
                    ("eero", "eero Labs → \"Optimize for Conferencing and Gaming\". Test with it on and off, as results vary."),
                    ("Netgear", "Anti-Bufferbloat / QoS. Often best on upload only, and it may cut speeds on faster plans."),
                    ("ISP-supplied router without SQM", "put it in bridge / passthrough mode and use your own SQM-capable router behind it."),
                    ("Gigabit and faster", "shaping at that speed needs a strong CPU. You may need a better router or a small dedicated box (OpenWrt on x86/ARM, OPNsense with FQ-CoDel limiters)."),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{brand}:")).strong().color(TEXT));
                        ui.label(RichText::new(text).size(13.5).color(TEXT2));
                    });
                }
                ui.add_space(4.0);
                sub(
                    ui,
                    if cfg!(windows) {
                        "Can't change the router? The switches above throttle this PC's own big uploaders and cap Windows Update downloads. That only limits traffic from this PC and doesn't remove the queue in the router, so re-run the test to see what it did."
                    } else {
                        "Can't change the router? The CAKE switch above shapes this PC's own uploads. That only covers traffic from this PC and doesn't remove the queue in the router, so re-run the test to see what it did."
                    },
                );
            });
    });
}

#[cfg(windows)]
const MYTHS: &[(&str, &str)] = &[
    (
        "Nagle's algorithm / TCPNoDelay / TcpAckFrequency",
        "Only affect TCP. Many competitive games (CS2, Valorant, Fortnite, Apex, Overwatch) send gameplay over UDP, where these settings don't apply. Might matter for some TCP-based games.",
    ),
    (
        "NetworkThrottlingIndex",
        "Only limits packet processing while Windows multimedia playback is active, which can cap throughput on fast links. GridLock knows of no controlled evidence that it changes game ping.",
    ),
    (
        "SystemResponsiveness",
        "A CPU reserve for the Windows multimedia scheduler, not a network setting. Microsoft documents that values below 10 are treated as 20.",
    ),
    (
        "Interrupt moderation off",
        "Microsoft describes it as a workload-dependent trade-off: fewer interrupts and less CPU versus lower per-packet delay. The difference is small next to internet round-trip times on most systems and doesn't touch bufferbloat. GridLock doesn't measure it; if you try it, compare frame times and CPU load too.",
    ),
    (
        "Energy-Efficient / Green Ethernet off",
        "The link wakes in microseconds. Turning it off can help if the link drops or renegotiates; it isn't a bufferbloat fix.",
    ),
    (
        "Bigger NIC buffers, flow control, LSO off",
        "Adapter-level trade-offs, not bufferbloat fixes. Larger receive buffers mainly matter when the adapter reports discarded packets. GridLock doesn't measure their effect.",
    ),
    (
        "\"Fastest\" DNS server",
        "DNS affects how quickly a name is looked up when a connection opens, not the round trip of an established game connection.",
    ),
    (
        "DSCP / \"QoS priority\" for games",
        "ISPs usually reset these markings. They only help if your own router runs a DSCP-aware shaper (for example CAKE diffserv).",
    ),
];

#[cfg(not(windows))]
const MYTHS: &[(&str, &str)] = &[
    (
        "TCP_NODELAY / tcp_low_latency / quick ACK sysctls",
        "Only affect TCP. Many competitive games send gameplay over UDP, where these settings don't apply; net.ipv4.tcp_low_latency has done nothing since Linux 4.14. Might matter for some TCP-based games.",
    ),
    (
        "\"Gaming\" sysctl packs (huge rmem/wmem, netdev_max_backlog)",
        "Bigger socket and backlog buffers let more data queue, which is the opposite of what bufferbloat needs. They help throughput on long fast links, not ping.",
    ),
    (
        "BBR instead of CUBIC",
        "Changes how this PC's own TCP uploads pace themselves. It can reduce the queue those uploads build, but it doesn't touch other devices, UDP game traffic or the download direction. GridLock doesn't measure it here.",
    ),
    (
        "Interrupt coalescing off (ethtool -C)",
        "A workload-dependent trade-off: fewer interrupts and less CPU versus lower per-packet delay. The difference is small next to internet round-trip times on most systems and doesn't touch bufferbloat.",
    ),
    (
        "Energy-Efficient Ethernet off (ethtool --set-eee)",
        "The link wakes in microseconds. Turning it off can help if the link drops or renegotiates; it isn't a bufferbloat fix.",
    ),
    (
        "Bigger NIC rings, flow control, offloads off (ethtool -G/-A/-K)",
        "Adapter-level trade-offs, not bufferbloat fixes. Larger rings mainly matter when the adapter reports dropped packets. GridLock doesn't measure their effect.",
    ),
    (
        "\"Fastest\" DNS server",
        "DNS affects how quickly a name is looked up when a connection opens, not the round trip of an established game connection.",
    ),
    (
        "DSCP / \"QoS priority\" for games",
        "ISPs usually reset these markings. They only help if your own router runs a DSCP-aware shaper (for example CAKE diffserv).",
    ),
];

fn myths_card(ui: &mut Ui) {
    Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::CollapsingHeader::new(RichText::new(format!("Common \"lower your ping\" tweaks   {} not applied here", MYTHS.len())).strong().color(TEXT)).id_salt("myths").default_open(false).show(ui, |ui| {
            sub(ui, "These appear in many guides. GridLock doesn't apply them as latency fixes: none of them addresses bufferbloat, and this test can't show their effect, if any, on your games.");
            for (name, why) in MYTHS {
                row(ui, name, why, |ui| {
                    tag(ui, "not a bufferbloat fix", TEXT3);
                });
            }
        });
    });
}
