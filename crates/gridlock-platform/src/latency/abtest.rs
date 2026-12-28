//! The game-path A/B comparison (legacy `gamePathModel.ts`).
//!
//! Rounds alternate in an ABBA order (A B B A A B …). Each consecutive pair
//! holds one A and one B, so slow drift (evening congestion, a download
//! finishing) hits both conditions equally, and the user switches only every
//! other round. A difference counts as real only when EVERY pair agrees on
//! its direction AND it is larger than the spread between rounds of the same
//! condition. Otherwise it's "no clear difference", never a guess.
//!
//! A session is JSON: `{ target, ip, method, port, load, labels: {A, B},
//! pairs, rounds: [round + "cond"] }`, saved per user so a comparison
//! survives closing the page.

use super::model::{fmt, same_path};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MIN_PAIRS: usize = 2;
pub const MAX_PAIRS: usize = 5;
/// Below this many pairs the outcome is labelled tentative.
pub const SOLID_PAIRS: usize = 3;

/// Condition of round `i` (0-based) in the ABBA order.
pub fn cond_at(i: usize) -> &'static str {
    let first_a = (i / 2).is_multiple_of(2);
    match (i.is_multiple_of(2), first_a) {
        (true, true) | (false, false) => "A",
        _ => "B",
    }
}

/// The user has to switch condition before round `i`.
pub fn switch_before(i: usize) -> bool {
    i > 0 && cond_at(i) != cond_at(i - 1)
}

pub fn total_rounds(s: &Value) -> usize {
    s["pairs"].as_u64().unwrap_or(0) as usize * 2
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let m = s.len() / 2;
    if s.len() % 2 == 1 { s[m] } else { (s[m - 1] + s[m]) / 2.0 }
}

