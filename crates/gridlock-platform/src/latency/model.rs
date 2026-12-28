//! The evidence rules the Network & Latency page applies to results (legacy
//! `latencyModel.ts` plus the page's suggestion builder), on the JSON the
//! test returns so the UI and the saved history share one shape.
//!
//! Three questions are kept apart on purpose:
//!   • Is this result current evidence? (schema; older saves are legacy)
//!   • What does it support? (verdict; a good grade is only "low at the speed
//!     reached", never proof the line was full)
//!   • Is a figure fit to SIZE a change? (only a valid direction's own goodput,
//!     recent, on the connection in use now)

use serde::Serialize;
use serde_json::{Value, json};

/// A measurement older than this doesn't size a limit: connections change.
pub const SIZING_MAX_AGE_MS: i64 = 60 * 60 * 1000;

fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite())
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

pub fn fmt(v: f64) -> String {
    if v.abs() < 10.0 { format!("{v:.1}") } else { format!("{}", v.round()) }
}

pub fn fmt_opt(v: Option<f64>) -> String {
    v.map(fmt).unwrap_or_else(|| "—".into())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn is_current(r: &Value) -> bool {
    r["schema"].as_u64().unwrap_or(0) >= super::SCHEMA as u64
}

/// What a saved result supports. Anything without the current schema is legacy.
pub fn verdict_of(r: &Value) -> Option<&'static str> {
    if !r.is_object() {
        return None;
    }
    if !is_current(r) {
        return Some("legacy");
    }
    if text(&r["grade"]).is_none() || r["incomplete"].as_bool().unwrap_or(false) {
        return Some("incomplete");
    }
    Some(match r["verdict"].as_str() {
        Some("delay") => "delay",
        Some("low_at_load") => "low_at_load",
        Some("provisional") => "provisional",
        _ => "incomplete",
    })
}

pub fn is_graded(v: Option<&str>) -> bool {
    matches!(v, Some("delay" | "low_at_load" | "provisional"))
}

/// The live route now and the clock, for sizing.
#[derive(Clone, Copy)]
pub struct Sizing<'a> {
    pub live: &'a Value,
    pub now_ms: i64,
}

/// Same connection, as far as GridLock can tell: adapter name + hardware,
/// medium, Wi-Fi band and VPN state all match.
pub fn same_path(a: &Value, b: &Value) -> bool {
    if !a.is_object() || !b.is_object() {
        return false;
    }
    a["adapter"] == b["adapter"]
        && a["adapter_desc"] == b["adapter_desc"]
        && a["medium"] == b["medium"]
        && a["vpn"].as_bool().unwrap_or(false) == b["vpn"].as_bool().unwrap_or(false)
        && (a["medium"] != "wifi" || a["band"] == b["band"])
}

/// Why a result may NOT size a limit right now (None = it may).
pub fn sizing_block(r: &Value, ctx: Sizing) -> Option<String> {
    if !r.is_object() || !is_current(r) {
        return None;
    }
    let fin = r["finished_at"].as_i64().unwrap_or(0);
    let age = ctx.now_ms - fin * 1000;
    if fin <= 0 || !(-60_000..=SIZING_MAX_AGE_MS).contains(&age) {
        return Some("The last complete test is over an hour old. Run it again so the limit matches your connection now.".into());
    }
    if !ctx.live.is_object() {
        return Some("GridLock can't see which connection is in use right now, so it can't confirm the last test was on it. Refresh, or run the test again.".into());
    }
    if !same_path(&r["path"], ctx.live) {
        return Some(
            "The last test ran on a different connection (adapter, Wi-Fi band or VPN changed). Run the test again on this one.".into(),
        );
    }
    None
}

/// A speed fit to size an applied limit: current schema, a VALID direction,
/// and (with `ctx`) recent and on the live connection. `.1` = the load may
/// have fallen short, so the figure may underestimate the line.
pub fn sizing_mbps(r: &Value, dir: &str, ctx: Option<Sizing>) -> Option<(f64, bool)> {
    if !r.is_object() || !is_current(r) {
        return None;
    }
    if let Some(c) = ctx
        && sizing_block(r, c).is_some()
    {
        return None;
    }
    let d = &r[if dir == "down" { "down_load" } else { "up_load" }];
    if !d["valid"].as_bool().unwrap_or(false) {
        return None;
    }
    let m = num(&r[if dir == "down" { "down_mbps" } else { "up_mbps" }]).filter(|m| *m > 0.0)?;
    Some((m, d["doubts"].as_array().is_some_and(|a| !a.is_empty())))
}

/// Only "disabled" pins the receive window; the restricted levels still let it grow.
pub fn tcp_level_is_fixed_window(level: &str) -> bool {
    level.eq_ignore_ascii_case("disabled")
}

/// Per-connection TCP download ceiling (Mbit/s) with a fixed 64 KB window.
pub fn tcp_cap_mbps(rtt_ms: Option<f64>) -> Option<f64> {
    rtt_ms.filter(|r| r.is_finite() && *r > 0.0).map(|r| (65_535.0 * 8.0) / (r / 1000.0) / 1e6)
}

