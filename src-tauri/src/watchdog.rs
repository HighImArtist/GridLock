// ════════════════════════════════════════════════════════════
// BOOT WATCHDOG — pending-revert marker + boot-count auto-rollback (P1c)
// ════════════════════════════════════════════════════════════
// Reboot-to-revert levers (MSI mode / interrupt affinity today, BCD later) write
// registry values that only take effect at the NEXT boot — and a bad value can
// stop the machine from ever reaching the desktop. The restore manifest can undo
// them, but only while the app can run; a bricked boot is exactly when it can't.
//
// This module is that safety net. Before such a lever's change can take effect we
// ARM a self-contained "pending revert" marker in ProgramData holding the exact
// registry operations that undo the change. The companion LocalSystem service
// (gridlock-svc) runs at every boot and calls `boot_tick`:
//   • not armed             → nothing to do.
//   • armed, desktop reached → the change is good → DISARM (commit).
//   • armed, N failed boots  → replay the undo ops → DISARM (auto-rollback).
// A single boot that reaches the desktop commits the change; N consecutive boots
// that never reach it roll the change back — so a lever can never permanently
// brick the machine.
//
// SELF-CONTAINED BY DESIGN: the marker carries RAW registry undo ops, so the
// service needs only serde + the Win32 registry API — no restore/power/nvapi/
// tauri code — and stays a tiny, dependency-light binary. This file is compiled
// both into the app (`mod watchdog`) and, via `#[path]`, into gridlock-svc, so it
// MUST NOT reference any `crate::` item.

// Shared by two binaries that each use a DIFFERENT subset of this surface — the
// app arms/commits/disarms, the service boot-ticks and rolls back — so an export
// unused by one is exercised by the other (and by the tests). A module-level
// allow is the honest call here rather than per-item annotations on each side.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;

/// Consecutive boots that fail to reach the desktop before we auto-roll-back.
pub const DEFAULT_THRESHOLD: u32 = 3;

/// Two boot-id readings within this many seconds are treated as the SAME boot.
/// `boot_id()` = wall-clock of last boot (now − uptime); stable to ~1s within a
/// boot, shifted by far more than this across any real reboot. The slack absorbs
/// NTP clock corrections without ever mistaking a reboot for the same session.
const BOOT_EPSILON_SECS: i64 = 10;

// ── Schema ───────────────────────────────────────────────────
/// A single raw registry undo step. Self-describing so the service can replay it
/// with nothing but the Win32 registry API.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op")]
pub enum RegOp {
    /// Write `bytes` (REG type `ty`) back to `key`\\`name`.
    Set {
        key: String,
        name: String,
        ty: u32,
        bytes: Vec<u8>,
    },
    /// Delete `name` under `key` — the value did not exist before the lever.
    Delete { key: String, name: String },
}