pub fn median_of(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| median(v))
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn range(v: &[f64]) -> f64 {
    if v.len() < 2 { 0.0 } else { v.iter().copied().fold(f64::MIN, f64::max) - v.iter().copied().fold(f64::MAX, f64::min) }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct MetricRow {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub a: Vec<f64>,
    pub b: Vec<f64>,
    /// B − A for each pair, in order.
    pub deltas: Vec<f64>,
    /// Median of the deltas (B − A).
    pub effect: Option<f64>,
    /// Pairs whose delta has the effect's sign.
    pub agree: usize,
    /// Largest spread between rounds of the same condition.
    pub noise: f64,
    /// lower | higher | no_clear | unmeasurable
    pub verdict: &'static str,
    pub note: Option<String>,
}

const METRICS: &[(&str, &str, &str, f64)] = &[
    ("p50", "Median ping", "ms", 2.0),
    ("p90", "90th percentile", "ms", 2.0),
    ("jitter", "Jitter", "ms", 1.0),
    ("loss", "No answer", "%", 1.0),
];

fn value(r: &Value, k: &str) -> Option<f64> {
    let s = &r["stats"];
    let v = match k {
        "p50" | "p90" if s["at_least"][k].as_bool().unwrap_or(false) => None,
        "p50" | "p90" => s[k].as_f64(),
        "jitter" => s["jitter"].as_f64(),
        _ => s["loss_pct"].as_f64(),
    };
    v.filter(|x| x.is_finite())
}

fn metric_row(pairs: &[(&Value, &Value)], (key, label, unit, min): (&'static str, &'static str, &'static str, f64)) -> MetricRow {
    let mut row = MetricRow {
        key,
        label,
        unit,
        a: vec![],
        b: vec![],
        deltas: vec![],
        effect: None,
        agree: 0,
        noise: 0.0,
        verdict: "unmeasurable",
        note: None,
    };
    for (x, y) in pairs {
        let (ra, rb) = if x["cond"] == "A" { (x, y) } else { (y, x) };
        let (Some(va), Some(vb)) = (value(ra, key), value(rb, key)) else {
            row.note = Some(if key == "p90" {
                "Some rounds lost over 10% of probes, so their 90th percentile is only a lower bound.".into()
            } else {
                "Not every round has this figure.".into()
            });
            return row;
        };
        row.a.push(va);
        row.b.push(vb);
        row.deltas.push(vb - va);
    }
    if row.deltas.is_empty() {
        return row;
    }
    let effect = median(&row.deltas);
    row.effect = Some(effect);
    row.agree = row
        .deltas
        .iter()
        .filter(|d| {
            if effect < 0.0 {
                **d < 0.0
            } else if effect > 0.0 {
                **d > 0.0
            } else {
                false
            }
        })
        .count();
    row.noise = range(&row.a).max(range(&row.b));
    let clear = effect != 0.0 && row.agree == row.deltas.len() && effect.abs() >= min && effect.abs() > row.noise;
    row.verdict = match (clear, effect < 0.0) {
        (true, true) => "lower",
        (true, false) => "higher",
        _ => "no_clear",
    };
    if !clear {
        row.note = Some(if effect == 0.0 && row.deltas.iter().all(|d| *d == 0.0) {
            "The same in A and B.".into()
        } else if row.agree < row.deltas.len() {
            format!("The pairs disagree: B was {} in {} of {}.", if effect < 0.0 { "lower" } else { "higher" }, row.agree, row.deltas.len())
        } else if effect.abs() < min {
            format!("Under {min}{}: too small to tell apart from timing noise.", if unit == "%" { " percentage point" } else { " ms" })
        } else {
            format!(
                "Smaller than the spread between rounds of the same setup ({}{}).",
                fmt(row.noise),
                if unit == "%" { " points" } else { " ms" }
            )
        });
    }
    row
}

/// Settings GridLock records with each round (`detect::settings_snapshot`).
pub const SETTING_LABEL: &[(&str, &str)] = &[
    ("autotuning", "TCP auto-tuning"),
    ("do_background_kbps", "Delivery Optimization background cap (KB/s)"),
    ("do_foreground_kbps", "Delivery Optimization foreground cap (KB/s)"),
    ("qos_policies", "GridLock upload throttles"),
    ("wifi_power_ac", "Wi-Fi power saving, plugged in"),
    ("wifi_power_dc", "Wi-Fi power saving, on battery"),
    ("qdisc", "Upload queue (qdisc)"),
    ("wifi_power_save", "Wi-Fi power saving"),
];

fn shown_setting(v: &Value) -> String {
    match v {
        Value::Null => "unknown".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct SettingDiff {
    pub key: String,
    pub label: &'static str,
    pub a: String,
    pub b: String,
}

#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct Comparison {
    pub pairs_done: usize,
    /// collecting: < MIN_PAIRS; tentative: fewer than SOLID_PAIRS; solid: enough; blocked: not comparable.
    pub status: &'static str,
    pub blockers: Vec<String>,
    pub metrics: Vec<MetricRow>,
    pub cautions: Vec<String>,
    pub settings_diff: Vec<SettingDiff>,
    pub settings_note: Option<String>,
    /// GridLock's own background load per condition (mean Mbps), when one ran.
    pub throughput: Option<(f64, f64)>,
    /// Everything else on the adapter per condition (mean in+out Mbps).
    pub traffic: Option<(f64, f64)>,
}

pub fn compare(s: &Value) -> Comparison {
    let rounds: Vec<&Value> = s["rounds"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let mut out = Comparison { status: "collecting", ..Default::default() };
    let Some(first) = rounds.first().copied() else { return out };
    // Rounds must follow the ABBA order and measure the same thing.
    for (i, r) in rounds.iter().enumerate() {
        if r["cond"] != cond_at(i) {
            out.blockers.push(format!("Round {} ran as {} but the order needed {}.", i + 1, r["cond"].as_str().unwrap_or("?"), cond_at(i)));
        }
    }
    if rounds
        .iter()
        .any(|r| r["ip"] != first["ip"] || r["method"] != first["method"] || r["port"] != first["port"] || r["load"] != first["load"])
    {
        out.blockers.push("Not every round measured the same server the same way. Start a new comparison.".into());
    }
    if let Some(i) = rounds.iter().position(|r| !same_path(&r["path"], &first["path"]))
        && i > 0
    {
        out.blockers.push(format!(
            "Round {} ran over a different connection (adapter, Wi-Fi band or VPN changed), so it can't be compared with round 1.",
            i + 1
        ));
    }
    if first["path"]["adapter"].as_str().is_none_or(str::is_empty) && first["path"]["adapter_desc"].as_str().is_none_or(str::is_empty) {
        out.cautions
            .push("GridLock couldn't see which adapter carried the rounds, so it can't confirm they all used the same connection.".into());
    }
    let pairs: Vec<(&Value, &Value)> = rounds.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).collect();
    out.pairs_done = pairs.len();
    if !out.blockers.is_empty() {
        out.status = "blocked";
        return out;
    }
    if pairs.len() < MIN_PAIRS {
        return out;
    }
    out.status = if pairs.len() < SOLID_PAIRS { "tentative" } else { "solid" };
    let used: Vec<&Value> = pairs.iter().flat_map(|p| [p.0, p.1]).collect();
    let ra: Vec<&Value> = used.iter().copied().filter(|r| r["cond"] == "A").collect();
    let rb: Vec<&Value> = used.iter().copied().filter(|r| r["cond"] == "B").collect();
    out.metrics = METRICS.iter().map(|m| metric_row(&pairs, *m)).collect();

    let load = s["load"].as_str().unwrap_or("none");
    // Unequal background: a lower ping with less traffic isn't the change's
    // doing. GridLock's own load is compared separately, so it's taken out here.
    let traffic = |r: &Value| -> Option<f64> {
        Some((r["iface_in_mbps"].as_f64()? + r["iface_out_mbps"].as_f64()? - r["load_mbps"].as_f64().unwrap_or(0.0)).max(0.0))
    };
    if let (Some(ta), Some(tb)) =
        (ra.iter().map(|r| traffic(r)).collect::<Option<Vec<f64>>>(), rb.iter().map(|r| traffic(r)).collect::<Option<Vec<f64>>>())
    {
        let (a, b) = (mean(&ta), mean(&tb));
        out.traffic = Some((a, b));
        let hi = a.max(b);
        if hi >= 1.0 && a.min(b) / hi < 0.7 {
            out.cautions.push(format!(
                "The connection was busier during {} ({} Mbps on average in A, {} in B, traffic on the adapter{}). A ping difference may come from that, not from the change.",
                if a > b { "A" } else { "B" },
                fmt(a),
                fmt(b),
                if load == "none" { "" } else { " besides GridLock's load" }
            ));
        }
        if load == "none" && hi < 0.5 {
            out.cautions.push("Almost nothing else was using the connection, so this compares an idle line. To test while downloading, start the download before each round, or pick a GridLock background load.".into());
        }
    }
    if load != "none"
        && let (Some(ta), Some(tb)) = (
            ra.iter().map(|r| r["load_mbps"].as_f64()).collect::<Option<Vec<f64>>>(),
            rb.iter().map(|r| r["load_mbps"].as_f64()).collect::<Option<Vec<f64>>>(),
        )
    {
        let (a, b) = (mean(&ta), mean(&tb));
        out.throughput = Some((a, b));
        let hi = a.max(b);
        if hi > 0.0 && a.min(b) / hi < 0.8 {
            out.cautions.push(format!(
                "GridLock's background {load} ran {}% slower in {} ({} Mbps in A, {} in B). Lower ping at a lower speed is a trade-off, not a free win: less data queued because less was sent.",
                ((1.0 - a.min(b) / hi) * 100.0).round(),
                if a < b { "A" } else { "B" },
                fmt(a),
                fmt(b)
            ));
        }
    }
    let busy = used.iter().filter(|r| r["cpu_pct"].as_f64().unwrap_or(0.0) > 85.0).count();
    if busy > 0 {
        out.cautions.push(format!(
            "CPU averaged over 85% in {busy} round{}. A busy PC delays the probes themselves, which can look like network delay.",
            if busy > 1 { "s" } else { "" }
        ));
    }

    // What GridLock can see changed between A and B.
    let keys: BTreeSet<String> = used.iter().filter_map(|r| r["settings"].as_object()).flat_map(|o| o.keys().cloned()).collect();
    for (k, label) in SETTING_LABEL.iter().filter(|(k, _)| keys.contains(*k)) {
        let set = |rs: &[&Value]| -> Vec<String> {
            let mut v: Vec<String> = Vec::new();
            for r in rs {
                let s = shown_setting(&r["settings"][*k]);
                if !v.contains(&s) {
                    v.push(s);
                }
            }
            v
        };
        let (va, vb) = (set(&ra), set(&rb));
        if va.len() > 1 || vb.len() > 1 {
            out.cautions.push(format!(
                "{label} changed between rounds of the same setup ({}). Those rounds didn't all test the same thing.",
                if va.len() > 1 { format!("A: {}", va.join(", ")) } else { format!("B: {}", vb.join(", ")) }
            ));
        } else if va.first() != vb.first() {
            out.settings_diff.push(SettingDiff {
                key: (*k).into(),
                label,
                a: va.first().cloned().unwrap_or_default(),
                b: vb.first().cloned().unwrap_or_default(),
            });
        }
    }
    if out.settings_diff.is_empty() {
        out.settings_note = Some(format!(
            "GridLock saw no difference between A and B in the {} settings it tracks. That's expected if you changed something else (router, cable, game settings). If you didn't, A and B were the same, and any difference is noise.",
            if cfg!(windows) { "Windows" } else { "network" }
        ));
    }
    out
}

/// One-line outcome for the headline and the audit log.
pub fn headline(c: &Comparison, a: &str, b: &str) -> String {
    match c.status {
        "blocked" => return "These rounds can't be compared.".into(),
        "collecting" => return format!("Run at least {MIN_PAIRS} pairs to compare."),
        _ => {}
    }
    let clear: Vec<&MetricRow> =
        c.metrics.iter().filter(|m| matches!(m.key, "p50" | "p90") && matches!(m.verdict, "lower" | "higher")).collect();
    match clear.as_slice() {
        [] => format!("No clear difference in ping between {a} and {b}."),
        [x, y] if x.verdict != y.verdict => {
            format!("Mixed: {b}'s median ping was {} but its 90th percentile {} than {a}.", x.verdict, y.verdict)
        }
        [m, ..] => format!(
            "{b}: {} {} ms {} than {a}, in all {} pairs.",
            m.label.to_lowercase(),
            fmt(m.effect.unwrap_or(0.0).abs()),
            m.verdict,
            m.deltas.len()
        ),
    }
}

/// A new session from the setup form, or why it can't start.
pub fn new_session(target: &str, method: &str, port: Option<u16>, load: &str, a: &str, b: &str, pairs: usize) -> Result<Value, String> {
    let (a, b) = (a.trim(), b.trim());
    if target.trim().is_empty() {
        return Err("Enter the game server.".into());
    }
    if a.is_empty() || b.is_empty() || a == b {
        return Err("Give A and B different names.".into());
    }
    if !matches!(method, "icmp" | "tcp") || !matches!(load, "none" | "download" | "upload") || !(MIN_PAIRS..=MAX_PAIRS).contains(&pairs) {
        return Err("Unknown option.".into());
    }
    let clip = |s: &str| s.chars().take(40).collect::<String>();
    Ok(json!({ "target": target.trim(), "ip": null, "method": method, "port": if method == "tcp" { json!(port) } else { Value::Null },
        "load": load, "labels": { "A": clip(a), "B": clip(b) }, "pairs": pairs, "rounds": [] }))
}

/// Add a finished round to the session (or report why it wasn't kept).
pub fn add_round(s: &mut Value, round: &Value) -> Result<(), String> {
    let i = s["rounds"].as_array().map(|a| a.len()).unwrap_or(0);
    if !round["ok"].as_bool().unwrap_or(false) {
        return Err(if round["cancelled"].as_bool().unwrap_or(false) {
            "Round cancelled. Nothing was kept.".into()
        } else {
            round["error"].as_str().unwrap_or("The round could not run.").into()
        });
    }
    if round["problems"].as_array().is_some_and(|p| !p.is_empty()) {
        return Err(format!("Round {} ({}) wasn't kept.", i + 1, cond_at(i)));
    }
    if s["ip"].is_null() {
        s["ip"] = round["ip"].clone();
    }
    if s["port"].is_null() {
        s["port"] = round["port"].clone();
    }
    let mut r = round.clone();
    r["cond"] = json!(cond_at(i));
    if let Some(a) = s["rounds"].as_array_mut() {
        a.push(r);
    }
    Ok(())
}

/// Drop the last round (run with the wrong setup).
pub fn discard_last(s: &mut Value) {
    if let Some(a) = s["rounds"].as_array_mut() {
        a.pop();
        if a.is_empty() {
            s["ip"] = Value::Null;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(p50: f64, ip: &str, settings: Value) -> Value {
        json!({ "ok": true, "ip": ip, "method": "icmp", "port": null, "load": "none", "path": { "adapter": "eth0", "medium": "ethernet", "vpn": false },
            "stats": { "p50": p50, "p90": p50 + 5.0, "jitter": 1.0, "loss_pct": 0.0, "at_least": {} },
            "iface_in_mbps": 3.0, "iface_out_mbps": 1.0, "load_mbps": null, "cpu_pct": 10.0, "settings": settings, "problems": [] })
    }

    fn session(rounds: usize, a: f64, b: f64) -> Value {
        let mut s = new_session("game.example.net", "icmp", None, "none", "Before", "After", 3).unwrap();
        for i in 0..rounds {
            let v = if cond_at(i) == "A" { a + i as f64 * 0.2 } else { b };
            let q = if cond_at(i) == "A" { "fq_codel" } else { "cake:18" };
            add_round(&mut s, &round(v, "203.0.113.7", json!({ "qdisc": q }))).unwrap();
        }
        s
    }

    #[test]
    fn abba_order() {
        let order: String = (0..8).map(cond_at).collect();
        assert_eq!(order, "ABBAABBA");
        assert!(!switch_before(0) && switch_before(1) && !switch_before(2) && switch_before(3));
    }

    #[test]
    fn consistent_pairs_are_a_clear_change() {
        let s = session(6, 40.0, 25.0);
        let c = compare(&s);
        assert_eq!(c.status, "solid");
        assert_eq!(c.metrics[0].verdict, "lower");
        assert_eq!(c.settings_diff[0].a, "fq_codel");
        assert!(headline(&c, "Before", "After").starts_with("After: median ping 16 ms lower"));
        // One disagreeing pair: no clear difference.
        let mut s2 = s.clone();
        s2["rounds"][1]["stats"]["p50"] = json!(45.0);
        assert_eq!(compare(&s2).metrics[0].verdict, "no_clear");
        // A different server blocks the comparison.
        let mut s3 = s.clone();
        s3["rounds"][3]["ip"] = json!("198.51.100.1");
        assert_eq!(compare(&s3).status, "blocked");
        assert_eq!(compare(&session(2, 40.0, 25.0)).status, "collecting");
        // Discarding the only round forgets the pinned address.
        let mut one = session(1, 40.0, 25.0);
        discard_last(&mut one);
        assert!(one["ip"].is_null());
        assert!(new_session("x", "icmp", None, "none", "A", "A", 3).is_err());
    }
}
