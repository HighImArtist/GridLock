// ════════════════════════════════════════════════════════════
// RESTORE MANIFEST — per-tweak backup of the ORIGINAL value, captured
// BEFORE any apply, restorable individually or as a full rollback.
// ════════════════════════════════════════════════════════════
// This is the foundation the whole OPTIMIZE subsystem stands on: no system
// change ships until its original can be recorded here first. Entries are
// DOMAIN-TAGGED so a change is reversible without re-running the app's apply
// logic — a registry value, a powrprof value-index, the active power scheme,
// an interrupt/affinity policy, or a BCD element each carry exactly what
// `restore_one` needs to put the world back.
//
// The store lives in ProgramData (machine-wide, non-roaming) so both the
// elevated app and the future gridlock-svc read/write one source of truth.
// Writes are atomic (temp file + rename) and serialised behind LOCK so a
// crash mid-write never leaves a torn manifest.
//
// Capture is FIRST-WRITE-WINS: re-applying a tweak never overwrites the true
// original. "Value did not exist before" is encoded as `original: None`, and
// its restore is a delete — so toggling a tweak that created a key fully
// reverses it.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE,
    REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
    RRF_NOEXPAND, RRF_RT_ANY,
};

// ── Persistence location ─────────────────────────────────────
static MANIFEST_PATH: Lazy<PathBuf> = Lazy::new(|| {
    // Tests use a throwaway path. TEST BUILDS ONLY: the release app runs elevated
    // with the user's environment (settable via HKCU\Environment), and restoring
    // from a manifest the user chose would be an arbitrary elevated write.
    #[cfg(test)]
    if let Ok(p) = std::env::var("GRIDLOCK_MANIFEST_PATH") {
        if !p.is_empty() {
            let pb = PathBuf::from(p);
            if let Some(parent) = pb.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            return pb;
        }
    }
    // Not %ProgramData% — see watchdog::program_data.
    let dir = crate::watchdog::program_data().join("GridLock");
    // Best-effort; a write failure later surfaces honestly to the caller.
    let _ = std::fs::create_dir_all(&dir);
    dir.join("restore_manifest.json")
});

// Guards the read-modify-write cycle in-process. Cross-process writes are
// rare (the app does one-shot applies; the service touches different domains)
// and each writer rewrites atomically, so last-atomic-write wins there.
static LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

