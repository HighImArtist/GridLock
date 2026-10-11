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
// TWO STORES, one format:
//   • MACHINE store — ProgramData\GridLock\restore_manifest.json (machine-wide,
//     non-roaming). Startup locks that folder to SYSTEM + Administrators
//     (watchdog::harden_data_dir), so only an elevated GridLock can read or write
//     it. An elevated GridLock keeps every backup here, exactly as before.
//   • USER store — %LOCALAPPDATA%\GridLock\restore_manifest.json. GridLock runs
//     non-elevated by default and still applies HKCU tweaks; their backups go
//     here, because the machine store is out of reach without admin.
// The user store is the user's own file (anything they run can edit it), so it is
// UNTRUSTED: an entry read from it is only ever reverted when it is a registry
// value under the user's own HKCU, outside the admin-only HKCU\Software\Policies,
// that passes `regcore::check` again at revert time — nothing the user couldn't
// write themselves, so an elevated GridLock replaying a planted entry gains
// nothing. Anything else found there is ignored and reported (see
// `user_store_admits`). The LocalSystem watchdog never reads either manifest.
// Listing and restoring cover both stores; each entry is reverted from, and
// removed from, the store it came from.
//
// Writes are atomic (temp file + rename) and serialised behind LOCK so a
// crash mid-write never leaves a torn manifest.
//
// Capture is FIRST-WRITE-WINS across both stores: re-applying a tweak never
// overwrites the true original. "Value did not exist before" is encoded as
// `original: None`, and its restore is a delete — so toggling a tweak that
// created a key fully reverses it. A capture that fails is an error the caller
// must honour: no backup ⇒ no change (`change_with_backup`, `not_saved`).

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW, HKEY, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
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

/// The per-user store, `%LOCALAPPDATA%\GridLock\restore_manifest.json`. None when
/// LOCALAPPDATA isn't set, or when it would land on the machine store itself (the
/// variable is the user's to set). Steering it elsewhere gains nothing: what is
/// read from here is filtered by `user_store_admits`, and `write_user_store`
/// never writes through a link.
static USER_MANIFEST_PATH: Lazy<Option<PathBuf>> = Lazy::new(|| {
    #[cfg(test)]
    if let Ok(p) = std::env::var("GRIDLOCK_USER_MANIFEST_PATH") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?);
    let path = base.join("GridLock").join("restore_manifest.json");
    (!same_file_path(&path, &MANIFEST_PATH)).then_some(path)
});

fn same_file_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    if norm(a) == norm(b) {
        return true;
    }
    // Different spellings of one folder (8.3 names, `.` segments…) — best-effort.
    let canon = |p: &Path| p.parent().and_then(|d| std::fs::canonicalize(d).ok());
    match (canon(a), canon(b)) {
        (Some(x), Some(y)) => norm(&x) == norm(&y) && a.file_name() == b.file_name(),
        _ => false,
    }
}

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
        /// The scheme the original was read from. None only in manifests from
        /// older builds (restored against whichever scheme is active).
        #[serde(default)]
        scheme_guid: Option<String>,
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
    /// The Network & Latency panel's Windows QoS upload throttles: policies named
    /// `GridLock-Throttle-*` in the non-persistent ActiveStore. They didn't exist
    /// before, so there is no original — restore = remove them all.
    QosThrottlePolicies {},
    /// Windows' global TCP receive-window auto-tuning level (`netsh int tcp set
    /// global autotuninglevel=…`), as it was before the Network panel's TCP
    /// download cap: restore = set this level back.
    TcpAutotuning { original: String },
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
        RestoreTarget::PowerValueIndex { scheme_guid, sub_guid, setting_guid, .. } => format!(
            "pwr|{}|{}|{}",
            scheme_guid.as_deref().unwrap_or("active").to_ascii_lowercase(),
            sub_guid.to_ascii_lowercase(),
            setting_guid.to_ascii_lowercase()
        ),
        RestoreTarget::PowerActiveScheme { .. } => "pwr|active-scheme".to_string(),
        RestoreTarget::InterruptPolicy { instance_path, .. } => {
            format!("irq|{}", instance_path.to_ascii_lowercase())
        }
        RestoreTarget::BcdElement { element, .. } => format!("bcd|{}", element.to_ascii_lowercase()),
        RestoreTarget::NvapiDrs { setting_id, .. } => format!("nvdrs|{setting_id:#010x}"),
        RestoreTarget::QosThrottlePolicies {} => "qos|gridlock-throttle".to_string(),
        RestoreTarget::TcpAutotuning { .. } => "tcp|autotuning".to_string(),
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ── Disk I/O ─────────────────────────────────────────────────
// Set when an unreadable manifest was moved aside, so the UI can say so.
static SET_ASIDE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Missing file ⇒ empty manifest. A file that exists but can't be read (access
/// denied, sharing violation) is an Err, never "empty": writing back an empty
/// manifest would silently drop every stored original. An unparseable file is
/// moved aside for manual recovery and a fresh manifest starts — or, if it
/// can't even be moved, that is an Err too.
fn read_manifest(path: &Path) -> Result<Manifest, String> {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(m) => Ok(m),
            Err(e) => {
                let aside = path.with_extension(format!("corrupt-{}.json", now_secs()));
                if let Err(re) = std::fs::rename(path, &aside) {
                    return Err(format!("{} is unreadable ({e}) and couldn't be set aside ({re})", path.display()));
                }
                eprintln!("[restore] manifest unreadable ({e}); moved to {}", aside.display());
                if let Ok(mut v) = SET_ASIDE.lock() {
                    v.push(aside.display().to_string());
                }
                Ok(Manifest::default())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Manifest::default()),
        Err(e) => Err(format!("couldn't read {}: {e}", path.display())),
    }
}

fn write_atomic(path: &Path, m: &Manifest) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_vec_pretty(m).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &data).map_err(|e| format!("write manifest: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("commit manifest: {e}"))
}

/// True when `p` is a symlink, junction or other reparse point.
fn is_link(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(p)
        .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        .unwrap_or(false)
}

/// Atomic write of the per-user store. That folder belongs to the user and an
/// elevated GridLock writes it too, so the write must never follow a link planted
/// there: the folder and the files may not be reparse points, the temp file is
/// created fresh (CREATE_NEW, opening a reparse point itself rather than its
/// target), and the rename that commits it replaces a link instead of writing
/// through one.
fn write_user_store(path: &Path, m: &Manifest) -> Result<(), String> {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let dir = path.parent().ok_or("invalid per-user restore list path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    let tmp = path.with_extension("tmp");
    if is_link(dir) || is_link(path) || is_link(&tmp) {
        return Err(format!("refused: {} contains a link, so GridLock won't write there", dir.display()));
    }
    let data = serde_json::to_vec_pretty(m).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp); // a stale temp from a crash
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&tmp)
        .map_err(|e| format!("write manifest: {e}"))?;
    f.write_all(&data).map_err(|e| format!("write manifest: {e}"))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("commit manifest: {e}"))
}

