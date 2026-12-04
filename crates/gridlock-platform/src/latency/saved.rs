//! Latency results and the A/B session kept on this PC (the legacy page kept
//! them in the webview's localStorage): the last result, the last 10 history
//! entries, and the running game-path comparison. Per user, in GridLock's data
//! folder (0700); in simulation under the fake root. Best-effort: a missing or
//! damaged file reads as empty, never as an error.

use super::{abtest, model};
use crate::Platform;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const HISTORY_MAX: usize = 10;
const RESULTS: &str = "latency.json";
const SESSION: &str = "gamepath-session.json";

fn path(p: &Platform, name: &str) -> Option<PathBuf> {
    if p.is_simulated() { Some(p.root().join(name)) } else { crate::user_data_dir().map(|d| d.join(name)) }
}

fn read(p: &Platform, name: &str) -> Value {
    path(p, name).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

fn write(p: &Platform, name: &str, v: &Value) -> Result<(), String> {
    let f = path(p, name).ok_or("no per-user data folder")?;
    let dir = f.parent().ok_or("no per-user data folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
}

/// A saved result has to look like one; anything else is dropped.
fn well_formed(r: &Value) -> bool {
    r["idle"].is_object() && r["timeline"].is_array() && r["phases"].is_array() && r["warnings"].is_array()
}

/// `{ last, history }` for the page.
pub fn load(p: &Platform) -> Value {
    let v = read(p, RESULTS);
    let last = if well_formed(&v["last"]) { v["last"].clone() } else { Value::Null };
    let history: Vec<Value> = v["history"]
        .as_array()
        .map(|a| a.iter().filter(|h| h["t"].is_i64() || h["t"].is_u64()).take(HISTORY_MAX).cloned().collect())
        .unwrap_or_default();
    json!({ "last": last, "history": history })
}

/// Keep a finished, successful result as the last one and at the head of the history.
pub fn record(p: &Platform, r: &Value) -> Result<(), String> {
    let cur = load(p);
    let mut history = vec![model::history_entry(r)];
    history.extend(cur["history"].as_array().cloned().unwrap_or_default());
    history.truncate(HISTORY_MAX);
    write(p, RESULTS, &json!({ "last": r, "history": history }))
}

pub fn clear_history(p: &Platform) -> Result<(), String> {
    let cur = load(p);
    write(p, RESULTS, &json!({ "last": cur["last"], "history": [] }))
}

/// The bufferbloat test plus bookkeeping: run, keep the result, and return
/// what the page shows (`last`, `history`, `error`, `audit`).
pub fn run_and_record(p: &Platform) -> Value {
    let r = if p.is_simulated() {
        json!({ "ok": false, "error": "The latency test needs a real network; it doesn't run in simulation." })
    } else {
        super::run()
    };
    let ok = r["ok"].as_bool().unwrap_or(false);
    let mut out;
    if ok {
        let _ = record(p, &r);
        out = load(p);
        let (verdict, _) = model::shown_verdict(&r, out["history"].as_array().map(|a| a.as_slice()).unwrap_or(&[]));
        let text = if !model::is_graded(verdict) {
            let reasons: Vec<String> = r["incomplete_reasons"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            format!(
                "Bufferbloat test incomplete, no grade: {}",
                if reasons.is_empty() { "load not established in both directions".into() } else { reasons.join(" ") }
            )
        } else {
            format!(
                "Bufferbloat grade {}{} median / {} p90 (+{} ms down, +{} ms up at {}/{} Mbps){}",
                r["grade"].as_str().unwrap_or("?"),
                if r["grade_is_bound"].as_bool().unwrap_or(false) { " or worse" } else { "" },
                r["grade_p90"].as_str().unwrap_or("?"),
                model::fmt_opt(r["down_added_ms"].as_f64()),
                model::fmt_opt(r["up_added_ms"].as_f64()),
                model::fmt_opt(r["down_mbps"].as_f64()),
                model::fmt_opt(r["up_mbps"].as_f64()),
                if verdict == Some("provisional") { ", provisional: the load may not have filled the line" } else { "" }
            )
        };
        let good = model::is_graded(verdict) && verdict != Some("provisional") && r["warnings"].as_array().is_none_or(|w| w.is_empty());
        out["audit"] = json!({ "text": text, "ok": good });
    } else {
        out = load(p);
        let cancelled = r["cancelled"].as_bool().unwrap_or(false);
        let msg =
            if cancelled { "Test cancelled.".to_string() } else { r["error"].as_str().unwrap_or("The test could not run.").to_string() };
        if !cancelled {
            out["audit"] = json!({ "text": msg, "ok": false });
        }
        out["error"] = json!(msg);
    }
    out
}

// ── Game-path session ────────────────────────────────────────

pub fn session(p: &Platform) -> Value {
    let s = read(p, SESSION);
    if s["rounds"].is_array() && s["labels"].is_object() && s["pairs"].is_u64() { s } else { Value::Null }
}

fn reply(p: &Platform, error: Option<String>, rejected: Vec<String>, audit: Option<(String, bool)>) -> Value {
    let mut v = json!({ "session": session(p), "error": error, "rejected": rejected });
    if let Some((text, ok)) = audit {
        v["audit"] = json!({ "text": text, "ok": ok });
    }
    v
}

/// Current session for the page.
pub fn gamepath_state(p: &Platform) -> Value {
    reply(p, None, Vec::new(), None)
}

/// Run the next round of the saved session and keep it if it's usable.
pub fn gamepath_round(p: &Platform) -> Value {
    let mut s = session(p);
    if s.is_null() {
        return reply(p, Some("No comparison is set up.".into()), Vec::new(), None);
    }
    if s["rounds"].as_array().map(|a| a.len()).unwrap_or(0) >= abtest::total_rounds(&s) {
        return reply(p, None, Vec::new(), None);
    }
    let target = s["ip"].as_str().or(s["target"].as_str()).unwrap_or("").to_string();
    let port = s["port"].as_u64().and_then(|x| u16::try_from(x).ok());
    let r = if p.is_simulated() {
        json!({ "ok": false, "error": "Game-path rounds need a real network; they don't run in simulation." })
    } else {
        super::gamepath::round(&target, s["method"].as_str().unwrap_or("icmp"), port, s["load"].as_str().unwrap_or("none"))
    };
    match abtest::add_round(&mut s, &r) {
        Ok(()) => {
            let saved = write(p, SESSION, &s).err();
            let done = s["rounds"].as_array().map(|a| a.len()).unwrap_or(0) == abtest::total_rounds(&s);
            let audit = done.then(|| {
                let c = abtest::compare(&s);
                let l = &s["labels"];
                (
                    format!(
                        "Game-path A/B ({}, {} pairs): {}",
                        s["target"].as_str().unwrap_or(""),
                        s["pairs"],
                        abtest::headline(&c, l["A"].as_str().unwrap_or("A"), l["B"].as_str().unwrap_or("B"))
                    ),
                    c.status != "blocked" && c.cautions.is_empty(),
                )
            });
            reply(p, saved.map(|e| format!("The round ran but couldn't be saved: {e}")), Vec::new(), audit)
        }
        Err(e) => {
            let rejected =
                r["problems"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            reply(p, Some(e), rejected, None)
        }
    }
}

/// Start a comparison and run round 1 (A).
pub fn gamepath_start(p: &Platform, s: Value) -> Value {
    if let Err(e) = write(p, SESSION, &s) {
        return reply(p, Some(format!("Couldn't save the comparison: {e}")), Vec::new(), None);
    }
    gamepath_round(p)
}

pub fn gamepath_discard(p: &Platform) -> Value {
    let mut s = session(p);
    if !s.is_null() {
        abtest::discard_last(&mut s);
        let _ = write(p, SESSION, &s);
    }
    gamepath_state(p)
}

pub fn gamepath_reset(p: &Platform) -> Value {
    if let Some(f) = path(p, SESSION) {
        let _ = std::fs::remove_file(f);
    }
    gamepath_state(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_round_trip_in_simulation() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        assert_eq!(load(&p)["history"].as_array().map(|a| a.len()), Some(0));
        let r = json!({ "schema": 2, "ok": true, "finished_at": 100, "grade": "A", "verdict": "delay", "idle": { "p50": 10.0 },
            "download": {}, "upload": {}, "timeline": [], "phases": [], "warnings": [], "path": { "adapter": "eth0" } });
        for i in 0..12 {
            let mut x = r.clone();
            x["finished_at"] = json!(100 + i);
            record(&p, &x).unwrap();
        }
        let v = load(&p);
        assert_eq!(v["history"].as_array().unwrap().len(), HISTORY_MAX);
        assert_eq!(v["history"][0]["t"], 111_000);
        assert_eq!(v["last"]["finished_at"], 111);
        clear_history(&p).unwrap();
        assert_eq!(load(&p)["history"].as_array().unwrap().len(), 0);
        assert_eq!(load(&p)["last"]["finished_at"], 111);
        // Session survives and resets.
        let s = abtest::new_session("203.0.113.7", "icmp", None, "none", "Before", "After", 2).unwrap();
        assert!(gamepath_start(&p, s)["error"].as_str().unwrap().contains("simulation"));
        assert_eq!(session(&p)["pairs"], 2);
        assert!(gamepath_reset(&p)["session"].is_null());
    }
}