impl RegOp {
    /// Build the undo op for a value whose pre-change state was `original`:
    /// `Some((ty,bytes))` ⇒ write it back, `None` ⇒ it didn't exist ⇒ delete.
    pub fn restore(key: &str, name: &str, original: Option<(u32, Vec<u8>)>) -> RegOp {
        match original {
            Some((ty, bytes)) => RegOp::Set { key: key.into(), name: name.into(), ty, bytes },
            None => RegOp::Delete { key: key.into(), name: name.into() },
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Pending {
    pub armed: bool,
    /// Boots so far that did NOT reach the desktop while this marker was armed.
    pub boot_count: u32,
    pub threshold: u32,
    pub reason: String,
    pub armed_at: u64,
    /// `boot_id()` captured when the lever was armed — lets us tell a confirm/tick
    /// in the SAME (pre-reboot) boot from one after the risky reboot.
    pub armed_boot_id: u64,
    /// The raw registry undo log replayed on auto-rollback.
    pub ops: Vec<RegOp>,
    /// Restore-manifest ids this revert mirrors, so the app can keep the two
    /// stores consistent when it commits or rolls back. The service ignores them.
    pub manifest_ids: Vec<String>,
}

/// Result of one boot's watchdog evaluation.
#[derive(Debug, PartialEq)]
pub enum Tick {
    /// No pending revert — normal boot.
    Idle,
    /// Armed and still within tolerance; caller should watch for the desktop.
    Watching { count: u32, threshold: u32 },
    /// Threshold reached — the undo ops were replayed and the marker cleared.
    RolledBack { count: u32, reverted: u32, errors: Vec<String> },
}

/// Result of a confirm-healthy attempt.
#[derive(Debug, PartialEq)]
pub enum Confirm {
    /// Nothing was armed.
    NotArmed,
    /// Armed, but still the same boot the lever was armed in (risky reboot has not
    /// happened yet) — committing now would defeat the guard, so it is a no-op.
    SameBoot,
    /// The change survived a real boot to the desktop — marker cleared.
    Committed,
}

// ── Persistence location ─────────────────────────────────────
/// The Windows directory as the SYSTEM reports it (`C:\Windows`) — never
/// `%SystemRoot%`/`%windir%`: a standard user can override those for their own
/// processes (HKCU\Environment), and an elevated GridLock inherits them, so a
/// tool path built from them could run the user's program as administrator.
pub fn windows_dir() -> String {
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    if n > 0 && n < buf.len() {
        String::from_utf16_lossy(&buf[..n])
    } else {
        "C:\\Windows".to_string()
    }
}

/// `<Windows drive>:\ProgramData`, derived from the system Windows directory —
/// NOT from `%ProgramData%`. The app runs with the user's environment (which a
/// standard user can redirect via HKCU\Environment) and the service trusts what
/// it finds here, so the location must not be user-steerable.
pub fn program_data() -> PathBuf {
    let win = windows_dir();
    let drive = match win.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:", *d as char),
        _ => "C:".to_string(),
    };
    PathBuf::from(format!("{drive}\\ProgramData"))
}

fn data_dir() -> PathBuf {
    // Self-contained (does not call restore::data_dir) so the service stays lean.
    let dir = program_data().join("GridLock");
    let _ = std::fs::create_dir_all(&dir);
    // SECURITY (S6): this directory holds the pending-revert marker the LocalSystem
    // watchdog REPLAYS as registry writes at boot. Left at ProgramData's default
    // ACL a standard user could plant a marker and have it executed as SYSTEM, so
    // we lock it to SYSTEM + Administrators the moment it exists.
    harden_data_dir_acls(&dir);
    dir
}

/// Create + lock down the shared data dir. Idempotent (the ACL pass runs once per
/// process); call early at app/service startup so the directory is hardened before
/// anything trusts a file in it.
pub fn harden_data_dir() {
    let _ = data_dir();
}

// Take ownership for Administrators, then strip inherited ACEs and grant Full only
// to SYSTEM (S-1-5-18) and the local Administrators group (S-1-5-32-544) —
// well-known SIDs to dodge localized names. Ownership matters: ProgramData lets
// any user create a subfolder, and an owner keeps WRITE_DAC — a user who
// pre-created GridLock\ could simply re-grant themselves access after the DACL
// reset. `/setowner` is applied to the directory only (not /T), so a file a user
// planted earlier keeps its untrusted owner and `marker_owner_trusted` refuses
// it. (OI)(CI) so new state files inherit the lockdown. Runs once per process;
// best-effort via the absolute-path icacls (needs admin/SYSTEM — a non-elevated
// app's attempt fails harmlessly and the next elevated run or the service fixes it).
//
// The grant is applied to the DIRECTORY only; existing children are then reset to
// inherit from it. An earlier version ran `/inheritance:r /grant:r …(OI)(CI)` with
// /T, which could leave a FILE with its inherited ACEs stripped and nothing
// granted — an empty DACL that even an elevated GridLock can't read ("couldn't
// read …restore_manifest.json: Access is denied"). `/reset` repairs such files.
fn harden_data_dir_acls(dir: &Path) {
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    let root = windows_dir();
    let icacls = format!("{root}\\System32\\icacls.exe");
    let _ = std::process::Command::new(&icacls)
        .arg(dir)
        .args(["/setowner", "*S-1-5-32-544", "/C", "/Q"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status();
    let _ = std::process::Command::new(&icacls)
        .arg(dir)
        .args([
            "/inheritance:r",
            "/C",
            "/Q",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status();
    // Everything already inside: inherit exactly the directory's lockdown (and
    // drop any extra ACEs a pre-hardening file carried). Owners are untouched.
    let _ = std::process::Command::new(&icacls)
        .arg(dir.join("*"))
        .args(["/reset", "/T", "/C", "/Q"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status();
}

/// Repair a data-dir file an elevated GridLock can't open: reset its ACL to
/// inherit the directory's (SYSTEM + Administrators). Only for a file owned by
/// SYSTEM or Administrators — one GridLock itself wrote — so a file someone else
/// planted is never made readable as if it were trusted. Returns whether the
/// reset ran successfully.
pub fn repair_inherited_acl(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    if !marker_owner_trusted(path) {
        return false;
    }
    let root = windows_dir();
    std::process::Command::new(format!("{root}\\System32\\icacls.exe"))
        .arg(path)
        .args(["/reset", "/C", "/Q"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .is_ok_and(|s| s.success())
}

/// True when `path` is owned by LocalSystem or BUILTIN\Administrators — i.e. it
/// was written by the elevated app (an elevated admin token's default owner is
/// the Administrators group) or by the service. A marker owned by anyone else was
/// planted while the directory was still writable and must never be replayed.
fn marker_owner_trusted(path: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    };
    let Ok(w) = wide_checked(&path.to_string_lossy()) else { return false };
    let mut owner = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let status = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            &mut sd,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let trusted = unsafe {
        IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
            || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool()
    };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    trusted
}

/// The marker file. The app and the service both derive this one hard path; there
/// is NO environment override in release (a redirectable path the LocalSystem
/// service trusts would be an escalation vector). Tests drive the path-injectable
/// `*_at()` functions directly instead.
fn marker_path() -> PathBuf {
    data_dir().join("pending_revert.json")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Approximate wall-clock (unix seconds) of the last boot: `now − uptime`. Stable
/// within a boot, changes across reboots — see `BOOT_EPSILON_SECS`.
fn boot_id() -> u64 {
    let uptime_secs = unsafe { GetTickCount64() } / 1000;
    now_secs().saturating_sub(uptime_secs)
}

fn same_boot(a: u64, b: u64) -> bool {
    (a as i64 - b as i64).abs() <= BOOT_EPSILON_SECS
}

// ── Marker I/O (atomic, path-injectable) ─────────────────────
fn read_at(path: &Path) -> Option<Pending> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn write_at(path: &Path, p: &Pending) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| format!("write watchdog marker: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("commit watchdog marker: {e}"))
}

fn clear_at(path: &Path) {
    let _ = std::fs::remove_file(path);
}

// ── Core state machine (boot id injected so tests are deterministic) ──
fn arm_at(
    path: &Path,
    mut ops: Vec<RegOp>,
    mut ids: Vec<String>,
    reason: &str,
    boot: u64,
) -> Result<(), String> {
    let mut p = read_at(path).unwrap_or_default();
    // Combine the reason BEFORE appending (we test whether ops were empty).
    if p.ops.is_empty() {
        p.reason = reason.to_string();
    } else if !reason.is_empty() {
        p.reason = format!("{}; {}", p.reason, reason);
    }
    p.armed = true;
    p.threshold = if p.threshold == 0 { DEFAULT_THRESHOLD } else { p.threshold };
    // A fresh arm restarts the trial — none of these levers has faced a reboot yet.
    p.boot_count = 0;
    p.armed_at = now_secs();
    p.armed_boot_id = boot;
    // First-write-wins per value: the marker must hold each value's state from
    // BEFORE the first lever change. A re-apply's ops were captured from the
    // already-changed value, so replaying them would "restore" the bad state.
    ops.retain(|op| !p.ops.iter().any(|old| same_target(old, op)));
    p.ops.append(&mut ops);
    p.manifest_ids.append(&mut ids);
    write_at(path, &p)
}

fn confirm_at(path: &Path, current_boot: u64) -> Confirm {
    let Some(p) = read_at(path) else { return Confirm::NotArmed };
    if !p.armed {
        return Confirm::NotArmed;
    }
    if same_boot(current_boot, p.armed_boot_id) {
        // The risky reboot hasn't happened — do NOT commit (that would disarm the
        // guard while the dangerous values are still pending their first boot).
        return Confirm::SameBoot;
    }
    clear_at(path);
    Confirm::Committed
}

fn boot_tick_at(path: &Path, current_boot: u64) -> Tick {
    let Some(mut p) = read_at(path) else { return Tick::Idle };
    if !p.armed {
        return Tick::Idle;
    }
    let threshold = if p.threshold == 0 { DEFAULT_THRESHOLD } else { p.threshold };
    if same_boot(current_boot, p.armed_boot_id) {
        // Service ran in the same boot the lever was armed (change not yet
        // effective) — never count this as a failed boot.
        return Tick::Watching { count: p.boot_count, threshold };
    }
    // Count this boot as failed FIRST and persist it, so a hard crash later in this
    // boot still leaves the increment recorded. The desktop-reached path (the
    // service's confirm) clears the whole marker when the boot turns out fine.
    p.boot_count += 1;
    let _ = write_at(path, &p);
    if p.boot_count >= threshold {
        let (reverted, errors) = replay(&p.ops);
        clear_at(path);
        Tick::RolledBack { count: p.boot_count, reverted, errors }
    } else {
        Tick::Watching { count: p.boot_count, threshold }
    }
}

fn op_target(op: &RegOp) -> (String, String) {
    match op {
        RegOp::Set { key, name, .. } | RegOp::Delete { key, name } => {
            (normalize_reg_key(key), name.trim().to_ascii_lowercase())
        }
    }
}

fn same_target(a: &RegOp, b: &RegOp) -> bool {
    op_target(a) == op_target(b)
}

/// Replay every undo op best-effort. Returns (ops applied, per-op errors).
fn replay(ops: &[RegOp]) -> (u32, Vec<String>) {
    let mut ok = 0u32;
    let mut errs = Vec::new();
    for op in ops {
        match apply_regop(op) {
            Ok(()) => ok += 1,
            Err(e) => errs.push(e),
        }
    }
    (ok, errs)
}

// ── Public API (real marker path + live boot id) ─────────────
/// Arm a pending revert: `ops` undo the change, `ids` are the matching restore-
/// manifest entries, `reason` is shown in the UI. Idempotent-ish — re-arming
/// appends ops/ids and restarts the boot trial.
pub fn arm(ops: Vec<RegOp>, ids: Vec<String>, reason: &str) -> Result<(), String> {
    arm_at(&marker_path(), ops, ids, reason, boot_id())
}

/// The current boot reached a usable state (the app launched, or the service saw
/// the desktop) — commit the pending change. No-op unless we've actually rebooted
/// since arming, so the app may call this on every startup safely.
pub fn confirm_healthy() -> Confirm {
    confirm_at(&marker_path(), boot_id())
}

/// One boot's evaluation — called by gridlock-svc at startup. A marker whose
/// owner isn't SYSTEM/Administrators is discarded unread (see
/// `marker_owner_trusted`): replaying it would run attacker-chosen registry
/// writes as SYSTEM.
pub fn boot_tick() -> Tick {
    let path = marker_path();
    if path.exists() && !marker_owner_trusted(&path) {
        clear_at(&path);
        return Tick::Idle;
    }
    boot_tick_at(&path, boot_id())
}

/// Cancel a pending revert without rolling back (user explicitly accepted the
/// change). Clears the marker.
pub fn disarm() {
    clear_at(&marker_path());
}

/// JSON status for the frontend (Restore Points / MSI panels).
pub fn status_json() -> Value {
    match read_at(&marker_path()) {
        Some(p) if p.armed => json!({
            "ok": true,
            "armed": true,
            "boot_count": p.boot_count,
            "threshold": if p.threshold == 0 { DEFAULT_THRESHOLD } else { p.threshold },
            "reason": p.reason,
            "armed_at": p.armed_at,
            "pending_ops": p.ops.len(),
            "manifest_ids": p.manifest_ids,
        }),
        _ => json!({ "ok": true, "armed": false }),
    }
}

// ── Self-contained registry writer (mirror of restore::reg_apply) ──
/// UTF-16 + terminating NUL for a Win32 `PCWSTR`, refusing a string that already
/// contains a NUL: the API would stop there and act on a shorter key/name than
/// the one the deny-list and scope checks matched. (Self-contained twin of
/// `regcore::wide_checked` — this file can't reference `crate::` items.)
fn wide_checked(s: &str) -> Result<Vec<u16>, String> {
    if s.contains('\0') {
        return Err("refused: registry key or value name contains a NUL character".into());
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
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

// Normalize a registry key for deny-list matching: lowercase, unify `/`→`\`, and
// collapse runs of `\` to one. Defeats case / forward-slash / doubled-separator
// spellings that would otherwise slip a forbidden key past a raw `contains`.
/// Case-fold one character the way the registry compares names: Windows
/// upper-cases both sides (so `ı` matches `I` and `ſ` matches `S`), then we
/// lower-case ASCII for matching against the lowercase deny-list.
fn fold_char(ch: char) -> char {
    let mut up = ch.to_uppercase();
    let c = match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => ch, // multi-char uppercase (e.g. ß) — Windows keeps these as-is
    };
    c.to_ascii_lowercase()
}

/// A value name folded like `normalize_reg_key` folds keys.
pub fn fold_name(name: &str) -> String {
    name.trim().chars().map(fold_char).collect()
}

pub fn normalize_reg_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut last_sep = false;
    for ch in key.chars() {
        let c = if ch == '/' { '\\' } else { fold_char(ch) };
        if c == '\\' {
            if !last_sep {
                out.push('\\');
            }
            last_sep = true;
        } else {
            out.push(c);
            last_sep = false;
        }
    }
    out
}

/// S3 HARD DENY-LIST — registry writes GridLock must NEVER perform, shared by the
/// app's `apply_registry` (checked after its allowlist) and the LocalSystem
/// watchdog's marker replay (`apply_regop`). Blocks anything that could disable a
/// platform security boundary (VBS/HVCI, Secure Boot, Code Integrity, Credential
/// Guard / LSA, Defender, UAC), hijack execution (IFEO Debugger, Winlogon shell,
/// service binary/start config), or kill kernel anti-cheat — at any spelling.
/// The curated tweak catalog never touches these, so this only stops a malicious
/// or compromised caller (or a forged pending-revert marker).
pub fn is_protected_reg_write(key: &str, name: &str) -> bool {
    // Fail closed on an embedded NUL (or a control character in the key): the
    // native API reads only up to the first NUL, so `EnableLUA\0x` or `…\Run\0x`
    // would slip past every match below yet write the protected value.
    if name.contains('\0') || key.chars().any(char::is_control) {
        return true;
    }
    let k = normalize_reg_key(key);
    let n = fold_name(name);

    const FORBIDDEN_KEY: &[&str] = &[
        "deviceguard",                  // VBS / HVCI / Credential Guard (Control + Policies)
        "hypervisorenforced",           // HVCI value path
        "\\control\\ci",                // code integrity / test-signing config
        "\\control\\secureboot",        // Secure Boot
        "\\control\\lsa",               // LSA: LsaCfgFlags, RunAsPPL, *Packages → LSASS DLL load
        "image file execution options", // IFEO Debugger/GlobalFlag — silent exec hijack
        "\\silentprocessexit",           // MonitorProcess — runs a binary when a target exits
        "\\aedebug",                     // post-mortem Debugger — runs on any process crash
        "windows defender",             // Defender product + policy keys
        "windows advanced threat protection",
    ];
    if FORBIDDEN_KEY.iter().any(|p| k.contains(p)) {
        return true;
    }

    const ANTICHEAT_SVCS: &[&str] = &[
        "\\services\\vgk", "\\services\\vgc", "\\services\\beservice",
        "\\services\\bedaisy", "\\services\\easyanticheat", "\\services\\faceit",
        "\\services\\mhyprot", "\\services\\esea", "\\services\\xhunter",
        // Ricochet (Activision). NOT "\\services\\randgrid" — the real key is
        // `atvi-randgrid_sr`, so anchoring the prefix would never match.
        "randgrid",
    ];
    if ANTICHEAT_SVCS.iter().any(|p| k.contains(p)) {
        return true;
    }

    // Any service's binary / start-type config is the generic AC- & Defender-disable
    // and SYSTEM-code-exec vector — services are managed via tweak_action, never a
    // raw registry write.
    // Carve-out: AMD's V-Cache optimizer keeps per-app preferences as a value
    // literally named "Type" under its own Preferences\App\<name> subkeys. That
    // is preference data, not the driver's service type (which stays protected).
    let vcache_app_pref = n == "type" && k.contains("\\services\\amd3dvcache\\preferences\\app\\");
    if k.contains("\\services\\")
        && !vcache_app_pref
        && matches!(
            n.as_str(),
            "start" | "imagepath" | "type" | "delayedautostart"
                | "servicedll" | "objectname" | "failureactions" | "failurecommand"
        )
    {
        return true;
    }

    // Winlogon execution hijack (Userinit/Shell/Taskman sit under the allowlisted
    // …\Windows NT\…\Winlogon prefix).
    if k.contains("\\winlogon") && matches!(n.as_str(), "userinit" | "shell" | "taskman") {
        return true;
    }

    // AppInit_DLLs: a DLL injected into every process that loads user32.
    if k.contains("\\windows nt\\currentversion\\windows")
        && matches!(n.as_str(), "appinit_dlls" | "loadappinit_dlls")
    {
        return true;
    }

    // Autorun persistence (Run / RunOnce / RunServices … under any CurrentVersion,
    // incl. Policies\Explorer\Run). No tweak adds a startup entry, so a write here
    // can only be a compromised caller planting one.
    if k.contains("\\currentversion\\")
        && k.split('\\').any(|seg| {
            matches!(seg, "run" | "runonce" | "runonceex" | "runservices" | "runservicesonce")
        })
    {
        return true;
    }

    // UAC kill switches (disable UAC / its remote-restriction filter).
    matches!(n.as_str(), "enablelua" | "localaccounttokenfilterpolicy")
}

/// Apply one undo op natively. Create-or-open the key (so a value that needs
/// re-creating works) then set or delete. Deleting an already-absent value is a
/// success — the end state matches the intent.
/// The only registry subtree a marker may touch: a device's Interrupt Management
/// values under `Enum\` (the reboot-to-revert levers). Replay runs as SYSTEM, so
/// anything broader — even outside the deny-list (COM InprocServer32,
/// BootExecute, KnownDLLs…) — would turn a forged marker into code execution.
fn is_replayable_key(key: &str) -> bool {
    let k = normalize_reg_key(key);
    let device_irq = k.starts_with("hklm:\\system\\currentcontrolset\\enum\\")
        && k.contains("\\device parameters\\interrupt management\\");
    // Tests exercise replay against a scratch HKCU key (no admin needed).
    device_irq || (cfg!(test) && k.starts_with("hkcu:\\software\\gridlock\\__wd"))
}

pub fn apply_regop(op: &RegOp) -> Result<(), String> {
    let (key, name) = match op {
        RegOp::Set { key, name, .. } | RegOp::Delete { key, name } => (key, name),
    };
    if !is_replayable_key(key) {
        return Err(format!("refused registry key outside the watchdog's scope: {key}\\{name}"));
    }
    // S3: even a marker replayed as SYSTEM may never touch a security boundary —
    // belt-and-suspenders behind the data-dir ACL should a marker ever be forged.
    if is_protected_reg_write(key, name) {
        return Err(format!("refused protected registry key: {key}\\{name}"));
    }
    let (root, sub) = split_root(key).ok_or("Unsupported registry root")?;
    let sub_w = wide_checked(sub)?;
    let name_w = wide_checked(name)?;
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
            return Err(format!("open key failed (error {})", status.0));
        }
        let res = match op {
            RegOp::Set { ty, bytes, .. } => {
                let r = RegSetValueExW(
                    hkey,
                    PCWSTR(name_w.as_ptr()),
                    None,
                    REG_VALUE_TYPE(*ty),
                    Some(bytes),
                );
                if r != ERROR_SUCCESS {
                    Err(format!("write failed (error {})", r.0))
                } else {
                    Ok(())
                }
            }
            RegOp::Delete { .. } => {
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

    #[test]
    fn windows_dir_ignores_a_user_set_systemroot() {
        let real = windows_dir();
        let prev = std::env::var_os("SystemRoot");
        std::env::set_var("SystemRoot", "C:\\Users\\Public\\evil");
        let after = windows_dir();
        match prev {
            Some(v) => std::env::set_var("SystemRoot", v),
            None => std::env::remove_var("SystemRoot"),
        }
        assert_eq!(after, real);
        assert!(!after.to_ascii_lowercase().contains("evil"));
        assert!(after.len() >= 3 && after.as_bytes()[1] == b':', "{after}");
    }

    #[test]
    fn look_alike_letters_fold_like_windows() {
        // Windows upper-cases names to compare them: dotless ı -> I, long ſ -> S.
        let dg = "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\DeviceGuard";
        let dg_lookalike = "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Dev\u{0131}ceGuard";
        assert!(is_protected_reg_write(dg, "x"));
        assert!(is_protected_reg_write(dg_lookalike, "x"), "dotless-i spelling must still be protected");
        assert_eq!(normalize_reg_key(dg_lookalike), normalize_reg_key(dg));
        assert_eq!(fold_name("Enable\u{017F}omething"), "enablesomething");
        assert_eq!(fold_name(" Debugger "), "debugger");
    }
    use std::ffi::c_void as _cv;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("gridlock_wd_test_{name}.json"));
        let _ = std::fs::remove_file(&p);
        p
    }

    // DWORD REG type (4) — avoids importing the windows constant just for tests.
    fn dword_op(key: &str, name: &str, v: u32) -> RegOp {
        RegOp::Set { key: key.into(), name: name.into(), ty: 4, bytes: v.to_le_bytes().to_vec() }
    }

    #[test]
    fn arm_writes_armed_marker_with_ops() {
        let p = tmp("arm");
        let ops = vec![dword_op("HKCU:\\Software\\GridLock\\__wd__", "X", 1)];
        arm_at(&p, ops, vec!["msi_dev".into()], "MSI mode", 1000).unwrap();
        let s = status_at_for_test(&p);
        assert_eq!(s["armed"], json!(true));
        assert_eq!(s["boot_count"], json!(0));
        assert_eq!(s["threshold"], json!(DEFAULT_THRESHOLD));
        assert_eq!(s["pending_ops"], json!(1));
        let _ = std::fs::remove_file(&p);
    }

    // Same-boot confirm/tick must NOT commit or count — the risky reboot is still
    // pending, so disarming now would remove the guard before it ever ran.
    #[test]
    fn same_boot_is_inert() {
        let p = tmp("sameboot");
        arm_at(&p, vec![], vec![], "x", 5000).unwrap();
        assert_eq!(confirm_at(&p, 5003), Confirm::SameBoot, "within epsilon ⇒ same boot");
        assert_eq!(boot_tick_at(&p, 5003), Tick::Watching { count: 0, threshold: DEFAULT_THRESHOLD });
        assert!(read_at(&p).unwrap().armed, "marker still armed after same-boot tick");
        let _ = std::fs::remove_file(&p);
    }

    // A real reboot to the desktop commits on the first good boot.
    #[test]
    fn confirm_after_reboot_commits() {
        let p = tmp("commit");
        arm_at(&p, vec![], vec![], "x", 5000).unwrap();
        assert_eq!(confirm_at(&p, 9000), Confirm::Committed);
        assert!(read_at(&p).is_none(), "committed ⇒ marker removed");
        assert_eq!(confirm_at(&p, 9000), Confirm::NotArmed, "idempotent once cleared");
        let _ = std::fs::remove_file(&p);
    }

    // N desktop-less boots roll back and clear the marker; each boot counts once.
    #[test]
    fn repeated_failed_boots_roll_back() {
        let p = tmp("rollback");
        // No ops ⇒ replay is a no-op, so this test never touches the real registry.
        arm_at(&p, vec![], vec!["msi_dev".into()], "x", 1000).unwrap();
        // Distinct, post-reboot boot ids each time.
        assert_eq!(boot_tick_at(&p, 2000), Tick::Watching { count: 1, threshold: 3 });
        assert_eq!(boot_tick_at(&p, 3000), Tick::Watching { count: 2, threshold: 3 });
        match boot_tick_at(&p, 4000) {
            Tick::RolledBack { count, reverted, errors } => {
                assert_eq!(count, 3);
                assert_eq!(reverted, 0); // no ops
                assert!(errors.is_empty());
            }
            other => panic!("expected RolledBack, got {other:?}"),
        }
        assert!(read_at(&p).is_none(), "rollback clears the marker");
        assert_eq!(boot_tick_at(&p, 5000), Tick::Idle, "nothing left to do");
        let _ = std::fs::remove_file(&p);
    }

    // The self-contained writer round-trips on a no-admin HKCU key, and a delete of
    // an already-absent value is a success (end state matches intent).
    #[test]
    fn apply_regop_set_then_delete() {
        let key = "HKCU:\\Software\\GridLock\\__wd_apply__";
        let name = "Probe";
        apply_regop(&dword_op(key, name, 42)).expect("set ok");
        assert_eq!(read_dword(key, name), Some(42), "value written");
        let del = RegOp::Delete { key: key.into(), name: name.into() };
        apply_regop(&del).expect("delete ok");
        assert_eq!(read_dword(key, name), None, "value gone");
        apply_regop(&del).expect("delete of absent value is still ok");
    }

    // S3: the deny-list blocks every escalation/disable vector, at any spelling.
    #[test]
    fn deny_list_blocks_escalation_keys() {
        // value-name attacks (the historical LsaCfgFlags / RunAsPPL gap)
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Lsa", "LsaCfgFlags"));
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Lsa", "RunAsPPL"));
        // case + forward-slash + doubled-separator normalization
        assert!(is_protected_reg_write("hklm:/system/currentcontrolset/control//ci", "x"));
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\DeviceGuard", "Enabled"));
        // IFEO debugger hijack + Defender disable
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\sethc.exe", "Debugger"));
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows Defender", "DisableAntiSpyware"));
        // service binary redirect / start-type / anti-cheat
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\WinDefend", "ImagePath"));
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Foo", "Start"));
        assert!(is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\EasyAntiCheat", "Description"));
        // Winlogon shell hijack + UAC kill switch
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon", "Userinit"));
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System", "EnableLUA"));
        // AppInit_DLLs injection, crash/exit debugger hijacks
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Windows", "AppInit_DLLs"));
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug", "Debugger"));
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\SilentProcessExit\\a.exe", "MonitorProcess"));
        // autorun persistence, HKCU and HKLM, incl. RunOnceEx subkeys + policy Run
        assert!(is_protected_reg_write(
            "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "Updater"));
        assert!(is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\RunOnceEx\\0001", "x"));
        assert!(is_protected_reg_write(
            "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer\\Run", "1"));
    }

    // An embedded NUL fails closed: the native API would stop at it, so the
    // name/key it actually writes is the protected one the matches never saw.
    #[test]
    fn deny_list_fails_closed_on_nul() {
        let uac = "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";
        assert!(is_protected_reg_write(uac, "EnableLUA\0x"));
        assert!(is_protected_reg_write("HKCU:\\Software\\GridLock", "harmless\0"));
        assert!(is_protected_reg_write("HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\0x", "Updater"));
        assert!(is_protected_reg_write("HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Foo\0", "Description"));
        assert!(is_protected_reg_write("HKCU:\\Software\\Grid\rLock", "x"), "control characters in a key");
        assert!(wide_checked("EnableLUA\0x").is_err());
        assert_eq!(wide_checked("A").unwrap(), vec![b'A' as u16, 0]);
        // The SYSTEM replay refuses it too, before any native call.
        let irq = "HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\PCI\\X\\Device Parameters\\Interrupt Management\\Affinity Policy";
        assert!(apply_regop(&RegOp::Delete { key: irq.into(), name: "DevicePolicy\0x".into() }).is_err());
        assert!(apply_regop(&RegOp::Delete { key: format!("{irq}\0x"), name: "DevicePolicy".into() }).is_err());
    }

    // The deny-list must NOT flag the curated levers (no false positives that would
    // break a legitimate tweak or its auto-rollback).
    #[test]
    fn deny_list_allows_legitimate_tweaks() {
        assert!(!is_protected_reg_write(
            "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced", "TaskbarSi"));
        assert!(!is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\PCI\\DEV\\Device Parameters\\Interrupt Management\\MessageSignaledInterruptProperties", "MSISupported"));
        assert!(!is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection", "AllowTelemetry"));
        assert!(!is_protected_reg_write(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters", "SMB1"));
        // MMCSS game profile + a key that merely contains "run" in a segment name
        assert!(!is_protected_reg_write(
            "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile", "SystemResponsiveness"));
        assert!(!is_protected_reg_write(
            "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\BackgroundAccessApplications\\Runtime", "Disabled"));
    }

    // Replay is confined to device Interrupt Management values.
    #[test]
    fn apply_regop_refuses_keys_outside_scope() {
        let op = |key: &str| RegOp::Delete { key: key.into(), name: "x".into() };
        assert!(apply_regop(&op("HKLM:\\SOFTWARE\\Classes\\CLSID\\{0}\\InprocServer32")).is_err());
        assert!(apply_regop(&op("HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager")).is_err());
        assert!(apply_regop(&op("HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\PCI\\X\\Device Parameters")).is_err());
        assert!(is_replayable_key(
            "HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\PCI\\VEN_10DE\\4&1\\Device Parameters\\Interrupt Management\\Affinity Policy"));
    }

    // Re-arming the same value keeps the FIRST captured original.
    #[test]
    fn rearm_same_value_keeps_first_original() {
        let p = tmp("firstwins");
        arm_at(&p, vec![dword_op("HKCU:\\Software\\GridLock\\__wd__", "A", 1)], vec![], "1", 1000).unwrap();
        arm_at(&p, vec![dword_op("hkcu:/software/gridlock//__wd__", "a", 2)], vec![], "2", 2000).unwrap();
        let m = read_at(&p).unwrap();
        assert_eq!(m.ops.len(), 1);
        assert_eq!(m.ops[0], dword_op("HKCU:\\Software\\GridLock\\__wd__", "A", 1));
        let _ = std::fs::remove_file(&p);
    }

    // The SYSTEM replay path itself must refuse a forged protected op.
    #[test]
    fn apply_regop_refuses_protected_ops() {
        let op = RegOp::Set {
            key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Lsa".into(),
            name: "LsaCfgFlags".into(),
            ty: 4,
            bytes: 0u32.to_le_bytes().to_vec(),
        };
        assert!(apply_regop(&op).is_err(), "watchdog replay must refuse protected keys");
    }

    // Re-arming appends ops and combines reasons, restarting the trial at 0.
    #[test]
    fn rearm_appends_and_resets() {
        let p = tmp("rearm");
        arm_at(&p, vec![dword_op("HKCU:\\Software\\GridLock\\__wd__", "A", 1)], vec!["a".into()], "MSI A", 1000).unwrap();
        let _ = boot_tick_at(&p, 2000); // count → 1
        arm_at(&p, vec![dword_op("HKCU:\\Software\\GridLock\\__wd__", "B", 1)], vec!["b".into()], "MSI B", 2000).unwrap();
        let pend = read_at(&p).unwrap();
        assert_eq!(pend.boot_count, 0, "re-arm restarts the trial");
        assert_eq!(pend.ops.len(), 2, "ops appended");
        assert_eq!(pend.manifest_ids, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(pend.reason, "MSI A; MSI B");
        let _ = std::fs::remove_file(&p);
    }

    // ── tiny test-only helpers (path-injectable status + a HKCU dword read) ──
    fn status_at_for_test(path: &Path) -> Value {
        match read_at(path) {
            Some(p) if p.armed => json!({
                "armed": true, "boot_count": p.boot_count,
                "threshold": if p.threshold == 0 { DEFAULT_THRESHOLD } else { p.threshold },
                "pending_ops": p.ops.len(),
            }),
            _ => json!({ "armed": false }),
        }
    }

    fn read_dword(key: &str, name: &str) -> Option<u32> {
        use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_DWORD};
        let (root, sub) = split_root(key)?;
        let sub_w = wide_checked(sub).ok()?;
        let name_w = wide_checked(name).ok()?;
        let mut buf = 0u32;
        let mut size = 4u32;
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub_w.as_ptr()),
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut buf as *mut u32 as *mut _cv),
                Some(&mut size),
            )
        };
        if status == ERROR_SUCCESS {
            Some(buf)
        } else {
            None
        }
    }
}