// ── The two stores ───────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Store {
    /// ProgramData — protected, elevated GridLock only.
    Machine,
    /// %LOCALAPPDATA% — the user's own, untrusted.
    User,
}

impl Store {
    fn tag(self) -> &'static str {
        match self {
            Store::Machine => "machine",
            Store::User => "user",
        }
    }
}

/// Where the two stores live: the real paths in the app, temp files in tests.
struct Stores {
    machine: PathBuf,
    user: Option<PathBuf>,
}

impl Stores {
    fn live() -> Stores {
        Stores { machine: MANIFEST_PATH.clone(), user: USER_MANIFEST_PATH.clone() }
    }

    fn path(&self, s: Store) -> Option<&Path> {
        match s {
            Store::Machine => Some(&self.machine),
            Store::User => self.user.as_deref(),
        }
    }

    /// Each store that has a location, read (machine first).
    fn load_each(&self) -> Vec<(Store, Result<Loaded, String>)> {
        [Store::Machine, Store::User]
            .into_iter()
            .filter_map(|s| self.path(s).map(|p| (s, load(s, p))))
            .collect()
    }

    /// The stores that could be read. One that can't (the machine store without
    /// admin) is left out entirely — and so is never written back.
    fn load_all(&self) -> Vec<Loaded> {
        self.load_each().into_iter().filter_map(|(_, r)| r.ok()).collect()
    }
}

/// One store as read from disk. `ignored` holds user-store entries that
/// `user_store_admits` refuses: written back untouched, never listed as
/// restorable, never acted on.
struct Loaded {
    store: Store,
    path: PathBuf,
    entries: Vec<ManifestEntry>,
    ignored: Vec<ManifestEntry>,
}

fn load(store: Store, path: &Path) -> Result<Loaded, String> {
    if store == Store::User && is_link(path) {
        return Err(format!("{} is a link, so GridLock won't read it", path.display()));
    }
    if store == Store::Machine {
        repair_if_denied(path);
    }
    let m = read_manifest(path).map_err(|e| {
        if store == Store::Machine && crate::regcore::is_elevated() && e.contains("denied") {
            format!(
                "{e}. Its permissions are broken; in an administrator PowerShell run: icacls \"{}\" /reset /T",
                path.parent().map(|d| d.display().to_string()).unwrap_or_default()
            )
        } else {
            e
        }
    })?;
    let (entries, ignored) = match store {
        Store::Machine => (m.entries, Vec::new()),
        Store::User => m.entries.into_iter().partition(|e| user_store_admits(&e.target).is_ok()),
    };
    Ok(Loaded { store, path: path.to_path_buf(), entries, ignored })
}

/// An elevated GridLock that can't even open the machine store hit a file whose
/// ACL was emptied by an older hardening pass: reset it to inherit the folder's
/// SYSTEM + Administrators grant (only when GridLock itself owns it).
fn repair_if_denied(path: &Path) {
    if let Err(e) = std::fs::File::open(path) {
        if e.kind() == std::io::ErrorKind::PermissionDenied && crate::regcore::is_elevated() && crate::watchdog::repair_inherited_acl(path) {
            eprintln!("[restore] reset the permissions of {}", path.display());
        }
    }
}

fn save(l: &Loaded) -> Result<(), String> {
    let m = Manifest { entries: l.entries.iter().chain(&l.ignored).cloned().collect() };
    match l.store {
        Store::Machine => write_atomic(&l.path, &m),
        Store::User => write_user_store(&l.path, &m),
    }
}

/// Whether an entry may live in — and be reverted from — the per-user store. That
/// file is the user's to edit, so this admits only what the user could write
/// without GridLock: a registry value under their own HKCU (plain ASCII key, so
/// no look-alike spelling slips past the prefix checks), outside the admin-only
/// HKCU\Software\Policies, that passes `regcore::check` (name checks, allowlist,
/// protected-key deny-list). Checked when the store is read AND again right
/// before each revert.
fn user_store_admits(t: &RestoreTarget) -> Result<(), String> {
    let RestoreTarget::Registry { key, name, .. } = t else {
        return Err("only your own (HKCU) registry values are restored from the per-user list".into());
    };
    if !key.is_ascii() {
        return Err(format!("{key} isn't a plain per-user key"));
    }
    let k = crate::watchdog::normalize_reg_key(key);
    if !k.starts_with("hkcu:\\") {
        return Err(format!("{key} isn't a per-user (HKCU) value"));
    }
    if k == "hkcu:\\software\\policies" || k.starts_with("hkcu:\\software\\policies\\") {
        return Err(format!("{key} is under HKCU\\Software\\Policies, which only administrators can change"));
    }
    crate::regcore::check(key, name).map_err(|d| d.message().to_string())
}

/// Which store a new backup goes to. Elevated: the protected machine store, as
/// always. Not elevated: the per-user store when it may hold the entry, else the
/// machine store — which then can't be written without admin, so the change is
/// refused rather than made without a backup.
fn capture_store(elevated: bool, t: &RestoreTarget) -> Store {
    if !elevated && user_store_admits(t).is_ok() {
        Store::User
    } else {
        Store::Machine
    }
}

// ── Public capture API (called from the apply path, before any write) ──
/// Record `target`'s original under `id` if not already captured. First-write-
/// wins across both stores: returns Ok without writing if either already holds
/// an entry for the same target identity. An Err means the backup was NOT saved
/// — the caller must not make the change (`change_with_backup` / `not_saved`).
pub fn capture(id: &str, label: &str, target: RestoreTarget, reboot: bool) -> Result<(), String> {
    let _g = LOCK.lock().map_err(|_| "manifest lock poisoned".to_string())?;
    capture_in(&Stores::live(), crate::regcore::is_elevated(), id, label, target, reboot)
}

fn capture_in(
    stores: &Stores,
    elevated: bool,
    id: &str,
    label: &str,
    target: RestoreTarget,
    reboot: bool,
) -> Result<(), String> {
    let ident = target_identity(&target);
    let dest = capture_store(elevated, &target);
    let held = |l: &Loaded| l.entries.iter().any(|e| target_identity(&e.target) == ident);
    // An original already held in the other store is the true one.
    for other in [Store::Machine, Store::User].into_iter().filter(|&s| s != dest) {
        if let Some(Ok(l)) = stores.path(other).map(|p| load(other, p)) {
            if held(&l) {
                return Ok(());
            }
        }
    }
    let explain = |e: String| {
        if dest == Store::Machine && !elevated {
            format!("{e}. This kind of change is backed up in GridLock's protected system folder — restart GridLock as administrator to make it.")
        } else {
            e
        }
    };
    let path = stores
        .path(dest)
        .ok_or_else(|| "there's no per-user folder to keep the backup in (LOCALAPPDATA isn't set)".to_string())?;
    let mut l = load(dest, path).map_err(explain)?;
    if held(&l) {
        return Ok(());
    }
    l.entries.push(ManifestEntry {
        id: id.to_string(),
        label: label.to_string(),
        captured_at: now_secs(),
        target,
        reboot_to_revert: reboot,
    });
    save(&l).map_err(explain)
}