// History
pub fn history_entry(r: &Value) -> Value {
    let p = &r["path"];
    let v = verdict_of(r);
    let graded = is_graded(v);
    let loss: Vec<f64> = [("down_load", "download"), ("up_load", "upload")]
        .iter()
        .filter(|(l, _)| r[*l]["valid"].as_bool().unwrap_or(false))
        .filter_map(|(_, s)| num(&r[*s]["loss_pct"]))
        .collect();
    let errs = ["idle", "download", "upload", "down_load", "up_load"].iter().map(|k| r[*k]["errors"].as_u64().unwrap_or(0)).sum::<u64>();
    let t = r["finished_at"].as_i64().filter(|t| *t > 0).map(|t| t * 1000).unwrap_or_else(now_ms);
    json!({
        "t": t,
        "schema": r["schema"],
        "verdict": if v == Some("legacy") { Value::Null } else { json!(v) },
        "grade": if graded { r["grade"].clone() } else { Value::Null },
        "grade_p90": if graded { r["grade_p90"].clone() } else { Value::Null },
        "grade_is_bound": if graded { json!(r["grade_is_bound"].as_bool().unwrap_or(false)) } else { Value::Null },
        "incomplete": !graded,
        "down_added": r["down_added_ms"],
        "up_added": r["up_added_ms"],
        "idle": r["idle"]["p50"],
        "down_mbps": r["down_mbps"],
        "up_mbps": r["up_mbps"],
        "down_valid": r["down_load"]["valid"].as_bool().unwrap_or(false),
        "up_valid": r["up_load"]["valid"].as_bool().unwrap_or(false),
        "doubts": r["load_doubts"].as_array().map(|a| a.len()).unwrap_or(0),
        "bottleneck": r["bottleneck"],
        "loss": loss.iter().copied().reduce(f64::max),
        "errors": errs,
        "warnings": r["warnings"].as_array().map(|a| a.len()).unwrap_or(0),
        "colo": r["colo"],
        "server_ip": r["server_ip"],
        "gateway": r["gateway"],
        "adapter": p["adapter"],
        "adapter_desc": p["adapter_desc"],
        "medium": p["medium"],
        "band": p["band"],
        "vpn": if p.is_object() { json!(p["vpn"].as_bool().unwrap_or(false)) } else { Value::Null },
    })
}

