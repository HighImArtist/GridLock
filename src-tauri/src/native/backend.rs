//! The ONE bridge between the native UI and the system.
//!
//! Status per action:
//!   - registry writes  → REAL, via `crate::regcore::apply` (allowlist +
//!                         `watchdog` deny-list + elevation + typed write). HKLM
//!                         tweaks require an elevated process; the gate returns a
//!                         "run as administrator" message when not elevated.
//!   - power plan        → REAL, via the tauri-free `powercore::apply_profile`
//!                         (the same scheme switch the Tauri `apply_oc_profile`
//!                         performs). Restore capture is NOT layered here — the
//!                         native app has no Restore-Points panel yet (Phase 2b);
//!                         "Revert All" switches back to Balanced.
//! Not yet wired: restore-manifest capture (native has no Restore-Points panel
//! yet — Phase 2b). Tweaks stay reversible from the UI by writing the OFF value.

pub struct Outcome { pub ok: bool, pub msg: String }
impl Outcome {
    fn ok(m: impl Into<String>) -> Self { Self { ok: true, msg: m.into() } }
    fn err(m: impl Into<String>) -> Self { Self { ok: false, msg: m.into() } }
}

/// Apply/revert a single registry tweak for real (gated by regcore/watchdog).
pub fn apply_reg(key: &str, name: &str, value: &str, kind: &str) -> Outcome {
    let short = key.rsplit('\\').next().unwrap_or(key);
    match crate::regcore::apply(key, name, value, kind) {
        Ok(()) => Outcome::ok(format!("{short}\\{name} = {value}")),
        Err(e) => Outcome::err(e),
    }
}

/// Switch the Windows power plan for real via the shared tauri-free core.
/// `perf` → High Performance (boost), else Balanced (revert).
pub fn set_power(perf: bool) -> Outcome {
    match crate::powercore::apply_profile(if perf { "performance" } else { "balanced" }) {
        Ok(name) => Outcome::ok(format!("power plan → {name}")),
        Err(e) => Outcome::err(format!("power plan: {e}")),
    }
}