/// The error a lever returns when its backup couldn't be saved.
pub(crate) fn not_saved(e: &str) -> String {
    format!("Couldn't save a restore point, so nothing was changed: {e}")
}

/// The rule every lever follows: read the original, save it, and only then make
/// the change. `read_original` → `save` → `change`, each running only if the one
/// before succeeded, so a backup that couldn't be read or saved means nothing
/// is changed. The effects are injected so the rule is unit-tested without
/// touching the registry or the manifest.
pub(crate) fn change_with_backup<T>(
    read_original: impl FnOnce() -> Result<T, String>,
    save: impl FnOnce(T) -> Result<(), String>,
    change: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let original = read_original()
        .map_err(|e| format!("Couldn't back up the current value, so nothing was changed: {e}"))?;
    save(original).map_err(|e| not_saved(&e))?;
    change()
}

// ── Restore ──────────────────────────────────────────────────
fn revert_entry(e: &ManifestEntry) -> Result<(), String> {
    match &e.target {
        RestoreTarget::PowerActiveScheme { original_guid } => {
            crate::power::set_active_scheme(original_guid)
        }
        RestoreTarget::PowerValueIndex { scheme_guid, sub_guid, setting_guid, original_ac, original_dc } => {
            let scheme = match scheme_guid {
                Some(s) => s.clone(),
                None => crate::power::get_active_scheme().ok_or("no active power scheme")?,
            };
            crate::power::write_index_in(&scheme, sub_guid, setting_guid, true, *original_ac)?;
            crate::power::write_index_in(&scheme, sub_guid, setting_guid, false, *original_dc)?;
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
        // Only the BCD timer overrides the AMD panel removes (amd::bcd_restore
        // refuses any other element).
        RestoreTarget::BcdElement { element, original } => {
            crate::amd::bcd_restore(element, original.as_deref())
        }
        RestoreTarget::QosThrottlePolicies {} => crate::latency::remove_qos_policies(),
        RestoreTarget::TcpAutotuning { original } => crate::latency::set_autotuning(original),
    }
}

/// Revert one entry for real. A per-user-store entry is re-checked first: that
/// file is the user's to edit, so it may only ever lead to a write the user
/// could make themselves (`user_store_admits`), whoever runs GridLock.
fn revert_live(store: Store, e: &ManifestEntry) -> Result<(), String> {
    if store == Store::User {
        user_store_admits(&e.target).map_err(|why| format!("refused from the per-user restore list: {why}"))?;
    }
    revert_entry(e)
}

/// A manifest entry and the store it came from.
struct Tagged {
    store: Store,
    entry: ManifestEntry,
}

trait HasEntry {
    fn entry(&self) -> &ManifestEntry;
}
impl HasEntry for ManifestEntry {
    fn entry(&self) -> &ManifestEntry {
        self
    }
}
impl HasEntry for Tagged {
    fn entry(&self) -> &ManifestEntry {
        &self.entry
    }
}

type RevertFn<'a> = &'a mut dyn FnMut(Store, &ManifestEntry) -> Result<(), String>;

struct Outcome {
    restored: u32,
    total: usize,
    errors: Vec<String>,
    /// Set when a revert worked but its store couldn't be rewritten.
    warning: Option<String>,
}

/// Take the entries `select` picks out of every readable store, revert them
/// newest first (so layered captures unwind in reverse order), return failures
/// to the store they came from to retry, and write back each store touched.
fn revert_selected(
    stores: &Stores,
    select: impl FnOnce(&mut Vec<Tagged>) -> Vec<Tagged>,
    revert: RevertFn,
) -> Outcome {
    let mut loaded = stores.load_all();
    let mut pool: Vec<Tagged> = Vec::new();
    for l in &mut loaded {
        let store = l.store;
        pool.extend(l.entries.drain(..).map(|entry| Tagged { store, entry }));
    }
    let mut chosen = select(&mut pool);
    chosen.sort_by_key(|t| std::cmp::Reverse(t.entry.captured_at));
    let total = chosen.len();
    let touched: Vec<Store> = chosen.iter().map(|t| t.store).collect();
    let mut restored = 0u32;
    let mut errors: Vec<String> = Vec::new();
    for t in chosen {
        match revert(t.store, &t.entry) {
            Ok(()) => restored += 1,
            Err(err) => {
                errors.push(format!("{}: {}", t.entry.label, err));
                pool.push(t); // leave failed entries in their store to retry
            }
        }
    }
    for t in pool {
        if let Some(l) = loaded.iter_mut().find(|l| l.store == t.store) {
            l.entries.push(t.entry);
        }
    }
    let mut warning = None;
    for l in loaded.iter().filter(|l| touched.contains(&l.store)) {
        if let Err(e) = save(l) {
            warning = Some(format!("The change was undone, but the restore list couldn't be updated ({e}), so it may still be listed."));
        }
    }
    Outcome { restored, total, errors, warning }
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
    restore_one_in(&Stores::live(), &id, &mut revert_live)
}

fn restore_one_in(stores: &Stores, id: &str, revert: RevertFn) -> serde_json::Value {
    let o = revert_selected(
        stores,
        |pool| {
            let (mine, keep): (Vec<_>, Vec<_>) = std::mem::take(pool).into_iter().partition(|t| t.entry.id == id);
            *pool = keep;
            mine
        },
        revert,
    );
    if o.total == 0 {
        return serde_json::json!({ "ok": false, "error": "No backup found for this item." });
    }
    serde_json::json!({ "ok": o.errors.is_empty(), "restored": o.restored, "error": o.errors.join("; "), "warning": o.warning })
}

/// Whether either store holds a backup under `id` (UI: "turning off restores
/// your previous value" vs "goes back to the Windows default").
pub(crate) fn has_entry(id: &str) -> bool {
    let _g = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    has_entry_in(&Stores::live(), id)
}

fn has_entry_in(stores: &Stores, id: &str) -> bool {
    stores.load_all().iter().any(|l| l.entries.iter().any(|e| e.id == id))
}

/// `restore_one` for a feature whose capture may have been skipped by
/// first-write-wins (another feature had already captured the same target under
/// its own id). Reverts `id`'s entries; when there are none, reverts the entries
/// whose target matches one of `targets` (identity only — the captured values in
/// `targets` are ignored). `fallback: true` in the result says which happened.
pub(crate) fn restore_one_or_matching(id: &str, targets: &[RestoreTarget]) -> serde_json::Value {
    let _g = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => return serde_json::json!({ "ok": false, "error": "manifest lock poisoned" }),
    };
    restore_one_or_matching_in(&Stores::live(), id, targets, &mut revert_live)
}