/// How a saved entry should be shown: legacy entries keep their grade only as history.
pub fn history_verdict(h: &Value) -> &'static str {
    if !is_current(h) {
        return "legacy";
    }
    if h["incomplete"].as_bool().unwrap_or(false) || text(&h["grade"]).is_none() {
        return "incomplete";
    }
    match h["verdict"].as_str() {
        Some("delay") => "delay",
        Some("low_at_load") => "low_at_load",
        Some("provisional") => "provisional",
        _ => "incomplete",
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct PathComparison {
    /// same | different | unknown
    pub status: &'static str,
    pub differences: Vec<String>,
    pub unknown: Vec<String>,
}

/// Whether two runs went over the same path, from what was recorded. A known
/// difference wins; a missing field is "unknown", never "same"; two runs over
/// a VPN can't be shown to share the route behind it.
pub fn compare_paths(h: &Value, r: &Value) -> PathComparison {
    let mut differences = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut field = |label: &str, k: &str, diff: String| match (text(&h[k]), text(&r[k])) {
        (Some(a), Some(b)) if a != b => differences.push(diff),
        (Some(_), Some(_)) => {}
        _ => unknown.push(label.into()),
    };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    field("Cloudflare edge", "colo", format!("edge {} vs {}", s(&h["colo"]), s(&r["colo"])));
    field("test address", "server_ip", format!("test address {} vs {}", s(&h["server_ip"]), s(&r["server_ip"])));
    let ida = (text(&h["adapter"]), text(&h["adapter_desc"]));
    let idb = (text(&r["adapter"]), text(&r["adapter_desc"]));
    if let ((Some(a0), Some(a1)), (Some(b0), Some(b1))) = (ida, idb) {
        if a0 != b0 || a1 != b1 {
            differences.push("different adapter".into());
        }
    } else if let (Some(a), Some(b)) = (ida.1, idb.1)
        && a != b
    {
        differences.push("different adapter".into());
    } else {
        unknown.push("adapter".into());
    }
    let mut field = |label: &str, k: &str, diff: String| match (text(&h[k]), text(&r[k])) {
        (Some(a), Some(b)) if a != b => differences.push(diff),
        (Some(_), Some(_)) => {}
        _ => unknown.push(label.into()),
    };
    field("connection type", "medium", "different connection type".into());
    if h["medium"] == "wifi" && r["medium"] == "wifi" {
        field("Wi-Fi band", "band", format!("{} vs {}", s(&h["band"]), s(&r["band"])));
    }
    field("gateway", "gateway", format!("gateway {} vs {}", s(&h["gateway"]), s(&r["gateway"])));
    match (h["vpn"].as_bool(), r["vpn"].as_bool()) {
        (Some(a), Some(b)) if a != b => differences.push(if a { "over a VPN".into() } else { "without the VPN".into() }),
        (Some(true), Some(true)) => unknown.push("route behind the VPN".into()),
        (Some(_), Some(_)) => {}
        _ => unknown.push("VPN state".into()),
    }
    let status = if !differences.is_empty() {
        "different"
    } else if !unknown.is_empty() {
        "unknown"
    } else {
        "same"
    };
    PathComparison { status, differences, unknown }
}

/// Evidence that THIS run's load fell short: an earlier current-schema run
/// over the same path moved clearly more in a direction where both were valid.
pub fn capacity_doubts(r: &Value, hist: &[Value]) -> Vec<String> {
    if !is_current(r) {
        return Vec::new();
    }
    let me = history_entry(r);
    let mut out = Vec::new();
    for dir in ["down", "up"] {
        let Some((mine, _)) = sizing_mbps(r, dir, None) else { continue };
        let best = hist
            .iter()
            .filter(|h| h["t"] != me["t"] && is_current(h) && compare_paths(h, &me).status == "same")
            .filter(|h| h[format!("{dir}_valid")].as_bool().unwrap_or(false))
            .filter_map(|h| num(&h[format!("{dir}_mbps")]))
            .fold(0.0, f64::max);
        if best > mine * 1.5 {
            out.push(format!(
                "An earlier run over the same path reached {} Mbps {}; this one reached {} Mbps, so the line probably wasn't full this time.",
                fmt(best),
                if dir == "down" { "download" } else { "upload" },
                fmt(mine)
            ));
        }
    }
    out
}

/// The verdict to display: a "low at load" result that history contradicts is provisional.
pub fn shown_verdict(r: &Value, hist: &[Value]) -> (Option<&'static str>, Vec<String>) {
    let v = verdict_of(r);
    if matches!(v, None | Some("legacy" | "incomplete")) {
        return (v, Vec::new());
    }
    let mut doubts: Vec<String> =
        r["load_doubts"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    doubts.extend(capacity_doubts(r, hist));
    if v == Some("low_at_load") && !doubts.is_empty() {
        return (Some("provisional"), doubts);
    }
    (v, doubts)
}

// Connection identity
#[derive(Debug, Default)]
pub struct Identity {
    pub medium: Option<String>,
    /// "route" (live lookup) or "test" (the last test's route).
    pub source: Option<&'static str>,
    pub adapter: Option<String>,
    /// Only when the Wi-Fi interface IS the routed adapter.
    pub wifi: Value,
    pub other_wifi: bool,
    pub tested_elsewhere: Option<String>,
}

fn path_name(p: &Value) -> Option<String> {
    text(&p["adapter_desc"]).or_else(|| text(&p["adapter"])).map(str::to_string)
}

/// Connection type from the ROUTE (the adapter internet traffic actually
/// takes), never from "some Wi-Fi interface is connected".
pub fn connection_identity(d: &Value, r: &Value) -> Identity {
    let tested = if r.is_object() && is_current(r) { &r["path"] } else { &Value::Null };
    let route = &d["route"];
    let live = if text(&route["medium"]).is_some() { Some(route) } else { None };
    let base = live.or(if text(&tested["medium"]).is_some() { Some(tested) } else { None });
    let tested_elsewhere = match (live, path_name(tested)) {
        (Some(l), Some(t)) if path_name(l).is_some_and(|n| n != t) => Some(t),
        _ => None,
    };
    let medium = base.and_then(|b| text(&b["medium"])).map(str::to_string);
    Identity {
        source: if live.is_some() {
            Some("route")
        } else if base.is_some() {
            Some("test")
        } else {
            None
        },
        adapter: base
            .and_then(path_name)
            .or_else(|| text(&d["adapter"]["desc"]).or_else(|| text(&d["adapter"]["name"])).map(str::to_string)),
        wifi: if medium.as_deref() == Some("wifi") { d["wifi"].clone() } else { Value::Null },
        other_wifi: d["other_wifi_connected"].as_bool().unwrap_or(false) && medium.as_deref() != Some("wifi"),
        tested_elsewhere,
        medium,
    }
}

// Timeline
#[derive(Debug, Default)]
pub struct Timeline {
    pub end: f64,
    /// Upper edge of the scale (ms); answers above it are drawn at the edge AND listed in `overflow`.
    pub top: f64,
    /// Runs of consecutive answered probes; any non-answer breaks the line.
    pub segments: Vec<Vec<(f64, f64)>>,
    pub overflow: Vec<(f64, f64)>,
    pub lost: Vec<f64>,
    pub errors: Vec<f64>,
    pub skipped: Vec<f64>,
    pub max_answered: Option<f64>,
    pub partial_record: bool,
}

pub fn timeline(r: &Value) -> Timeline {
    let pts: Vec<(f64, Option<f64>, String)> = r["timeline"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    let v = num(&p[1]);
                    let kind = p[2].as_str().map(str::to_string).unwrap_or_else(|| if v.is_some() { "ok".into() } else { "lost".into() });
                    (p[0].as_f64().unwrap_or(0.0), v, kind)
                })
                .collect()
        })
        .unwrap_or_default();
    let phase_end = r["phases"].as_array().map(|a| a.iter().filter_map(|p| p["end_ms"].as_f64()).fold(1.0, f64::max)).unwrap_or(1.0);
    let end = phase_end.max(pts.last().map(|p| p.0).unwrap_or(0.0));
    let mut vals: Vec<f64> = pts.iter().filter(|p| p.2 == "ok").filter_map(|p| p.1).collect();
    vals.sort_by(f64::total_cmp);
    let p98 = vals.get(((vals.len() as f64 * 0.98).floor() as usize).min(vals.len().saturating_sub(1))).copied().unwrap_or(1.0);
    let mut out = Timeline {
        end,
        top: (p98 * 1.1).max(10.0),
        max_answered: vals.last().copied(),
        partial_record: !is_current(r),
        ..Default::default()
    };
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for (t, v, kind) in pts {
        if kind == "ok"
            && let Some(v) = v
        {
            cur.push((t, v));
            if v > out.top {
                out.overflow.push((t, v));
            }
            continue;
        }
        if !cur.is_empty() {
            out.segments.push(std::mem::take(&mut cur));
        }
        match kind.as_str() {
            "lost" => out.lost.push(t),
            "error" => out.errors.push(t),
            _ => out.skipped.push(t),
        }
    }
    if !cur.is_empty() {
        out.segments.push(cur);
    }
    out
}