/// The shared GridLock data directory (parent of the manifest). Other
/// subsystems (e.g. the PresentMon harness) drop their own files here so the
/// app and the service have one well-known, write-safe location.
pub fn data_dir() -> PathBuf {
    MANIFEST_PATH
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

// ── Schema ───────────────────────────────────────────────────
/// A captured original value, byte-exact so restore writes it back identically.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", content = "data")]
pub enum RegValue {
    Dword(u32),
    Sz(String),
    /// Any other REG_* type (binary, multi-sz, qword, expand-sz) — raw round trip.
    Raw { ty: u32, bytes: Vec<u8> },
}

/// What a single reversible change targets. Only `Registry` is wired in this
/// build; the other domains are recorded by later levers and their `revert`
/// arms are filled in as those modules land (systemshim / msimode / bcd).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "domain")]
pub enum RestoreTarget {
    Registry {
        key: String,
        name: String,
        /// None ⇒ the value did not exist before ⇒ restore = delete it.
        original: Option<RegValue>,
    },
    PowerValueIndex {
        sub_guid: String,
        setting_guid: String,
        original_ac: u32,
        original_dc: u32,
    },
    PowerActiveScheme {
        original_guid: String,
    },
    InterruptPolicy {
        instance_path: String,
        msi_supported_original: Option<u32>,
        device_policy_original: Option<u32>,
        assignment_set_override_original: Option<Vec<u8>>,
    },
    BcdElement {
        element: String,
        original: Option<String>,
    },
    /// An NVIDIA driver-profile (NVAPI DRS) 3D setting on the global base profile.
    /// `None` ⇒ the setting was at the driver default ⇒ restore = remove it
    /// (`drs_restore_default`); `Some(v)` ⇒ write the captured DWORD back.
    NvapiDrs {
        setting_id: u32,
        original: Option<u32>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ManifestEntry {
    pub id: String,
    pub label: String,
    pub captured_at: u64,
    pub target: RestoreTarget,
    pub reboot_to_revert: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Manifest {
    entries: Vec<ManifestEntry>,
}

// ── Identity (for first-write-wins) ──────────────────────────
// Identifies WHAT a target touches, independent of the captured value, so a
// second apply to the same place is recognised and skipped.
fn target_identity(t: &RestoreTarget) -> String {
    match t {
        RestoreTarget::Registry { key, name, .. } => {
            format!("reg|{}|{}", key.to_ascii_lowercase(), name.to_ascii_lowercase())
        }
        RestoreTarget::PowerValueIndex { sub_guid, setting_guid, .. } => {
            format!("pwr|{}|{}", sub_guid.to_ascii_lowercase(), setting_guid.to_ascii_lowercase())
        }
        RestoreTarget::PowerActiveScheme { .. } => "pwr|active-scheme".to_string(),
        RestoreTarget::InterruptPolicy { instance_path, .. } => {
            format!("irq|{}", instance_path.to_ascii_lowercase())
        }
        RestoreTarget::BcdElement { element, .. } => format!("bcd|{}", element.to_ascii_lowercase()),
        RestoreTarget::NvapiDrs { setting_id, .. } => format!("nvdrs|{setting_id:#010x}"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ── Disk I/O ─────────────────────────────────────────────────
fn read_disk() -> Manifest {
    match std::fs::read(&*MANIFEST_PATH) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => Manifest::default(),
    }
}

fn write_disk_atomic(m: &Manifest) -> Result<(), String> {
    let tmp = MANIFEST_PATH.with_extension("tmp");
    let data = serde_json::to_vec_pretty(m).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &data).map_err(|e| format!("write manifest: {e}"))?;
    std::fs::rename(&tmp, &*MANIFEST_PATH).map_err(|e| format!("commit manifest: {e}"))
}

// ── Public capture API (called from the apply path, before any write) ──
/// Record `target`'s original under `id` if not already captured. First-write-
/// wins: returns Ok without touching disk if an entry for the same target
/// identity exists. Best-effort by design — callers ignore the error so a
/// manifest hiccup never blocks an apply, but a failure is returned for logging.
pub fn capture(id: &str, label: &str, target: RestoreTarget, reboot: bool) -> Result<(), String> {
    let _g = LOCK.lock().map_err(|_| "manifest lock poisoned".to_string())?;
    let mut m = read_disk();
    let ident = target_identity(&target);
    if m.entries.iter().any(|e| target_identity(&e.target) == ident) {
        return Ok(());
    }
    m.entries.push(ManifestEntry {
        id: id.to_string(),
        label: label.to_string(),
        captured_at: now_secs(),
        target,
        reboot_to_revert: reboot,
    });
    write_disk_atomic(&m)
}

// ── Restore ──────────────────────────────────────────────────
fn revert_entry(e: &ManifestEntry) -> Result<(), String> {
    match &e.target {
        RestoreTarget::PowerActiveScheme { original_guid } => {
            crate::power::set_active_scheme(original_guid)
        }
        RestoreTarget::PowerValueIndex { sub_guid, setting_guid, original_ac, original_dc } => {
            crate::power::write_index(sub_guid, setting_guid, true, *original_ac)?;
            crate::power::write_index(sub_guid, setting_guid, false, *original_dc)?;
            Ok(())
        }
        RestoreTarget::Registry { key, name, original } => {
            reg_apply(key, name, original.as_ref())
        }
        RestoreTarget::NvapiDrs { setting_id, original } => match original {
            // Write the captured DWORD straight back to the base profile.
            Some(v) => crate::nvapi::drs_set(*setting_id, *v),
            // Was at the driver default ⇒ remove our override entirely.
            None => crate::nvapi::drs_restore_default(*setting_id),
        },
        // Put each Interrupt Management value back exactly (or delete the ones
        // that didn't exist before). `instance_path` is the …\Enum\<instance> key.
        RestoreTarget::InterruptPolicy {
            instance_path,
            msi_supported_original,
            device_policy_original,
            assignment_set_override_original,
        } => {
            let msi = format!("{instance_path}\\Device Parameters\\Interrupt Management\\MessageSignaledInterruptProperties");
            let aff = format!("{instance_path}\\Device Parameters\\Interrupt Management\\Affinity Policy");
            reg_apply(&msi, "MSISupported", msi_supported_original.map(RegValue::Dword).as_ref())?;
            reg_apply(&aff, "DevicePolicy", device_policy_original.map(RegValue::Dword).as_ref())?;
            reg_apply(&aff, "AssignmentSetOverride",
                assignment_set_override_original.as_ref().map(|b| RegValue::Raw { ty: REG_BINARY.0, bytes: b.clone() }).as_ref())
        }
        // Filled in as the bcd lever lands.
        _ => Err("restoring this change type is not supported in this build yet".to_string()),
    }
}

#[tauri::command]
pub async fn restore_one(id: String) -> serde_json::Value {
    crate::util::blocking(move || restore_one_sync(id)).await
}

pub(crate) fn restore_one_sync(id: String) -> serde_json::Value {
    let _g = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => return serde_json::json!({ "ok": false, "error": "manifest lock poisoned" }),
    };
    let mut m = read_disk();
    let (mut mine, mut keep): (Vec<ManifestEntry>, Vec<ManifestEntry>) =
        m.entries.into_iter().partition(|e| e.id == id);
    if mine.is_empty() {
        return serde_json::json!({ "ok": false, "error": "No backup found for this item." });
    }
    // Newest first so layered captures unwind in reverse order.
    mine.sort_by_key(|e| std::cmp::Reverse(e.captured_at));
    let mut restored = 0u32;
    let mut errors: Vec<String> = Vec::new();
    for e in mine {
        match revert_entry(&e) {
            Ok(()) => restored += 1,
            Err(err) => {
                errors.push(format!("{}: {}", e.label, err));
                keep.push(e); // leave failed entries in the manifest to retry
            }
        }
    }
    m.entries = keep;
    let _ = write_disk_atomic(&m);
    serde_json::json!({ "ok": errors.is_empty(), "restored": restored, "error": errors.join("; ") })
}

#[tauri::command]
pub async fn restore_all() -> serde_json::Value {
    crate::util::blocking(move || restore_all_sync()).await
}

fn restore_all_sync() -> serde_json::Value {
    let _g = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => return serde_json::json!({ "ok": false, "error": "manifest lock poisoned" }),
    };
    let mut m = read_disk();
    let mut all = std::mem::take(&mut m.entries);
    all.sort_by_key(|e| std::cmp::Reverse(e.captured_at));
    let total = all.len();
    let mut restored = 0u32;
    let mut keep: Vec<ManifestEntry> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for e in all {
        match revert_entry(&e) {
            Ok(()) => restored += 1,
            Err(err) => {
                errors.push(format!("{}: {}", e.label, err));
                keep.push(e);
            }
        }
    }
    m.entries = keep;
    let _ = write_disk_atomic(&m);
    serde_json::json!({
        "ok": errors.is_empty(),
        "restored": restored,
        "total": total,
        "error": errors.join("; "),
    })
}

#[tauri::command]
pub fn list_manifest() -> serde_json::Value {
    let m = read_disk();
    serde_json::json!({ "ok": true, "entries": m.entries })
}

// ── Native registry primitives (read original / write back / delete) ──
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn split_root(key: &str) -> Option<(HKEY, &str)> {
    if let Some(s) = key.strip_prefix("HKCU:\\") {
        Some((HKEY_CURRENT_USER, s))
    } else if let Some(s) = key.strip_prefix("HKLM:\\") {
        Some((HKEY_LOCAL_MACHINE, s))
    } else {
        None
    }
}

/// Read the CURRENT value of a registry value, byte-exact and type-preserving,
/// for capture-before-write. Returns None when the value does not exist (the
/// caller records that as "no original ⇒ restore deletes"). Uses a size probe
/// then a sized read so large binary originals round-trip without truncation.
/// RRF_NOEXPAND keeps REG_EXPAND_SZ unexpanded so restore writes the literal
/// original back.
pub fn reg_read_raw(key: &str, name: &str) -> Option<RegValue> {
    let (root, sub) = split_root(key)?;
    let sub_w = wide(sub);
    let name_w = wide(name);
    unsafe {
        let mut ty = REG_VALUE_TYPE(0);
        let mut size: u32 = 0;
        let probe = RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY | RRF_NOEXPAND,
            Some(&mut ty),
            None,
            Some(&mut size),
        );
        if probe != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let mut size2 = size;
        let read = RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY | RRF_NOEXPAND,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size2),
        );
        if read != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(size2 as usize);
        Some(match ty {
            REG_DWORD if buf.len() >= 4 => {
                RegValue::Dword(u32::from_le_bytes(buf[..4].try_into().ok()?))
            }
            REG_SZ | REG_EXPAND_SZ => {
                let units: Vec<u16> = buf
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                RegValue::Sz(String::from_utf16_lossy(&units))
            }
            other => RegValue::Raw { ty: other.0, bytes: buf },
        })
    }
}