fn restore_one_or_matching_in(stores: &Stores, id: &str, targets: &[RestoreTarget], revert: RevertFn) -> serde_json::Value {
    let idents: Vec<String> = targets.iter().map(target_identity).collect();
    let mut fallback = false;
    let o = revert_selected(
        stores,
        |pool| {
            let (mine, fb) = select_for_restore(pool, id, &idents);
            fallback = fb;
            mine
        },
        revert,
    );
    if o.total == 0 {
        return serde_json::json!({ "ok": false, "error": "No backup found for this item." });
    }
    serde_json::json!({ "ok": o.errors.is_empty(), "restored": o.restored, "error": o.errors.join("; "), "fallback": fallback, "warning": o.warning })
}

/// Take the entries to revert out of `entries`, newest first: those under `id`,
/// or — when there are none — those whose target identity is in `idents`.
fn select_for_restore<T: HasEntry>(entries: &mut Vec<T>, id: &str, idents: &[String]) -> (Vec<T>, bool) {
    let all = std::mem::take(entries);
    let (mut mine, keep): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| e.entry().id == id);
    *entries = keep;
    let mut fallback = false;
    if mine.is_empty() {
        let all = std::mem::take(entries);
        let (matched, keep): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|e| idents.contains(&target_identity(&e.entry().target)));
        *entries = keep;
        mine = matched;
        fallback = !mine.is_empty();
    }
    mine.sort_by_key(|e| std::cmp::Reverse(e.entry().captured_at));
    (mine, fallback)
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
    restore_all_in(&Stores::live(), &mut revert_live)
}

fn restore_all_in(stores: &Stores, revert: RevertFn) -> serde_json::Value {
    let o = revert_selected(stores, std::mem::take, revert);
    serde_json::json!({
        "ok": o.errors.is_empty(),
        "restored": o.restored,
        "total": o.total,
        "error": o.errors.join("; "),
        "warning": o.warning,
    })
}

// Off the main thread: it waits for LOCK, which a long restore_all can hold.
#[tauri::command(async)]
pub fn list_manifest() -> serde_json::Value {
    let _g = match LOCK.lock() {
        Ok(g) => g,
        Err(_) => return serde_json::json!({ "ok": false, "error": "manifest lock poisoned" }),
    };
    list_in(&Stores::live(), crate::regcore::is_elevated())
}

/// Entries from both stores, each tagged with its `store`. The same id + target
/// in both stores is listed once (the older capture — the truer original);
/// `restore_one` still reverts it from both.
fn list_in(stores: &Stores, elevated: bool) -> serde_json::Value {
    let mut all: Vec<Tagged> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut note: Option<String> = None;
    for (store, res) in stores.load_each() {
        match res {
            Ok(l) => {
                if !l.ignored.is_empty() {
                    let why = user_store_admits(&l.ignored[0].target).err().unwrap_or_default();
                    warnings.push(format!(
                        "{} item(s) in your per-user restore list were ignored — only your own (HKCU) registry values are restored from there ({why}).",
                        l.ignored.len()
                    ));
                }
                all.extend(l.entries.into_iter().map(|entry| Tagged { store, entry }));
            }
            Err(_) if store == Store::Machine && !elevated => {
                note = Some("Restore points saved while GridLock ran as administrator can only be read as administrator — restart GridLock as administrator to see or undo them.".into());
            }
            Err(e) => warnings.push(format!("A restore list couldn't be read: {e}")),
        }
    }
    if let Ok(v) = SET_ASIDE.lock() {
        for p in v.iter() {
            warnings.push(format!("A restore list was unreadable and has been kept at {p}; restore points captured before that aren't listed."));
        }
    }
    all.sort_by_key(|t| t.entry.captured_at);
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut entries: Vec<serde_json::Value> = Vec::new();
    for t in all {
        let key = (t.entry.id.clone(), target_identity(&t.entry.target));
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let mut v = serde_json::to_value(&t.entry).unwrap_or(serde_json::Value::Null);
        if let Some(obj) = v.as_object_mut() {
            obj.insert("store".into(), serde_json::json!(t.store.tag()));
        }
        entries.push(v);
    }
    let warning = (!warnings.is_empty()).then(|| warnings.join(" "));
    serde_json::json!({ "ok": true, "entries": entries, "warning": warning, "note": note })
}

// ── Native registry primitives (read original / write back / delete) ──
// Keys and names become native strings only through `regcore::native_key` /
// `regcore::wide_checked`, which refuse an embedded NUL (the API would stop at
// it and act on a different key or value than the one that was checked).

/// Read the CURRENT value of a registry value, byte-exact and type-preserving,
/// for capture-before-write. Returns None when the value does not exist (the
/// caller records that as "no original ⇒ restore deletes"). Uses a size probe
/// then a sized read so large binary originals round-trip without truncation.
/// RRF_NOEXPAND keeps REG_EXPAND_SZ unexpanded so restore writes the literal
/// original back.
pub fn reg_read_raw(key: &str, name: &str) -> Option<RegValue> {
    reg_read_original(key, name).ok().flatten()
}

/// `reg_read_raw` for capture-before-write, where the difference matters:
/// Ok(None) = the value definitively doesn't exist (restore will delete it),
/// Err = it couldn't be read (access denied, hive unavailable…). Recording an
/// Err as "absent" would make a later restore DELETE a value that existed, so
/// capture callers refuse to change anything on Err.
pub fn reg_read_original(key: &str, name: &str) -> Result<Option<RegValue>, String> {
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND};
    let (root, sub_w) = crate::regcore::native_key(key)?;
    let name_w = crate::regcore::wide_checked(name)?;
    let mut ty = REG_VALUE_TYPE(0);
    let mut size: u32 = 0;
    let probe = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_ANY | RRF_NOEXPAND,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
    };
    if probe == ERROR_FILE_NOT_FOUND || probe == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if probe != ERROR_SUCCESS {
        return Err(format!("couldn't read {key}\\{name} (error {})", probe.0));
    }
    // The value can grow between the size probe and the read — retry on
    // ERROR_MORE_DATA with the size the API reports.
    let mut buf = vec![0u8; size as usize];
    for _ in 0..3 {
        let mut size2 = buf.len() as u32;
        let read = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub_w.as_ptr()),
                PCWSTR(name_w.as_ptr()),
                RRF_RT_ANY | RRF_NOEXPAND,
                Some(&mut ty),
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut size2),
            )
        };
        if read == ERROR_MORE_DATA {
            buf.resize(size2 as usize, 0);
            continue;
        }
        if read == ERROR_FILE_NOT_FOUND {
            return Ok(None); // deleted between probe and read
        }
        if read != ERROR_SUCCESS {
            return Err(format!("couldn't read {key}\\{name} (error {})", read.0));
        }
        buf.truncate(size2 as usize);
        // Plain REG_SZ text ⇒ Sz. REG_SZ data with a NUL before its end (or that
        // isn't valid UTF-16) is kept as Raw so it restores byte-exact — Sz text
        // with a NUL in it is refused on the way back (`encode`).
        let text = if ty == REG_SZ { sz_text(&buf) } else { None };
        return Ok(Some(match (ty, text) {
            (REG_DWORD, _) if buf.len() >= 4 => {
                RegValue::Dword(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
            }
            (_, Some(s)) => RegValue::Sz(s),
            // REG_EXPAND_SZ, binary, multi-sz, qword…: raw bytes + exact type, so
            // restore writes back the same type (an expand-sz like Path must stay
            // expand-sz or %VARS% stop expanding).
            (other, None) => RegValue::Raw { ty: other.0, bytes: buf },
        }));
    }
    Err(format!("couldn't read {key}\\{name} (value kept changing size)"))
}

