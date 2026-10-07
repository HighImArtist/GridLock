// ════════════════════════════════════════════════════════════
// EULA / AT-YOUR-OWN-RISK FIRST-RUN GATE (P1b)
// ════════════════════════════════════════════════════════════
// GridLock writes to the registry, power policy, interrupt affinity and the GPU
// driver — all reversible (restore manifest), but all capable of making a machine
// behave oddly or trip an anti-cheat. Before ANY of that is reachable the user
// must read and accept an at-your-own-risk agreement ONCE per machine.
//
// Acceptance is recorded machine-wide in ProgramData (next to the restore
// manifest) so it survives app updates and is visible to the future gridlock-svc.
// The record is VERSION-STAMPED: bump EULA_VERSION when the terms in
// `src/shell/EulaGate.tsx` change materially and every user must re-accept.
// Unlike the restore manifest there is no first-write rule — the newest
// acceptance for the current version is authoritative.

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::restore;

/// Current terms version. **Keep in lockstep with `EULA_VERSION` in
/// `src/shell/EulaGate.tsx`** — bump BOTH together when the agreement text the
/// user reads changes materially, forcing a re-accept.
pub const EULA_VERSION: u32 = 1;

/// What the user agreed to, and when. `user` is recorded for provenance only.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Acceptance {
    version: u32,
    accepted_at: u64, // unix seconds
    user: String,
}