/// Tri-state existence: lets a security caller fail *closed* instead of reading
/// a failed access as "absent". Present = read succeeded, Absent = the value (or
/// its key) is definitively not there (ERROR_FILE_NOT_FOUND), Error = any other
/// failure (access denied, hive unavailable) ⇒ "unknown, do not assume clean".
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum ValueProbe {
    Present,
    Absent,
    Error,
}

/// Lower-cased names of every direct subkey of `key`, or None if the key could
/// not be opened/enumerated (caller decides whether that is fatal — the
/// anti-cheat gate treats it as "unknown" and fails closed).
///
/// Exists because exact-name matching is brittle for vendors who version or
/// suffix their service key: Activision's Ricochet driver registers as
/// `atvi-randgrid_sr`, not `randgrid`. Enumerating once and substring-matching
/// survives that; a hardcoded name silently detects nothing.
pub fn reg_subkey_names(key: &str) -> Option<Vec<String>> {
    let (root, sub) = split_root(key)?;
    let sub_w = wide(sub);
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), None, KEY_READ, &mut h) != ERROR_SUCCESS {
            return None;
        }
        let mut names = Vec::new();
        // 256 UTF-16 units is the documented registry key-name ceiling (255 + NUL).
        let mut buf = [0u16; 256];
        let mut idx = 0u32;
        loop {
            let mut len = buf.len() as u32;
            let status = RegEnumKeyExW(
                h,
                idx,
                Some(windows::core::PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            );
            if status != ERROR_SUCCESS {
                break; // ERROR_NO_MORE_ITEMS, or a read failure — stop cleanly.
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase());
            idx += 1;
        }
        let _ = RegCloseKey(h);
        Some(names)
    }
}