// Things to try
/// The switch a suggestion carries. The page maps it onto the usual
/// preview → snapshot → apply flow (or the confirm dialog for actions).
#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    /// A catalog tweak; `on` = applied now.
    Tweak { id: &'static str, on: bool, disabled: Option<String> },
    /// A catalog lever applied at `arg`; `on` = in effect now.
    Lever { id: &'static str, on: bool, arg: Option<String>, disabled: Option<String> },
    /// The Windows upload throttle (action pair); `arg` = measured upload, whole Mbit/s.
    Action { on_id: &'static str, off_id: &'static str, on: bool, arg: Option<String>, disabled: Option<String> },
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub id: &'static str,
    /// high | medium | low
    pub impact: &'static str,
    pub title: String,
    pub desc: String,
    pub control: Option<Control>,
}

const RERUN: &str = "Re-run the test to see what it did. It only touches traffic from this PC; bufferbloat on the internet link itself is addressed with SQM on the router.";
pub const WHERE_CAVEAT: &str = "Routers answer ping at low priority, so the router timing is an indication, not proof.";

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// Suggestions from the live detection `d`, the last result `r` and the
/// shown verdict, ranked high → low (stable within a rank).
pub fn suggestions(d: &Value, r: &Value, medium: Option<&str>, verdict: Option<&str>, now: i64) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    let has_d = d["ok"].as_bool().unwrap_or(false);
    let sizing = Sizing { live: &d["route"], now_ms: now };
    let wifi = medium == Some("wifi");
    let delay = if verdict == Some("delay") && is_graded(verdict_of(r)) { Some(r) } else { None };
    let added = |k: &str| delay.and_then(|r| num(&r[k]));
    let (down_added, up_added) = (added("down_added_ms"), added("up_added_ms"));

    queue_fixes(&mut out, delay);
    if has_d && wifi {
        prefer_ethernet(&mut out, d);
    }
    if has_d {
        background_traffic(&mut out, d);
        if cfg!(windows) {
            update_download_cap(&mut out, d, r, sizing);
        }
    }
    if has_d && cfg!(windows) && (r.is_object() || d["qos"]["count"].as_u64().unwrap_or(0) > 0) {
        upload_throttle(&mut out, d, r, sizing, up_added);
    }
    if has_d && !cfg!(windows) && !d["route"].is_null() {
        cake_shaper(&mut out, d, r, sizing, up_added);
    }
    if has_d && wifi {
        wifi_power_saving(&mut out, d);
        isolated_spikes(&mut out, r);
    }
    if has_d {
        downloads_during_play(&mut out, down_added);
    }
    if has_d
        && cfg!(windows)
        && let Some(level) = text(&d["autotuning"])
    {
        tcp_autotuning(&mut out, d, r, level, down_added);
    }

    let rank = |i: &str| match i {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    out.sort_by_key(|s| rank(s.impact)); // stable: keeps insertion order within a rank
    out
}

/// A queue building up under load: in the router or beyond, or on the home network.
fn queue_fixes(out: &mut Vec<Suggestion>, delay: Option<&Value>) {
    let added = |k: &str| delay.and_then(|r| num(&r[k]));
    let worst = added("down_added_ms").unwrap_or(0.0).max(added("up_added_ms").unwrap_or(0.0));
    let bottleneck = delay.and_then(|r| r["bottleneck"].as_str()).unwrap_or("");
    if delay.is_some() && matches!(bottleneck, "router" | "both" | "unknown") {
        out.push(Suggestion {
            id: "sqm",
            impact: "high",
            title: "Try Smart Queue Management (SQM) on your router".into(),
            desc: format!(
                "Your median latency rose by up to +{} ms under load. {}, which this PC can't reach. SQM with CAKE or FQ-CoDel is designed to keep that queue short and often cuts the added delay a lot; how much depends on the router and line, so re-test after turning it on. See the router steps below.",
                fmt(worst),
                if bottleneck == "router" {
                    "The router answered ping normally, so the queue was probably past it (router/modem uplink or ISP)"
                } else {
                    "Where the queue sits is less clear from this run, but on home connections it is usually at the router/modem or ISP"
                }
            ),
            control: None,
        });
    }
    if let Some(r) = delay
        && matches!(bottleneck, "lan" | "both")
    {
        out.push(Suggestion {
            id: "lan",
            impact: "high",
            title: "The delay likely builds up on your Wi-Fi/LAN link".into(),
            desc: format!(
                "Your router answered +{} ms slower under load{}. {WHERE_CAVEAT} If it repeats, try Ethernet, 5/6 GHz, moving closer to the router, or a router with airtime fairness.",
                fmt_opt(num(&r["gw_added_ms"])),
                text(&r["bottleneck_dir"]).map(|d| format!(" ({d})")).unwrap_or_default()
            ),
            control: None,
        });
    }
}

fn prefer_ethernet(out: &mut Vec<Suggestion>, d: &Value) {
    let w = &d["wifi"];
    let sig = w["signal_pct"].as_u64();
    let bits: Vec<String> = [text(&w["band"]).map(str::to_string), sig.map(|s| format!("signal {s}%"))].into_iter().flatten().collect();
    let mut tips = vec!["Ethernet avoids Wi-Fi contention and retries, a common source of spikes".to_string()];
    if w["band"] == "2.4 GHz" {
        tips.push("if you must stay on Wi-Fi, 5 or 6 GHz is usually less congested than 2.4 GHz".into());
    }
    if sig.is_some_and(|s| s < 60) {
        tips.push("a weak signal tends to mean retries and spikes; move closer or add an access point".into());
    }
    out.push(Suggestion {
        id: "ethernet",
        impact: "high",
        title: format!(
            "Internet traffic goes over Wi-Fi{}. Consider Ethernet for games",
            if bits.is_empty() { String::new() } else { format!(" ({})", bits.join(", ")) }
        ),
        desc: format!("{}. How much Wi-Fi adds varies a lot by home; compare a test on each.", tips.join("; ")),
        control: None,
    });
}

fn background_traffic(out: &mut Vec<Suggestion>, d: &Value) {
    let bg = num(&d["rx_bps"]).map(|rx| (rx + num(&d["tx_bps"]).unwrap_or(0.0)) / 1e6);
    let traffic_seen = bg.is_some_and(|b| b > 2.0);
    let do_active = d["do_active"].as_u64().unwrap_or(0);
    let bulk = strings(&d["bulk_apps"]);
    if traffic_seen || do_active > 0 {
        let mut parts = Vec::new();
        if let Some(b) = bg.filter(|_| traffic_seen) {
            parts.push(format!("{} Mbps of traffic measured on the adapter just now", fmt(b)));
        }
        if do_active > 0 {
            parts.push(format!("{do_active} Windows Update / Store download(s) in progress"));
        }
        if !bulk.is_empty() {
            parts.push(format!("running now: {}", bulk.join(", ")));
        }
        out.push(Suggestion {
            id: "bulk",
            impact: "high",
            title: "Something is using the network right now".into(),
            desc: format!(
                "{}. Some of this may be local (NAS, casting) rather than internet traffic. An app that fills the internet line fills the router queue too: pause it while gaming, or set its own limit to about 80–90% of your speed (Steam: Settings → Downloads → Limit bandwidth).",
                parts.join("; ")
            ),
            control: None,
        });
    } else if !bulk.is_empty() {
        out.push(Suggestion {
            id: "bulk",
            impact: "low",
            title: "Apps that often transfer in the background are running".into(),
            desc: format!(
                "Running now: {}. No significant traffic was measured just now{}, but if one starts a download or sync mid-game it can fill the router queue. Pause it or set its own bandwidth limit.",
                bulk.join(", "),
                if bg.is_none() { " (the adapter counters weren't readable)" } else { "" }
            ),
            control: None,
        });
    }
}

fn update_download_cap(out: &mut Vec<Suggestion>, d: &Value, r: &Value, sizing: Sizing) {
    let do_active = d["do_active"].as_u64().unwrap_or(0);
    let caps = &d["do_caps"];
    let do_on = !caps["background_kbps"].is_null() || !caps["foreground_kbps"].is_null();
    let down = sizing_mbps(r, "down", Some(sizing));
    let k = |v: &Value| v.as_u64().map(|x| x.to_string()).unwrap_or_else(|| "—".into());
    out.push(Suggestion {
        id: "do_cap",
        impact: if do_active > 0 { "high" } else { "medium" },
        title: "Cap Windows Update and Store downloads".into(),
        desc: if do_on {
            format!("Delivery Optimization is capped at {} KB/s background / {} KB/s foreground. Turn off to restore the previous setting.", k(&caps["background_kbps"]), k(&caps["foreground_kbps"]))
        } else {
            format!(
                "Limits Delivery Optimization to 80% of the download speed GridLock's last valid test reached{}, so Windows updates can't fill the line mid-game. From one run, so it may be below your real speed{}; updates still download, just slower. {RERUN}",
                down.map(|(m, _)| format!(" ({} Mbps)", fmt(m * 0.8))).unwrap_or_default(),
                if down.is_some_and(|d| d.1) { ", and that run's load was in doubt" } else { "" }
            )
        },
        control: Some(Control::Lever {
            id: "win.latency.do-cap",
            on: do_on,
            arg: down.map(|(m, _)| format!("{}", m.round().clamp(1.0, 10_000.0) as u32)),
            disabled: (!do_on && down.is_none()).then(|| {
                sizing_block(r, sizing).unwrap_or_else(|| "Run a complete latency test first so the cap can be sized from a valid measurement of GridLock's own download.".into())
            }),
        }),
    });
}

fn upload_throttle(out: &mut Vec<Suggestion>, d: &Value, r: &Value, sizing: Sizing, up_added: Option<f64>) {
    let qos_on = d["qos"]["count"].as_u64().unwrap_or(0) > 0;
    let up = sizing_mbps(r, "up", Some(sizing));
    let running = strings(&d["qos_running"]);
    let n = running.len().max(1) as f64;
    let covered = if qos_on { strings(&d["qos"]["apps"]) } else { running.clone() };
    out.push(Suggestion {
        id: "qos_upload",
        impact: if up_added.unwrap_or(0.0) >= 30.0 { "medium" } else { "low" },
        title: "Throttle this PC's bulk uploaders".into(),
        desc: if qos_on {
            format!(
                "Windows QoS policies set an upload limit of {} Mbps each for {} (the policy reads back as set; GridLock can't observe the pacing on the wire). Removed automatically when Windows restarts. {RERUN}",
                fmt_opt(num(&d["qos"]["bps"]).map(|b| b / 1e6)),
                if covered.is_empty() { format!("{} app(s)", d["qos"]["count"]) } else { covered.join(", ") }
            )
        } else if !running.is_empty() {
            format!(
                "Uses Windows policy-based QoS on the bulk uploaders running now ({}), sharing one budget of 85% of the upload speed GridLock's last valid test reached{}{}. It doesn't cover other devices or apps started later, and lasts until Windows restarts. {RERUN}",
                running.join(", "),
                up.map(|(m, _)| format!(": about {} Mbps each", fmt(m * 0.85 / n))).unwrap_or_default(),
                if up.is_some_and(|u| u.1) { " (that run's load was in doubt, so this may be low)" } else { "" }
            )
        } else {
            "None of the bulk uploaders this covers (OBS, OneDrive, Dropbox, Google Drive, torrent clients, Backblaze) is running right now, so there is nothing to throttle.".into()
        },
        control: Some(Control::Action {
            on_id: "win.latency.qos-on",
            off_id: "win.latency.qos-off",
            on: qos_on,
            arg: up.map(|(m, _)| format!("{}", m.round().clamp(1.0, 10_000.0) as u32)),
            disabled: if !qos_on && running.is_empty() {
                Some("None of the listed bulk uploaders is running.".into())
            } else if !qos_on && up.is_none() {
                Some(sizing_block(r, sizing).unwrap_or_else(|| "Run a complete latency test first so the throttle can be sized from a valid measurement of GridLock's own upload.".into()))
            } else {
                None
            },
        }),
    });
}

/// Linux: the same idea done on this PC's own egress queue.
fn cake_shaper(out: &mut Vec<Suggestion>, d: &Value, r: &Value, sizing: Sizing, up_added: Option<f64>) {
    let cur = d["qdisc"].as_str().unwrap_or("");
    let on = cur.starts_with("cake:");
    let up = sizing_mbps(r, "up", Some(sizing));
    let mbit = up.and_then(|(m, _)| super::detect::cake_mbit(m));
    out.push(Suggestion {
        id: "cake",
        impact: if up_added.unwrap_or(0.0) >= 30.0 { "medium" } else { "low" },
        title: "Shape this PC's uploads with CAKE".into(),
        desc: if on {
            format!("The CAKE queue is on {} at {} Mbit/s. Turn off to put the previous queue back. {RERUN}", text(&d["route"]["adapter"]).unwrap_or("the interface"), cur.trim_start_matches("cake:"))
        } else {
            format!(
                "Puts the CAKE queue on the interface that carries your internet traffic, limited to 90% of the upload speed GridLock's last valid test reached{}{}. This PC then holds its own upload queue instead of the router. It covers every app on this PC, not other devices, and lasts until a reboot. {RERUN}",
                mbit.map(|m| format!(" ({m} Mbit/s)")).unwrap_or_default(),
                if up.is_some_and(|u| u.1) { "; that run's load was in doubt, so this may be low" } else { "" }
            )
        },
        control: Some(Control::Lever {
            id: "linux.latency.cake",
            on,
            arg: mbit.map(|m| m.to_string()),
            disabled: (!on && mbit.is_none()).then(|| {
                sizing_block(r, sizing).unwrap_or_else(|| "Run a complete latency test first so the shaper can be sized from a valid measurement of GridLock's own upload.".into())
            }),
        }),
    });
}

fn wifi_power_saving(out: &mut Vec<Suggestion>, d: &Value) {
    if cfg!(windows) {
        if let (Some(ac), Some(dc)) = (d["wifi_power"]["ac"].as_u64(), d["wifi_power"]["dc"].as_u64()) {
            let on = ac == 0 && dc == 0;
            out.push(Suggestion {
                id: "wifi_power",
                impact: if on { "low" } else { "medium" },
                title: "Wi-Fi adapter power saving".into(),
                desc: if on {
                    "Your power plan runs the Wi-Fi adapter at Maximum Performance. Turn off to restore the previous setting.".into()
                } else {
                    format!("Power saving is set to level {ac} when plugged in and {dc} on battery (0 = Maximum Performance). Power-save naps can add wake-up delay and ping spikes on some adapters. The switch sets Maximum Performance for both. {RERUN}")
                },
                control: Some(Control::Tweak { id: "win.latency.wifi-power", on, disabled: None }),
            });
        }
    } else if let Some(ps) = d["wifi_power_save"].as_str() {
        let on = ps == "off";
        out.push(Suggestion {
            id: "wifi_power",
            impact: if on { "low" } else { "medium" },
            title: "Wi-Fi power saving".into(),
            desc: if on {
                "Power saving is off on the Wi-Fi interface. Turn off to put the driver's setting back.".into()
            } else {
                format!("Power saving is on for the Wi-Fi interface. Power-save naps can add wake-up delay and ping spikes on some adapters. The switch turns it off until you reconnect or restart. {RERUN}")
            },
            control: Some(Control::Tweak { id: "linux.latency.wifi-power", on, disabled: None }),
        });
    }
}

fn isolated_spikes(out: &mut Vec<Suggestion>, r: &Value) {
    let spikes = if r.is_object() && verdict_of(r) != Some("legacy") { r["isolated_spikes"].as_u64().unwrap_or(0) } else { 0 };
    if spikes >= 2 {
        out.push(Suggestion {
            id: "scan",
            impact: "medium",
            title: format!("Your last test showed {spikes} short, isolated ping spikes"),
            desc: if cfg!(windows) {
                "One possible cause on Wi-Fi is Windows scanning for other networks in the background (reported often on Intel adapters). If the spikes keep coming back, try closing the Wi-Fi network list, turning off Location if unused, and setting the adapter's \"Roaming Aggressiveness\" to Lowest on a single-router home (Device Manager → adapter → Advanced), then re-run the test.".into()
            } else {
                "One possible cause on Wi-Fi is background scanning for other networks or access points. If the spikes keep coming back, close open network lists, and on a single-router home pin the connection to your router's BSSID (NetworkManager: connection → Wi-Fi → BSSID), then re-run the test.".into()
            },
            control: None,
        });
    }
}

fn downloads_during_play(out: &mut Vec<Suggestion>, down_added: Option<f64>) {
    let down_bloat = down_added.is_some_and(|a| a >= 30.0);
    out.push(Suggestion {
        id: "ingame_dl",
        impact: if down_bloat { "medium" } else { "low" },
        title: "Lag when the action starts? Check for downloads during play".into(),
        desc: format!(
            "Some games download while you play, and so do launchers.{} Call of Duty's on-demand texture streaming (a graphics setting in recent titles) downloads textures mid-match, and Battle.net, Steam or Epic may patch in the background. To check, {} while playing: if the game or a launcher is receiving a lot of data when the lag hits, that's the likely cause. Turn the streaming setting off or pause the launcher first{}.",
            if down_bloat { format!(" Your last test added +{} ms while downloading, so a download during a match can lag the game the same way.", fmt(down_added.unwrap_or(0.0))) } else { String::new() },
            if cfg!(windows) { "open Resource Monitor (Win+R → resmon → Network → Network Activity)" } else { "watch per-app traffic (nethogs, or your desktop's System Monitor)" },
            if cfg!(windows) { "; the TCP download cap below is the blunt fallback" } else { "" }
        ),
        control: None,
    });
}

fn tcp_autotuning(out: &mut Vec<Suggestion>, d: &Value, r: &Value, level: &str, down_added: Option<f64>) {
    let capped = d["autotuning_capped"].as_bool().unwrap_or(false);
    let rtt = if r.is_object() { num(&r["idle"]["p50"]) } else { None };
    let down_bloat = down_added.is_some_and(|a| a >= 30.0);
    let example = match tcp_cap_mbps(rtt) {
        Some(cap) => format!(
            "For example, at the {} ms GridLock measured to Cloudflare's edge, one connection would top out near {} Mbps",
            fmt_opt(rtt),
            fmt(cap)
        ),
        None => "For example, at 25 ms one connection would top out near 21 Mbps".into(),
    };
    let limits = "Several connections add up, a server farther away is slower and a nearer one faster, apps that set their own receive buffers ignore it, and QUIC/UDP downloads (used by many browsers and some launchers) aren't affected at all";
    out.push(Suggestion {
        id: "tcp_autotune",
        impact: if down_bloat { "medium" } else { "low" },
        title: if capped { format!("TCP downloads are limited (auto-tuning \"{level}\")") } else { "Limit TCP downloads (turn off receive-window auto-tuning)".into() },
        desc: if capped {
            format!(
                "{} {limits}. That can lower how hard a download pushes while you play, at the cost of slower downloads on this PC; whether it actually helps your game depends on what is downloading. Switching off restores the level GridLock backed up. Re-run the test and compare the speed it reaches, not only the grade.",
                if tcp_level_is_fixed_window(level) {
                    format!("\"Disabled\" keeps each TCP connection's receive window at about 64 KB, so it moves at most ~64 KB per round trip. {example}.")
                } else {
                    format!("\"{level}\" still lets the receive window grow, just more slowly than \"normal\", so there is no fixed per-connection limit to quote.")
                }
            )
        } else {
            format!(
                "The \"low latency\" script trick: sets auto-tuning to \"disabled\", which keeps each TCP connection's receive window at about 64 KB (~64 KB per round trip). {example}. {limits}. So it can reduce how much a single TCP download competes with your game, but it can't guarantee the router queue stays short. It doesn't lower ping by itself (games mostly use UDP), and it slows TCP downloads on this PC. Your current level (\"{level}\") is backed up and restored exactly when you switch off. Router SQM manages the queue for every device without this trade-off. If the test grade improves after turning it on, check the speed beside it: less delay at a lower speed is a trade-off, not a fix."
            )
        },
        control: Some(Control::Tweak {
            id: "win.latency.autotune-cap",
            on: capped,
            disabled: d["autotuning_policy"].as_bool().unwrap_or(false).then(|| "A Windows Group Policy controls this setting on this PC.".into()),
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(down: f64, valid: bool, finished_at: i64) -> Value {
        json!({ "schema": super::super::SCHEMA, "ok": true, "finished_at": finished_at, "grade": "A", "grade_p90": "B",
            "verdict": "low_at_load", "down_mbps": down, "up_mbps": 20.0, "idle": { "p50": 12.0 },
            "download": { "loss_pct": 0.0 }, "upload": { "loss_pct": 0.5 },
            "down_load": { "valid": valid, "doubts": [] }, "up_load": { "valid": true, "doubts": ["x"] },
            "colo": "AMS", "server_ip": "1.1.1.1", "gateway": "192.168.1.1",
            "path": { "adapter": "eth0", "adapter_desc": "r8169", "medium": "ethernet", "vpn": false },
            "timeline": [[0, 10.0, "ok"], [100, null, "lost"], [200, 12.0, "ok"], [300, 200.0, "ok"]],
            "phases": [{ "name": "idle", "start_ms": 0, "end_ms": 400 }], "warnings": [] })
    }

    #[test]
    fn verdicts_and_sizing() {
        let now = 1_000_000_000_000;
        let r = result(100.0, true, now / 1000 - 60);
        assert_eq!(verdict_of(&r), Some("low_at_load"));
        assert_eq!(verdict_of(&json!({ "grade": "A" })), Some("legacy"));
        let live = r["path"].clone();
        let ctx = Sizing { live: &live, now_ms: now };
        assert_eq!(sizing_mbps(&r, "down", Some(ctx)), Some((100.0, false)));
        assert_eq!(sizing_mbps(&r, "up", Some(ctx)), Some((20.0, true)));
        // Too old, or another adapter: no sizing.
        let old = result(100.0, true, now / 1000 - 7200);
        assert!(sizing_mbps(&old, "down", Some(ctx)).is_none());
        let wifi = json!({ "adapter": "wlan0", "medium": "wifi", "vpn": false });
        assert!(sizing_block(&r, Sizing { live: &wifi, now_ms: now }).unwrap().contains("different connection"));
        assert!(sizing_mbps(&result(100.0, false, now / 1000), "down", None).is_none());
        // History contradicting a "low at load" result makes it provisional.
        let mut h = history_entry(&result(300.0, true, now / 1000 - 600));
        h["t"] = json!(1);
        let (v, doubts) = shown_verdict(&r, &[h]);
        assert_eq!(v, Some("provisional"));
        assert!(doubts.iter().any(|d| d.contains("300 Mbps download")));
    }

    #[test]
    fn path_comparison_rules() {
        let a = history_entry(&result(100.0, true, 1));
        assert_eq!(compare_paths(&a, &a).status, "same");
        let mut b = a.clone();
        b["adapter"] = json!("eth1");
        assert_eq!(compare_paths(&b, &a).differences, vec!["different adapter".to_string()]);
        let mut c = a.clone();
        c["colo"] = Value::Null;
        assert_eq!(compare_paths(&c, &a).status, "unknown");
        let mut v = a.clone();
        v["vpn"] = json!(true);
        let mut v2 = v.clone();
        v2["t"] = json!(5);
        assert_eq!(compare_paths(&v, &v2).unknown, vec!["route behind the VPN".to_string()]);
    }

    #[test]
    fn timeline_breaks_at_gaps() {
        let t = timeline(&result(100.0, true, 1));
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.lost, vec![100.0]);
        assert_eq!(t.end, 400.0);
        assert!(t.overflow.is_empty() || t.overflow[0].1 == 200.0);
        assert_eq!(tcp_cap_mbps(Some(25.0)).map(|m| m.round()), Some(21.0));
    }

    #[test]
    fn suggestions_rank_and_size() {
        let now = 1_000_000_000_000;
        let r = result(100.0, true, now / 1000 - 60);
        let d = json!({ "ok": true, "route": r["path"], "rx_bps": 4e6, "tx_bps": 0, "bulk_apps": ["steam"], "qos_running": [], "qdisc": "fq_codel", "do_caps": {} });
        let s = suggestions(&d, &r, Some("ethernet"), Some("low_at_load"), now);
        assert_eq!(s[0].id, "bulk");
        assert!(s.windows(2).all(|w| (w[0].impact == "high") >= (w[1].impact == "high")));
        #[cfg(not(windows))]
        {
            let cake = s.iter().find(|x| x.id == "cake").unwrap();
            assert_eq!(cake.control, Some(Control::Lever { id: "linux.latency.cake", on: false, arg: Some("18".into()), disabled: None }));
        }
        #[cfg(windows)]
        {
            let cap = s.iter().find(|x| x.id == "do_cap").unwrap();
            assert!(matches!(&cap.control, Some(Control::Lever { arg: Some(a), .. }) if a == "100"));
        }
    }
}