// ── Persistence location ─────────────────────────────────────
// Canonical store sits beside the restore manifest in ProgramData. An explicit
// override lets tests use a throwaway path (each test passes its own path to the
// helpers below, so there's no env-var race between parallel tests).
// ProgramData is SYSTEM/Administrators-only by inherited ACL once gridlock-svc
// (LocalSystem) creates it — deliberately so (S6: standard users must not be able
// to forge pending_revert.json). A NON-elevated GridLock therefore can't read or
// write the machine marker, which used to make the EULA Accept button silently
// fail. Consent is per-user anyway, so the fallback is a per-user marker in
// LOCALAPPDATA: status honors either location, accept writes the first one that
// works (machine-wide when elevated, per-user otherwise). Fail-closed either way.
fn marker_paths() -> Vec<PathBuf> {
    // Test builds only — in release an env-chosen path would let any caller skip
    // the gate and make the elevated app create directories wherever it points.
    if let Ok(p) = std::env::var("GRIDLOCK_EULA_PATH") {
        if cfg!(test) && !p.is_empty() {
            let pb = PathBuf::from(p);
            if let Some(parent) = pb.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            return vec![pb]; // test override: exactly this path, no fallback
        }
    }
    let user = std::env::var("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("GridLock").join("eula_accepted.json"));
    let mut v = vec![restore::data_dir().join("eula_accepted.json")];
    if let Ok(u) = user {
        v.push(u);
    }
    v
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── Pure, path-injectable core (so tests never touch the real ProgramData) ──
fn read_at(path: &Path) -> Option<Acceptance> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Atomic write: temp file + rename so a crash mid-write never leaves a torn
/// marker that could re-prompt (or worse, read as "accepted" half-written).
fn write_at(path: &Path, acc: &Acceptance) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(acc).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn status_multi(paths: &[PathBuf]) -> serde_json::Value {
    // Prefer a marker matching the CURRENT terms (from either store); otherwise
    // surface the newest stale one so the UI can say "re-accept required".
    let acc = paths
        .iter()
        .filter_map(|p| read_at(p))
        .max_by_key(|a| (a.version == EULA_VERSION, a.accepted_at));
    status_of(acc)
}

/// Try each store in order; first successful write wins (machine-wide when
/// elevated, per-user otherwise). Path-injectable for tests.
fn accept_multi(paths: &[PathBuf], acc: &Acceptance) -> Result<(), String> {
    let mut last_err = "no marker path available".to_string();
    for p in paths {
        match write_at(p, acc) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

#[cfg(test)] // single-path convenience used by the path-injectable tests
fn status_at(path: &Path) -> serde_json::Value {
    let acc = read_at(path);
    status_of(acc)
}

fn status_of(acc: Option<Acceptance>) -> serde_json::Value {
    let accepted_version = acc.as_ref().map(|a| a.version);
    json!({
        "ok": true,
        "current_version": EULA_VERSION,
        // Accepted only when the recorded version matches the CURRENT terms.
        "accepted": accepted_version == Some(EULA_VERSION),
        "accepted_version": accepted_version,
        "accepted_at": acc.as_ref().map(|a| a.accepted_at),
    })
}

// ── Tauri commands ───────────────────────────────────────────
/// Whether the current terms have been accepted (machine-wide or by this user).
#[tauri::command]
pub fn eula_status() -> serde_json::Value {
    status_multi(&marker_paths())
}

/// Record acceptance of the current terms. Newest-wins for the active version.
#[tauri::command]
pub fn eula_accept() -> serde_json::Value {
    let acc = Acceptance {
        version: EULA_VERSION,
        accepted_at: now_secs(),
        user: std::env::var("USERNAME").unwrap_or_default(),
    };
    match accept_multi(&marker_paths(), &acc) {
        Ok(()) => json!({ "ok": true, "version": EULA_VERSION, "accepted_at": acc.accepted_at }),
        Err(e) => json!({ "ok": false,
            "error": format!("Could not save your acceptance ({e}). Try restarting GridLock as administrator.") }),
    }
}

/// User declined — GridLock has touched nothing; exit cleanly.
#[tauri::command]
pub fn eula_decline() {
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each test uses a distinct temp file and calls the path-injectable core,
    // so there is no shared global state and no cross-test interference.
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("gridlock_eula_test_{name}.json"));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn fresh_machine_is_not_accepted() {
        let p = tmp("fresh");
        let s = status_at(&p);
        assert_eq!(s["accepted"], json!(false));
        assert_eq!(s["accepted_version"], json!(null));
        assert_eq!(s["current_version"], json!(EULA_VERSION));
    }

    #[test]
    fn accept_then_status_is_accepted_roundtrip() {
        let p = tmp("roundtrip");
        let acc = Acceptance { version: EULA_VERSION, accepted_at: 1_700_000_000, user: "t".into() };
        write_at(&p, &acc).unwrap();
        let s = status_at(&p);
        assert_eq!(s["accepted"], json!(true));
        assert_eq!(s["accepted_version"], json!(EULA_VERSION));
        assert_eq!(s["accepted_at"], json!(1_700_000_000u64));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn stale_version_forces_reaccept() {
        // A marker from an older terms version must NOT count as accepted today.
        let p = tmp("stale");
        let acc = Acceptance { version: EULA_VERSION.wrapping_sub(1), accepted_at: 1, user: String::new() };
        write_at(&p, &acc).unwrap();
        let s = status_at(&p);
        assert_eq!(s["accepted"], json!(false));
        assert_eq!(s["accepted_version"], json!(EULA_VERSION.wrapping_sub(1)));
        let _ = std::fs::remove_file(&p);
    }

    // Regression (non-elevated EULA accept): when the machine store is
    // unwritable (SYSTEM-owned ProgramData), accept must fall back to the next
    // store and status must honor a marker in EITHER location.
    #[test]
    fn accept_falls_back_when_primary_unwritable() {
        let blocker = tmp("blocker"); // plain FILE → using it as a directory fails
        std::fs::write(&blocker, b"x").unwrap();
        let unwritable = blocker.join("eula_accepted.json");
        let fallback = tmp("fallback");
        let paths = vec![unwritable.clone(), fallback.clone()];

        let acc = Acceptance { version: EULA_VERSION, accepted_at: 42, user: "t".into() };
        accept_multi(&paths, &acc).expect("fallback write must succeed");
        assert!(read_at(&unwritable).is_none(), "primary must not have been written");
        assert_eq!(status_multi(&paths)["accepted"], json!(true), "either store counts");

        // Both stores unwritable → honest error, never a false ok.
        let paths_bad = vec![unwritable.clone(), blocker.join("also_bad.json")];
        assert!(accept_multi(&paths_bad, &acc).is_err());

        let _ = std::fs::remove_file(&blocker);
        let _ = std::fs::remove_file(&fallback);
    }

    #[test]
    fn corrupt_marker_reads_as_not_accepted() {
        // A torn / hand-edited file must fail closed to "re-prompt", never crash.
        let p = tmp("corrupt");
        std::fs::write(&p, b"{ not valid json").unwrap();
        assert!(read_at(&p).is_none());
        assert_eq!(status_at(&p)["accepted"], json!(false));
        let _ = std::fs::remove_file(&p);
    }
}