/// Existence probe for a registry value that preserves *why* a read failed.
/// Same native `RegGetValueW` path as `reg_read_raw` but only inspects the
/// status code (no buffer), so it is cheap and never allocates.
pub fn reg_value_probe(key: &str, name: &str) -> ValueProbe {
    let Some((root, sub)) = split_root(key) else {
        return ValueProbe::Error;
    };
    let sub_w = wide(sub);
    let name_w = wide(name);
    unsafe {
        let mut ty = REG_VALUE_TYPE(0);
        let status = RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY | RRF_NOEXPAND,
            Some(&mut ty),
            None,
            None,
        );
        if status == ERROR_SUCCESS {
            ValueProbe::Present
        } else if status == ERROR_FILE_NOT_FOUND {
            ValueProbe::Absent
        } else {
            ValueProbe::Error
        }
    }
}

fn encode(v: &RegValue) -> (REG_VALUE_TYPE, Vec<u8>) {
    match v {
        RegValue::Dword(d) => (REG_DWORD, d.to_le_bytes().to_vec()),
        RegValue::Sz(s) => {
            let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            (REG_SZ, units.iter().flat_map(|u| u.to_le_bytes()).collect())
        }
        RegValue::Raw { ty, bytes } => (REG_VALUE_TYPE(*ty), bytes.clone()),
    }
}

