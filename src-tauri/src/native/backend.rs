//! The ONE bridge between the native UI and the system. Every action here is
//! REAL — nothing is simulated:
//!   - registry writes → `crate::regcore` (allowlist + `watchdog` deny-list +
//!                        elevation + typed write). HKLM tweaks need an elevated
//!                        process; the gate says "run as administrator" otherwise.
//!   - power plan      → the tauri-free `powercore` scheme switch (the same one
//!                        the Tauri `apply_oc_profile` performs).
//!
//! Reversibility: the native app has no Restore-Points manifest yet, so this
//! bridge records each value's ORIGINAL (first write wins, for this session)
//! before changing it, and `revert_reg` / `revert_power` put exactly that back —
//! deleting a value that didn't exist before — instead of writing a guessed
//! "off" value. Originals live in memory: a revert after restarting the native
//! app falls back to the tweak's OFF value.
use std::collections::HashMap;
use std::sync::Mutex;

pub struct Outcome { pub ok: bool, pub msg: String }
impl Outcome {
    fn ok(m: impl Into<String>) -> Self { Self { ok: true, msg: m.into() } }
    fn err(m: impl Into<String>) -> Self { Self { ok: false, msg: m.into() } }
}

/// (key, value name) → original value text (None = value didn't exist).
static ORIGINALS: Mutex<Option<HashMap<(String, String), Option<String>>>> = Mutex::new(None);
/// Power scheme GUID that was active before the first Boost.
static ORIGINAL_SCHEME: Mutex<Option<String>> = Mutex::new(None);

/// Current value of a registry tweak (decimal text for DWORDs), None if unset
/// or unreadable.
pub fn read_reg(key: &str, name: &str) -> Option<String> {
    crate::regcore::read_value(key, name).ok().flatten()
}

/// Apply a registry tweak for real, recording the original first. An original
/// that can't be read refuses the write (recording it as "absent" would make
/// revert delete a value that existed).
pub fn apply_reg(key: &str, name: &str, value: &str, kind: &str) -> Outcome {
    let short = key.rsplit('\\').next().unwrap_or(key);
    let id = (key.to_string(), name.to_string());
    {
        let mut g = ORIGINALS.lock().unwrap();
        let map = g.get_or_insert_with(HashMap::new);
        if !map.contains_key(&id) {
            match crate::regcore::read_value(key, name) {
                Ok(orig) => { map.insert(id, orig); }
                Err(e) => return Outcome::err(format!("couldn't back up {short}\\{name}: {e}")),
            }
        }
    }
    match crate::regcore::apply(key, name, value, kind) {
        Ok(()) => Outcome::ok(format!("{short}\\{name} = {value}")),
        Err(e) => Outcome::err(e),
    }
}

/// Undo a tweak: restore the recorded original (or delete the value if it
/// didn't exist). Without a recorded original, write `fallback_off`.
pub fn revert_reg(key: &str, name: &str, fallback_off: &str, kind: &str) -> Outcome {
    let short = key.rsplit('\\').next().unwrap_or(key);
    let id = (key.to_string(), name.to_string());
    let orig = ORIGINALS.lock().unwrap().as_mut().and_then(|m| m.remove(&id));
    let res = match &orig {
        Some(Some(v)) => crate::regcore::apply(key, name, v, kind).map(|_| format!("{short}\\{name} restored to {v}")),
        Some(None) => crate::regcore::delete_value(key, name).map(|_| format!("{short}\\{name} removed (wasn't set before)")),
        None => crate::regcore::apply(key, name, fallback_off, kind).map(|_| format!("{short}\\{name} = {fallback_off}")),
    };
    match res {
        Ok(m) => Outcome::ok(m),
        Err(e) => {
            // Keep the original so a retry (e.g. after elevating) still has it.
            if let Some(o) = orig {
                ORIGINALS.lock().unwrap().get_or_insert_with(HashMap::new).insert(id, o);
            }
            Outcome::err(e)
        }
    }
}

/// Switch to High Performance, remembering the plan that was active before.
pub fn boost_power() -> Outcome {
    {
        let mut g = ORIGINAL_SCHEME.lock().unwrap();
        if g.is_none() {
            *g = crate::powercore::get_active_scheme();
        }
    }
    match crate::powercore::apply_profile("performance") {
        Ok(name) => Outcome::ok(format!("power plan → {name}")),
        Err(e) => Outcome::err(format!("power plan: {e}")),
    }
}

/// Put back the plan that was active before `boost_power` (Balanced if unknown).
pub fn revert_power() -> Outcome {
    let orig = ORIGINAL_SCHEME.lock().unwrap().take();
    let res = match &orig {
        Some(g) => crate::powercore::set_active_scheme(g).map(|_| "power plan restored".to_string()),
        None => crate::powercore::apply_profile("balanced").map(|n| format!("power plan → {n}")),
    };
    match res {
        Ok(m) => Outcome::ok(m),
        Err(e) => {
            *ORIGINAL_SCHEME.lock().unwrap() = orig;
            Outcome::err(format!("power plan: {e}"))
        }
    }
}