/// REG_SZ bytes as text when they are exactly that: UTF-16 with only trailing
/// NUL terminator(s) and no lone surrogates.
fn sz_text(buf: &[u8]) -> Option<String> {
    if buf.len() % 2 != 0 {
        return None;
    }
    let mut units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    if units.contains(&0) {
        return None;
    }
    String::from_utf16(&units).ok()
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
    let (root, sub_w) = crate::regcore::native_key(key).ok()?;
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
    let (Ok((root, sub_w)), Ok(name_w)) = (crate::regcore::native_key(key), crate::regcore::wide_checked(name)) else {
        return ValueProbe::Error;
    };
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

/// Native type + bytes for a captured value. Sz text with a NUL in it is refused
/// (REG_SZ would end there); Raw is written back byte-exact as captured.
fn encode(v: &RegValue) -> Result<(REG_VALUE_TYPE, Vec<u8>), String> {
    Ok(match v {
        RegValue::Dword(d) => (REG_DWORD, d.to_le_bytes().to_vec()),
        RegValue::Sz(s) => {
            let units = crate::regcore::wide_checked(s)?;
            (REG_SZ, units.iter().flat_map(|u| u.to_le_bytes()).collect())
        }
        RegValue::Raw { ty, bytes } => (REG_VALUE_TYPE(*ty), bytes.clone()),
    })
}

/// Restore one registry value: write `val` back, or delete it when `val` is
/// None (the value did not exist before the tweak). Mirrors apply_registry's
/// create-or-open + set so it shares the exact native write semantics.
pub(crate) fn reg_apply(key: &str, name: &str, val: Option<&RegValue>) -> Result<(), String> {
    // Same boundary as apply_registry: the manifest is on disk, so a restore must
    // never be a way to write a key the app itself would refuse.
    if !crate::regcore::names_are_valid(key, name) {
        return Err(crate::regcore::Denied::InvalidName.message().into());
    }
    if !crate::regcore::is_allowed(key) {
        return Err(format!("refused: {key} is outside GridLock's registry allowlist"));
    }
    if crate::watchdog::is_protected_reg_write(key, name) {
        return Err(format!("refused: {key}\\{name} is a protected key"));
    }
    let (root, sub_w) = crate::regcore::native_key(key)?;
    let name_w = crate::regcore::wide_checked(name)?;
    let data = val.map(encode).transpose()?;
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
        let res = match data {
            Some((ty, bytes)) => {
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
        // A non-elevated run keeps HKCU backups in the per-user store instead.
        let tmp_user = std::env::temp_dir().join("gridlock_resttest_user").join("restore_manifest.json");
        let _ = std::fs::remove_file(&tmp_user);
        std::env::set_var("GRIDLOCK_USER_MANIFEST_PATH", &tmp_user);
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
        let _ = std::fs::remove_file(&tmp_user);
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

    // Manifests written before QosThrottlePolicies existed must still parse, and
    // the new variant round-trips.
    #[test]
    fn manifest_back_compat_with_qos_variant() {
        let old = r#"{"entries":[
          {"id":"tw","label":"T","captured_at":1,"reboot_to_revert":false,
           "target":{"domain":"Registry","key":"HKCU:\\Software\\X","name":"V","original":{"type":"Dword","data":3}}},
          {"id":"pw","label":"P","captured_at":2,"reboot_to_revert":false,
           "target":{"domain":"PowerValueIndex","sub_guid":"a","setting_guid":"b","original_ac":1,"original_dc":2}},
          {"id":"nv","label":"N","captured_at":3,"reboot_to_revert":false,
           "target":{"domain":"NvapiDrs","setting_id":5,"original":null}}
        ]}"#;
        let m: Manifest = serde_json::from_str(old).expect("old manifest parses");
        assert_eq!(m.entries.len(), 3);
        let mut all = m.entries;
        all.push(ManifestEntry {
            id: "latency_qos_upload".into(),
            label: "GridLock QoS throttle policies (ActiveStore)".into(),
            captured_at: 4,
            target: RestoreTarget::QosThrottlePolicies {},
            reboot_to_revert: false,
        });
        let text = serde_json::to_string(&Manifest { entries: all }).unwrap();
        assert!(text.contains(r#""domain":"QosThrottlePolicies""#), "{text}");
        let back: Manifest = serde_json::from_str(&text).expect("new manifest parses");
        assert_eq!(back.entries.len(), 4);
        assert!(matches!(back.entries[3].target, RestoreTarget::QosThrottlePolicies {}));
        // TCP auto-tuning backup round-trips with its original level.
        let t = RestoreTarget::TcpAutotuning { original: "normal".into() };
        let j = serde_json::to_string(&t).unwrap();
        assert!(j.contains(r#""domain":"TcpAutotuning""#), "{j}");
        assert!(matches!(serde_json::from_str::<RestoreTarget>(&j).unwrap(), RestoreTarget::TcpAutotuning { original } if original == "normal"));
        assert_eq!(target_identity(&t), target_identity(&RestoreTarget::TcpAutotuning { original: String::new() }));
        assert_eq!(target_identity(&back.entries[3].target), "qos|gridlock-throttle");
    }

    // Off path when first-write-wins kept another feature's capture: our id has
    // no entries, so the entries for the same target are reverted instead.
    #[test]
    fn select_for_restore_falls_back_to_matching_target() {
        let reg = |id: &str, name: &str, t: u64| ManifestEntry {
            id: id.into(),
            label: id.into(),
            captured_at: t,
            target: RestoreTarget::Registry { key: "HKLM:\\K".into(), name: name.into(), original: None },
            reboot_to_revert: false,
        };
        // Identity ignores the captured value and key case.
        let idents = vec![target_identity(&RestoreTarget::Registry {
            key: "hklm:\\k".into(),
            name: "A".into(),
            original: Some(RegValue::Dword(1)),
        })];
        let mut v = vec![reg("other", "A", 1), reg("mine", "B", 2)];
        let (sel, fb) = select_for_restore(&mut v, "mine", &idents);
        assert!(!fb, "own entries win");
        assert_eq!(sel.len(), 1);
        assert_eq!(sel[0].id, "mine");
        assert_eq!(v.len(), 1);
        let mut v = vec![reg("other", "A", 1), reg("x", "C", 2)];
        let (sel, fb) = select_for_restore(&mut v, "mine", &idents);
        assert!(fb, "fell back to the matching target");
        assert_eq!(sel.len(), 1);
        assert_eq!(sel[0].id, "other");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id, "x");
        let mut v = vec![reg("x", "C", 2)];
        let (sel, fb) = select_for_restore(&mut v, "mine", &idents);
        assert!(sel.is_empty() && !fb);
        assert_eq!(v.len(), 1);
    }


    #[test]
    fn regvalue_sz_roundtrip_encodes() {
        let (ty, bytes) = encode(&RegValue::Sz("héllo".into())).unwrap();
        assert_eq!(ty, REG_SZ);
        let units: Vec<u16> =
            bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(*units.last().unwrap(), 0, "REG_SZ must be NUL-terminated");
        // Text with a NUL inside is refused rather than stored truncated.
        assert!(encode(&RegValue::Sz("a\0b".into())).is_err());
        // REG_SZ bytes decode to Sz only when they are plain text; anything else
        // stays Raw so it restores byte-exact.
        let sz = |s: &str| s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>();
        assert_eq!(sz_text(&sz("abc\0")).as_deref(), Some("abc"));
        assert_eq!(sz_text(&sz("abc")).as_deref(), Some("abc"));
        assert_eq!(sz_text(&sz("a\0b\0")), None);
        assert_eq!(sz_text(&[0x61]), None);
    }

    // A restore can't be steered by a NUL in a stored key or name either; refused
    // before any native call.
    #[test]
    fn reg_apply_refuses_embedded_nul() {
        let uac = "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";
        assert!(reg_apply(uac, "EnableLUA\0x", Some(&RegValue::Dword(0))).is_err());
        assert!(reg_apply("HKCU:\\Software\\GridLock\\__nul\0x", "v", None).is_err());
        assert!(reg_read_original("HKCU:\\Software\\GridLock\\__nul\0x", "v").is_err());
        assert!(reg_read_original("HKCU:\\Software\\GridLock\\__nul", "v\0x").is_err());
        assert_eq!(reg_value_probe("HKCU:\\Software\\GridLock\\__nul", "v\0x"), ValueProbe::Error);
        assert!(reg_subkey_names("HKCU:\\Software\\GridLock\\__nul\0x").is_none());
    }

    // ── Capture failure ⇒ nothing changes ────────────────────────
    #[test]
    fn change_with_backup_never_changes_without_a_saved_backup() {
        use std::cell::Cell;
        // Capture fails ⇒ the change never runs, and the error says so.
        let changed = Cell::new(false);
        let r = change_with_backup(
            || Ok(Some(RegValue::Dword(1))),
            |_| Err("access denied".to_string()),
            || {
                changed.set(true);
                Ok(())
            },
        );
        assert!(!changed.get(), "no backup ⇒ no write");
        let e = r.unwrap_err();
        assert!(e.starts_with("Couldn't save a restore point, so nothing was changed"), "{e}");
        assert!(e.contains("access denied"), "{e}");
        // The original can't be read ⇒ neither save nor change runs.
        let saved = Cell::new(false);
        let r = change_with_backup(
            || Err::<Option<RegValue>, _>("hive unavailable".to_string()),
            |_| {
                saved.set(true);
                Ok(())
            },
            || {
                changed.set(true);
                Ok(())
            },
        );
        assert!(r.is_err() && !saved.get() && !changed.get());
        // Backup saved ⇒ the change runs, and its own error is passed through.
        let r = change_with_backup(|| Ok(()), |_| Ok(()), || {
            changed.set(true);
            Err("write failed".to_string())
        });
        assert!(changed.get());
        assert_eq!(r, Err("write failed".to_string()));
    }

    // ── Per-user store ───────────────────────────────────────────
    fn reg_t(key: &str, name: &str) -> RestoreTarget {
        RestoreTarget::Registry { key: key.into(), name: name.into(), original: Some(RegValue::Dword(1)) }
    }

    fn entry(id: &str, t: u64, target: RestoreTarget) -> ManifestEntry {
        ManifestEntry { id: id.into(), label: id.into(), captured_at: t, target, reboot_to_revert: false }
    }

    /// Fresh temp paths for a two-store test (nothing on disk yet).
    fn temp_stores(tag: &str) -> Stores {
        let dir = std::env::temp_dir().join(format!("gridlock_stores_{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("machine")).unwrap();
        Stores {
            machine: dir.join("machine").join("restore_manifest.json"),
            user: Some(dir.join("user").join("restore_manifest.json")),
        }
    }

    fn write_raw(path: &Path, entries: Vec<ManifestEntry>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&Manifest { entries }).unwrap()).unwrap();
    }

    fn on_disk(path: &Path) -> Vec<ManifestEntry> {
        read_manifest(path).unwrap().entries
    }

    const HKCU_K: &str = "HKCU:\\Software\\Microsoft\\GameBar";
    const HKLM_K: &str = "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl";

    #[test]
    fn user_store_admits_only_what_the_user_could_write_themselves() {
        assert!(user_store_admits(&reg_t(HKCU_K, "AutoGameModeEnabled")).is_ok());
        assert!(user_store_admits(&reg_t(
            "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced", "TaskbarDa")).is_ok());
        // Machine-wide keys.
        assert!(user_store_admits(&reg_t(HKLM_K, "Win32PrioritySeparation")).is_err());
        assert!(user_store_admits(&reg_t("HKU:\\S-1-5-18\\Software", "x")).is_err());
        // The admin-only per-user policy area, at any spelling.
        for k in [
            "HKCU:\\Software\\Policies",
            "HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer",
            "HKCU:\\SOFTWARE\\policies\\Microsoft",
            "HKCU:\\Software\\\\Policies\\Microsoft",
            "HKCU:\\Software/Policies/Microsoft",
        ] {
            assert!(user_store_admits(&reg_t(k, "x")).is_err(), "{k}");
        }
        // Lookalike spellings are refused outright.
        assert!(user_store_admits(&reg_t("HKCU:\\Software\\Pol\u{131}cies\\X", "x")).is_err());
        // Still the full gate: protected keys, embedded NULs.
        assert!(user_store_admits(&reg_t("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "x")).is_err());
        assert!(user_store_admits(&reg_t(HKCU_K, "AutoGameModeEnabled\0x")).is_err());
        // Anything that isn't a registry value.
        assert!(user_store_admits(&RestoreTarget::PowerActiveScheme { original_guid: "x".into() }).is_err());
        assert!(user_store_admits(&RestoreTarget::BcdElement { element: "useplatformclock".into(), original: None }).is_err());
        assert!(user_store_admits(&RestoreTarget::NvapiDrs { setting_id: 1, original: None }).is_err());
        assert!(user_store_admits(&RestoreTarget::TcpAutotuning { original: "normal".into() }).is_err());
    }

    #[test]
    fn backups_go_to_the_store_the_process_can_use() {
        let power = RestoreTarget::PowerActiveScheme { original_guid: "x".into() };
        // Elevated: always the protected machine store (unchanged behaviour).
        assert_eq!(capture_store(true, &reg_t(HKCU_K, "AutoGameModeEnabled")), Store::Machine);
        assert_eq!(capture_store(true, &power), Store::Machine);
        // Not elevated: HKCU values go to the per-user store; nothing else may.
        assert_eq!(capture_store(false, &reg_t(HKCU_K, "AutoGameModeEnabled")), Store::User);
        assert_eq!(capture_store(false, &reg_t(HKLM_K, "Win32PrioritySeparation")), Store::Machine);
        assert_eq!(capture_store(false, &reg_t("HKCU:\\Software\\Policies\\Microsoft\\X", "y")), Store::Machine);
        assert_eq!(capture_store(false, &power), Store::Machine);
    }

    #[test]
    fn non_elevated_capture_uses_the_user_store() {
        let s = temp_stores("capture_user");
        let user = s.user.clone().unwrap();
        capture_in(&s, false, "gamemode", "Game Mode", reg_t(HKCU_K, "AutoGameModeEnabled"), false).unwrap();
        assert_eq!(on_disk(&user).len(), 1);
        assert!(!s.machine.exists(), "the machine store is not touched");
        // First-write-wins, also across stores.
        capture_in(&s, false, "gamemode", "Game Mode", reg_t(HKCU_K, "AutoGameModeEnabled"), false).unwrap();
        assert_eq!(on_disk(&user).len(), 1);
        capture_in(&s, true, "gamemode", "Game Mode", reg_t(HKCU_K, "AutoGameModeEnabled"), false).unwrap();
        assert!(!s.machine.exists(), "an original already held in the user store wins");
        // ...and the other way round.
        write_raw(&s.machine, vec![entry("dvr", 1, reg_t(HKCU_K, "GameDVR_Enabled"))]);
        capture_in(&s, false, "dvr", "DVR", reg_t(HKCU_K, "GameDVR_Enabled"), false).unwrap();
        assert_eq!(on_disk(&user).len(), 1, "the machine store's original wins");
    }

    // The root cause of the finding: the machine store can't be written without
    // admin, so a backup that must go there fails — loudly, telling the user why.
    #[test]
    fn capture_fails_when_its_store_cannot_be_written() {
        let s = temp_stores("capture_fail");
        // A machine store whose folder is a file: unreadable as a directory,
        // unwritable — like the locked ProgramData folder without admin.
        let blocker = s.machine.parent().unwrap().join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let s = Stores { machine: blocker.join("restore_manifest.json"), user: s.user };
        let e = capture_in(&s, false, "pp", "Power", RestoreTarget::PowerActiveScheme { original_guid: "x".into() }, false)
            .unwrap_err();
        assert!(e.contains("administrator"), "{e}");
        assert!(capture_in(&s, false, "k", "K", reg_t(HKLM_K, "Win32PrioritySeparation"), false).is_err());
        // No per-user folder at all ⇒ an HKCU backup fails too (never silently skipped).
        let s = Stores { machine: s.machine, user: None };
        assert!(capture_in(&s, false, "gm", "GM", reg_t(HKCU_K, "AutoGameModeEnabled"), false).is_err());
        // A store that exists but can't be parsed or moved aside is an error, not
        // an empty manifest that would be written over it.
        let s2 = temp_stores("capture_fail_read");
        let user = s2.user.clone().unwrap();
        std::fs::create_dir_all(&user).unwrap(); // a directory where the file should be
        assert!(capture_in(&s2, false, "gm", "GM", reg_t(HKCU_K, "AutoGameModeEnabled"), false).is_err());
    }

    // A planted per-user store can't make GridLock write anything the user
    // couldn't: only admitted HKCU entries are ever reverted from it, the rest
    // stay on disk untouched and are reported.
    #[test]
    fn user_store_entries_are_filtered_on_revert() {
        let s = temp_stores("filter");
        let user = s.user.clone().unwrap();
        write_raw(&user, vec![
            entry("ok", 1, reg_t(HKCU_K, "AutoGameModeEnabled")),
            entry("hklm", 2, reg_t(HKLM_K, "Win32PrioritySeparation")),
            entry("pol", 3, reg_t("HKCU:\\Software\\Policies\\Microsoft\\Windows\\System", "x")),
            entry("pwr", 4, RestoreTarget::PowerActiveScheme { original_guid: "x".into() }),
            entry("run", 5, reg_t("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "x")),
        ]);
        write_raw(&s.machine, vec![
            entry("m_hklm", 6, reg_t(HKLM_K, "Win32PrioritySeparation")),
            entry("m_pwr", 7, RestoreTarget::PowerActiveScheme { original_guid: "x".into() }),
        ]);
        let mut calls: Vec<(Store, String)> = Vec::new();
        let r = restore_all_in(&s, &mut |st, e| {
            calls.push((st, e.id.clone()));
            Ok(())
        });
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["total"], 3);
        // Newest first; from the user store only the HKCU entry.
        assert_eq!(calls, vec![
            (Store::Machine, "m_pwr".to_string()),
            (Store::Machine, "m_hklm".to_string()),
            (Store::User, "ok".to_string()),
        ]);
        assert!(on_disk(&s.machine).is_empty());
        let left: Vec<String> = on_disk(&user).into_iter().map(|e| e.id).collect();
        assert_eq!(left.len(), 4, "ignored entries are kept untouched: {left:?}");
        assert!(!left.contains(&"ok".to_string()));
        // Each is reported, none is restorable by id.
        let l = list_in(&s, true);
        assert!(l["warning"].as_str().unwrap_or("").contains("4 item(s)"), "{l}");
        assert_eq!(l["entries"].as_array().unwrap().len(), 0);
        for id in ["hklm", "pol", "pwr", "run"] {
            assert_eq!(restore_one_in(&s, id, &mut |_, _| Ok(()))["ok"], false, "{id}");
        }
        // And the live revert refuses them even if one were handed over directly —
        // before any registry call.
        for e in [
            entry("hklm", 2, reg_t(HKLM_K, "Win32PrioritySeparation")),
            entry("pol", 3, reg_t("HKCU:\\Software\\Policies\\Microsoft\\Windows\\System", "x")),
            entry("pwr", 4, RestoreTarget::PowerActiveScheme { original_guid: "x".into() }),
        ] {
            let err = revert_live(Store::User, &e).unwrap_err();
            assert!(err.contains("per-user restore list"), "{err}");
        }
    }

    // Each entry is reverted from, and removed from, the store it came from; a
    // failed revert stays in its own store to retry.
    #[test]
    fn restore_one_spans_both_stores() {
        let s = temp_stores("span");
        let user = s.user.clone().unwrap();
        write_raw(&s.machine, vec![
            entry("tw", 1, reg_t(HKCU_K, "A")),
            entry("other", 2, reg_t(HKLM_K, "B")),
        ]);
        write_raw(&user, vec![entry("tw", 3, reg_t(HKCU_K, "C"))]);
        assert!(has_entry_in(&s, "tw"));
        let mut calls = Vec::new();
        let r = restore_one_in(&s, "tw", &mut |st, e| {
            calls.push((st, e.captured_at));
            if st == Store::User { Err("boom".into()) } else { Ok(()) }
        });
        assert_eq!(calls, vec![(Store::User, 3), (Store::Machine, 1)], "newest first, across stores");
        assert_eq!(r["ok"], false);
        assert_eq!(r["restored"], 1);
        assert!(r["error"].as_str().unwrap().contains("boom"));
        let m: Vec<String> = on_disk(&s.machine).into_iter().map(|e| e.id).collect();
        assert_eq!(m, vec!["other".to_string()]);
        let u: Vec<u64> = on_disk(&user).into_iter().map(|e| e.captured_at).collect();
        assert_eq!(u, vec![3], "the failed user entry stays in the user store");
        // Fallback by target identity works across stores too.
        let r = restore_one_or_matching_in(&s, "nope", &[reg_t(HKCU_K, "C")], &mut |_, _| Ok(()));
        assert_eq!(r["ok"], true);
        assert_eq!(r["fallback"], true);
        assert!(on_disk(&user).is_empty());
        assert!(!has_entry_in(&s, "tw"));
    }

    #[test]
    fn listing_merges_both_stores_without_duplicates() {
        let s = temp_stores("list");
        let user = s.user.clone().unwrap();
        write_raw(&s.machine, vec![
            entry("gamemode", 5, reg_t(HKCU_K, "AutoGameModeEnabled")),
            entry("prio", 6, reg_t(HKLM_K, "Win32PrioritySeparation")),
        ]);
        write_raw(&user, vec![
            // The same restore point captured in both stores (older builds).
            entry("gamemode", 9, reg_t(HKCU_K, "autogamemodeenabled")),
            entry("dvr", 7, reg_t(HKCU_K, "GameDVR_Enabled")),
        ]);
        let l = list_in(&s, true);
        let entries = l["entries"].as_array().unwrap();
        let got: Vec<(String, String, u64)> = entries
            .iter()
            .map(|e| (e["id"].as_str().unwrap().into(), e["store"].as_str().unwrap().into(), e["captured_at"].as_u64().unwrap()))
            .collect();
        assert_eq!(got, vec![
            ("gamemode".to_string(), "machine".to_string(), 5),
            ("prio".to_string(), "machine".to_string(), 6),
            ("dvr".to_string(), "user".to_string(), 7),
        ]);
        // The frontend contract: plain manifest fields plus `store`.
        assert_eq!(entries[0]["target"]["domain"], "Registry");
        assert!(l["warning"].is_null(), "{l}");
        assert!(l["note"].is_null());
        // Without admin the machine store may be unreadable: list the user store
        // and say why the rest is missing.
        // (A directory where the file should be reads as "access denied".)
        let locked_path = s.machine.parent().unwrap().join("locked.json");
        std::fs::create_dir_all(&locked_path).unwrap();
        let locked = Stores { machine: locked_path, user: Some(user.clone()) };
        let l = list_in(&locked, false);
        assert_eq!(l["entries"].as_array().unwrap().len(), 2);
        assert!(l["note"].as_str().unwrap().contains("administrator"), "{l}");
    }

    // An elevated GridLock writes the per-user store too, so it must never read or
    // write through a link the user planted there. (Skipped where this account
    // can't create symlinks.)
    #[test]
    fn user_store_never_follows_a_link() {
        let base = std::env::temp_dir().join("gridlock_stores_links");
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let dir_link = base.join("dirlink");
        // Wine "succeeds" but makes a plain folder; only a real link tests anything.
        if std::os::windows::fs::symlink_dir(&real, &dir_link).is_err() || !is_link(&dir_link) {
            eprintln!("skipped: can't create symlinks here");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        let through_dir = dir_link.join("restore_manifest.json");
        assert!(write_user_store(&through_dir, &Manifest::default()).is_err());
        assert!(!real.join("restore_manifest.json").exists(), "nothing written through the folder link");
        // The manifest itself as a link to some other file.
        let victim = real.join("victim.json");
        std::fs::write(&victim, b"{\"entries\":[]}").unwrap();
        let own = base.join("own");
        std::fs::create_dir_all(&own).unwrap();
        let file_link = own.join("restore_manifest.json");
        if std::os::windows::fs::symlink_file(&victim, &file_link).is_ok() && is_link(&file_link) {
            assert!(load(Store::User, &file_link).is_err(), "a linked store is not read");
            assert!(write_user_store(&file_link, &Manifest::default()).is_err());
            assert_eq!(std::fs::read(&victim).unwrap(), b"{\"entries\":[]}", "the link target is untouched");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // Both stores share the existing format, so an old manifest moves between
    // them as-is, and an ignored entry survives a rewrite byte-for-byte.
    #[test]
    fn user_store_rewrite_keeps_ignored_entries() {
        let s = temp_stores("rewrite");
        let user = s.user.clone().unwrap();
        let old = r#"{"entries":[
          {"id":"tw","label":"T","captured_at":1,"reboot_to_revert":false,
           "target":{"domain":"Registry","key":"HKCU:\\Software\\Microsoft\\GameBar","name":"V","original":{"type":"Dword","data":3}}},
          {"id":"pw","label":"P","captured_at":2,"reboot_to_revert":false,
           "target":{"domain":"PowerValueIndex","sub_guid":"a","setting_guid":"b","original_ac":1,"original_dc":2}}
        ]}"#;
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, old).unwrap();
        capture_in(&s, false, "dvr", "DVR", reg_t(HKCU_K, "GameDVR_Enabled"), false).unwrap();
        let back = on_disk(&user);
        assert_eq!(back.len(), 3);
        assert!(back.iter().any(|e| e.id == "pw" && matches!(e.target, RestoreTarget::PowerValueIndex { original_ac: 1, .. })));
        assert!(back.iter().any(|e| e.id == "tw" && matches!(&e.target, RestoreTarget::Registry { original: Some(RegValue::Dword(3)), .. })));
        assert!(!user.with_extension("tmp").exists(), "temp file committed");
    }

    // REG_EXPAND_SZ must come back as REG_EXPAND_SZ (byte-exact), not REG_SZ.
    #[test]
    fn expand_sz_original_keeps_its_type() {
        let key = "HKCU:\\Software\\GridLock\\__resttest_expand__";
        let text: Vec<u8> = "%USERPROFILE%\\x\0"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        reg_apply(key, "P", Some(&RegValue::Raw { ty: 2 /* REG_EXPAND_SZ */, bytes: text.clone() })).unwrap();
        match reg_read_original(key, "P") {
            Ok(Some(RegValue::Raw { ty: 2, bytes })) => assert_eq!(bytes, text),
            other => panic!("expected raw REG_EXPAND_SZ, got {other:?}"),
        }
        let _ = reg_apply(key, "P", None);
        assert!(matches!(reg_read_original(key, "P"), Ok(None)), "absent ⇒ Ok(None)");
    }

    // A restore can never write outside the registry allowlist or into a
    // protected key, whatever the manifest says.
    #[test]
    fn reg_apply_refuses_keys_apply_registry_would() {
        assert!(reg_apply("HKLM:\\SOFTWARE\\Classes\\exefile\\shell\\open\\command", "", None).is_err());
        assert!(reg_apply("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "x", None).is_err());
    }
}