/// Restore one registry value: write `val` back, or delete it when `val` is
/// None (the value did not exist before the tweak). Mirrors apply_registry's
/// create-or-open + set so it shares the exact native write semantics.
pub(crate) fn reg_apply(key: &str, name: &str, val: Option<&RegValue>) -> Result<(), String> {
    // Same boundary as apply_registry: the manifest is on disk, so a restore must
    // never be a way to write a key the app itself would refuse.
    if !crate::regcore::is_allowed(key) {
        return Err(format!("refused: {key} is outside GridLock's registry allowlist"));
    }
    if crate::watchdog::is_protected_reg_write(key, name) {
        return Err(format!("refused: {key}\\{name} is a protected key"));
    }
    let (root, sub) = split_root(key).ok_or("Unsupported registry root")?;
    let sub_w = wide(sub);
    let name_w = wide(name);
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegCreateKeyExW(
            root,
            PCWSTR(sub_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if status != ERROR_SUCCESS {
            return Err(format!("could not open key (error {})", status.0));
        }
        let res = match val {
            Some(v) => {
                let (ty, bytes) = encode(v);
                let r = RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, ty, Some(&bytes));
                if r != ERROR_SUCCESS {
                    Err(format!("write failed (error {})", r.0))
                } else {
                    Ok(())
                }
            }
            None => {
                let r = RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr()));
                if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                    Err(format!("delete failed (error {})", r.0))
                } else {
                    Ok(())
                }
            }
        };
        let _ = RegCloseKey(hkey);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test owns the process-global manifest path + the shared HKCU test key,
    // so parallel test threads never race them. HKCU needs no admin.
    #[test]
    fn capture_and_restore_roundtrip() {
        let tmp = std::env::temp_dir().join("gridlock_resttest_manifest.json");
        let _ = std::fs::remove_file(&tmp);
        std::env::set_var("GRIDLOCK_MANIFEST_PATH", &tmp);
        let key = "HKCU:\\Software\\GridLock\\__resttest__";
        let name = "Probe";

        // Clean slate: the probe value must not exist.
        let _ = reg_apply(key, name, None);
        assert!(reg_read_raw(key, name).is_none(), "precondition: value absent");

        // ── Case 1: value did NOT exist → restore must DELETE it ──
        let original = reg_read_raw(key, name); // None
        capture(
            "tw-a",
            "Tweak A",
            RestoreTarget::Registry { key: key.into(), name: name.into(), original },
            false,
        )
        .unwrap();
        reg_apply(key, name, Some(&RegValue::Dword(7))).unwrap(); // simulate apply
        assert!(matches!(reg_read_raw(key, name), Some(RegValue::Dword(7))));
        let r = restore_one_sync("tw-a".into());
        assert_eq!(r["ok"], serde_json::json!(true), "restore_one ok: {r}");
        assert!(reg_read_raw(key, name).is_none(), "absent original restores to deleted");

        // ── Case 2: value existed → restore writes the TRUE original back ──
        reg_apply(key, name, Some(&RegValue::Dword(3))).unwrap(); // pre-existing
        let original = reg_read_raw(key, name); // Some(3)
        assert!(matches!(original, Some(RegValue::Dword(3))));
        capture(
            "tw-b",
            "Tweak B",
            RestoreTarget::Registry { key: key.into(), name: name.into(), original },
            false,
        )
        .unwrap();
        reg_apply(key, name, Some(&RegValue::Dword(99))).unwrap(); // apply
        // First-write-wins: a second capture must NOT overwrite original (3).
        capture(
            "tw-b",
            "Tweak B",
            RestoreTarget::Registry {
                key: key.into(),
                name: name.into(),
                original: Some(RegValue::Dword(99)),
            },
            false,
        )
        .unwrap();
        let r = restore_one_sync("tw-b".into());
        assert_eq!(r["ok"], serde_json::json!(true), "restore_one ok: {r}");
        assert!(
            matches!(reg_read_raw(key, name), Some(RegValue::Dword(3))),
            "first-write-wins restored the TRUE original (3), not 99"
        );

        // Cleanup.
        let _ = reg_apply(key, name, None);
        let _ = std::fs::remove_file(&tmp);
    }

    // NVAPI DRS restore points are keyed per setting_id (independent of the
    // captured value), so distinct settings never collide and a re-apply of the
    // same setting is recognised as already-captured (first-write-wins).
    #[test]
    fn nvdrs_identity_is_per_setting() {
        let a = RestoreTarget::NvapiDrs { setting_id: 0x1057_EB71, original: Some(0) };
        let a2 = RestoreTarget::NvapiDrs { setting_id: 0x1057_EB71, original: Some(1) };
        let b = RestoreTarget::NvapiDrs { setting_id: 0x007B_A09E, original: None };
        assert_eq!(target_identity(&a), target_identity(&a2), "same id ⇒ same identity (value-agnostic)");
        assert_ne!(target_identity(&a), target_identity(&b), "different ids ⇒ different identity");
        assert_eq!(target_identity(&a), "nvdrs|0x1057eb71");
    }

    #[test]
    fn regvalue_sz_roundtrip_encodes() {
        let (ty, bytes) = encode(&RegValue::Sz("héllo".into()));
        assert_eq!(ty, REG_SZ);
        let units: Vec<u16> =
            bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(*units.last().unwrap(), 0, "REG_SZ must be NUL-terminated");
    }
}
