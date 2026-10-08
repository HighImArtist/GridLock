// ════════════════════════════════════════════════════════════
// System Tweaks backend — service/task actions + winget app installer
// ════════════════════════════════════════════════════════════
// Registry tweaks go through the existing allowlisted `apply_registry`; this
// module covers the two things a registry write can't do:
//   • `tweak_action`   — fixed-allowlist service/scheduled-task/powercfg actions
//     (Chris-Titus-style switches). Every command is a string LITERAL keyed by
//     id; no frontend input is ever interpolated into the shell.
//   • `winget_install` — curated app catalog installed via winget by package id
//     from a fixed table. Same isolation: the id selects a literal, nothing else.
// None of these touch TPM, Secure Boot, VBS/HVCI or kernel drivers.

use crate::util::ps;

// (id, command, undo-friendly description)
const ACTIONS: &[(&str, &str, &str)] = &[
    (
        "diagtrack_off",
        "Stop-Service DiagTrack -Force -ErrorAction SilentlyContinue; Set-Service DiagTrack -StartupType Disabled",
        "Connected User Experiences & Telemetry service (DiagTrack) stopped and disabled",
    ),
    (
        "diagtrack_on",
        "Set-Service DiagTrack -StartupType Automatic; Start-Service DiagTrack",
        "DiagTrack service restored to automatic and started",
    ),
    (
        "telemetry_tasks_off",
        "Get-ScheduledTask -TaskPath '\\Microsoft\\Windows\\Application Experience\\','\\Microsoft\\Windows\\Customer Experience Improvement Program\\' -ErrorAction SilentlyContinue | Disable-ScheduledTask | Out-Null",
        "Compatibility-appraiser & CEIP scheduled tasks disabled",
    ),
    (
        "telemetry_tasks_on",
        "Get-ScheduledTask -TaskPath '\\Microsoft\\Windows\\Application Experience\\','\\Microsoft\\Windows\\Customer Experience Improvement Program\\' -ErrorAction SilentlyContinue | Enable-ScheduledTask | Out-Null",
        "Compatibility-appraiser & CEIP scheduled tasks re-enabled",
    ),
    (
        "sysmain_off",
        "Stop-Service SysMain -Force -ErrorAction SilentlyContinue; Set-Service SysMain -StartupType Disabled",
        "SysMain (Superfetch) stopped and disabled",
    ),
    (
        "sysmain_on",
        "Set-Service SysMain -StartupType Automatic; Start-Service SysMain",
        "SysMain (Superfetch) restored to automatic and started",
    ),
    (
        "hibernate_off",
        "powercfg /hibernate off",
        "Hibernation disabled — hiberfil.sys freed, Fast Startup off",
    ),
    (
        "hibernate_on",
        "powercfg /hibernate on",
        "Hibernation re-enabled (Fast Startup available again)",
    ),
    (
        "temp_clean",
        "Remove-Item -Path \"$env:TEMP\\*\" -Recurse -Force -ErrorAction SilentlyContinue; Remove-Item -Path 'C:\\Windows\\Temp\\*' -Recurse -Force -ErrorAction SilentlyContinue; 'cleaned'",
        "User and system temp folders cleaned (files in use are skipped)",
    ),
];

#[tauri::command]
pub async fn tweak_action(id: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, cmd, desc) = match ACTIONS.iter().find(|(k, _, _)| *k == id) {
            Some(a) => *a,
            None => return serde_json::json!({ "ok": false, "error": "Unknown tweak action" }),
        };
        let (_, stderr, ok) = ps(cmd);
        serde_json::json!({
            "ok": ok,
            "msg": desc,
            "error": if ok { String::new() } else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// Curated installer catalog: (id, winget package id, label).
const APPS: &[(&str, &str, &str)] = &[
    ("brave", "Brave.Brave", "Brave Browser"),
    ("mullvad", "MullvadVPN.MullvadVPN", "Mullvad VPN"),
    ("steam", "Valve.Steam", "Steam"),
    ("spotify", "Spotify.Spotify", "Spotify"),
    ("bitwarden", "Bitwarden.Bitwarden", "Bitwarden"),
    ("signal", "OpenWhisperSystems.Signal", "Signal"),
    ("simplewall", "Henry++.simplewall", "simplewall"),
    ("shutup10", "OO-Software.ShutUp10", "O&O ShutUp10++"),
];

#[tauri::command]
pub async fn winget_install(id: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, pkg, label) = match APPS.iter().find(|(k, _, _)| *k == id) {
            Some(a) => *a,
            None => return serde_json::json!({ "ok": false, "error": "App not in the curated catalog" }),
        };
        // Defence in depth: the id is a literal, but it is spliced into a command
        // line, so refuse anything that isn't a plain winget id (unit-tested too).
        if !crate::debloat::is_winget_id(pkg) {
            return serde_json::json!({ "ok": false, "error": "Invalid package id in catalog" });
        }
        let cmd = format!(
            "winget install --id {pkg} -e --silent \
             --accept-source-agreements --accept-package-agreements"
        );
        let (stdout, stderr, ok) = ps(&cmd);
        // winget reports "already installed" as a failure exit on some versions —
        // surface it honestly as a no-op success.
        let already = stdout.contains("already installed") || stderr.contains("already installed");
        serde_json::json!({
            "ok": ok || already,
            "msg": if already { format!("{label} is already installed") }
                   else if ok { format!("{label} installed successfully") }
                   else { format!("{label} install failed") },
            "error": if ok || already { String::new() } else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ════════════════════════════════════════════════════════════
// Policy-style tweaks whose "off" is the ABSENCE of a value
// ════════════════════════════════════════════════════════════
// Many Windows policies (ConsumerFeatures, Delivery Optimization, Brave/Edge
// policies…) mean "not configured" when the value is missing — writing a 0 is
// not the same thing. `remove_registry` is the delete-side sibling of
// `apply_registry`: same allowlist + protected-key deny-list + elevation gate
// (regcore::check), and it captures the ORIGINAL value to the restore manifest
// before deleting, so the row's Undo and Restore Points can put it back.
// A tweak `id` is required — there is no uncaptured delete path.
#[tauri::command(async)]
pub fn remove_registry(key: String, name: String, id: String, label: Option<String>) -> serde_json::Value {
    if let Err(denied) = crate::regcore::check(&key, &name) {
        return serde_json::json!({ "ok": false, "error": denied.message(),
            "needs_admin": denied == crate::regcore::Denied::NeedsAdmin });
    }
    if id.trim().is_empty() {
        return serde_json::json!({ "ok": false, "error": "A tweak id is required to remove a value" });
    }
    let original = match crate::restore::reg_read_original(&key, &name) {
        Ok(v) => v,
        Err(e) => {
            return serde_json::json!({ "ok": false,
                "error": format!("Couldn't back up the current value, so nothing was changed: {e}") })
        }
    };
    // Nothing there ⇒ nothing to back up or delete; the end state already matches.
    if original.is_none() {
        return serde_json::json!({ "ok": true, "error": "" });
    }
    let entry_label = label.unwrap_or_else(|| name.clone());
    // No saved backup ⇒ no delete: the row's Undo relies on it.
    let res = crate::restore::change_with_backup(
        || Ok(original),
        |original| {
            let target = crate::restore::RestoreTarget::Registry { key: key.clone(), name: name.clone(), original };
            crate::restore::capture(&id, &entry_label, target, false)
        },
        || crate::regcore::delete_value(&key, &name),
    );
    match res {
        Ok(()) => serde_json::json!({ "ok": true, "error": "" }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

// ════════════════════════════════════════════════════════════
// Classic (Windows 10 style) right-click menu — Windows 11
// ════════════════════════════════════════════════════════════
// An EMPTY per-user InprocServer32 for the Win11 context-menu COM class makes
// Explorer fall back to the full classic menu. The key does not exist on a stock
// install, so "off" deletes the whole per-user CLSID key — exactly the Windows
// default. Fixed literal path; nothing from the frontend reaches the registry.
const CLASSIC_MENU_CLSID: &str = "HKCU:\\Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";

fn classic_menu_server_key() -> String {
    format!("{CLASSIC_MENU_CLSID}\\InprocServer32")
}

/// "on" | "off" | "other" (something else registered a real server there) | "unknown".
fn classic_menu_state() -> &'static str {
    match crate::regcore::read_value(&classic_menu_server_key(), "") {
        Ok(Some(v)) if v.is_empty() => "on",
        Ok(Some(_)) => "other",
        Ok(None) => "off",
        Err(_) => "unknown",
    }
}

#[tauri::command(async)]
pub fn classic_menu_status() -> serde_json::Value {
    serde_json::json!({ "ok": true, "state": classic_menu_state() })
}

#[tauri::command(async)]
pub fn classic_menu_set(on: bool) -> serde_json::Value {
    let key = classic_menu_server_key();
    if let Err(denied) = crate::regcore::check(&key, "") {
        return serde_json::json!({ "ok": false, "error": denied.message() });
    }
    if classic_menu_state() == "other" {
        return serde_json::json!({ "ok": false, "state": "other",
            "error": "Another program has registered its own handler here — GridLock leaves it alone." });
    }
    let res = if on {
        crate::regcore::write_value(&key, "", "", "string")
    } else {
        delete_hkcu_tree(CLASSIC_MENU_CLSID)
    };
    let state = classic_menu_state();
    match res {
        Ok(()) => serde_json::json!({ "ok": true, "state": state,
            "msg": if on { "Classic right-click menu enabled — sign out or restart Explorer to see it" }
                   else { "Windows 11 right-click menu restored — sign out or restart Explorer to see it" } }),
        Err(e) => serde_json::json!({ "ok": false, "state": state, "error": e }),
    }
}

/// Delete an HKCU key and everything under it. Absent already ⇒ success.
fn delete_hkcu_tree(key: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
    let sub = key.strip_prefix("HKCU:\\").ok_or("HKCU keys only")?;
    let w = crate::regcore::wide_checked(sub)?;
    let st = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(w.as_ptr())) };
    if st == ERROR_SUCCESS || st == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Registry delete failed (error {})", st.0))
    }
}

// ════════════════════════════════════════════════════════════
// Ultimate Performance power plan — desktops only
// ════════════════════════════════════════════════════════════
// Enabling reuses powercore's "ultra" switch (GridLock's own fixed-GUID copy of
// the hidden template) after capturing the active scheme. Disabling goes back
// to the captured plan (or Balanced) and deletes ONLY GridLock's copy — never
// `powercfg /restoredefaultschemes`, which would wipe every custom plan.
const ULTIMATE_ID: &str = "tw-ultimate";

/// Some(true) = the system reports a battery (laptop/tablet), Some(false) = no
/// system battery, None = Windows couldn't tell.
fn has_battery() -> Option<bool> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    battery_from_flag(s.BatteryFlag)
}

/// SYSTEM_POWER_STATUS.BatteryFlag: 128 = no system battery, 255 = unknown.
fn battery_from_flag(flag: u8) -> Option<bool> {
    match flag {
        128 => Some(false),
        255 => None,
        _ => Some(true),
    }
}

#[tauri::command(async)]
pub fn ultimate_status() -> serde_json::Value {
    let battery = has_battery();
    serde_json::json!({
        "ok": true,
        "has_battery": battery,
        "desktop": battery == Some(false),
        "active": crate::powercore::ultimate_active(),
    })
}

#[tauri::command(async)]
pub fn ultimate_set(on: bool) -> serde_json::Value {
    if on {
        match has_battery() {
            Some(false) => {}
            Some(true) => return serde_json::json!({ "ok": false,
                "error": "This PC has a battery. Ultimate Performance keeps the CPU out of its power-saving states, which costs battery life and adds heat on laptops — GridLock only offers it on desktops." }),
            None => return serde_json::json!({ "ok": false,
                "error": "Windows couldn't say whether this PC has a battery, so GridLock won't enable Ultimate Performance." }),
        }
        // The plan to go back to is saved first; without it, nothing changes.
        let Some(orig) = crate::powercore::get_active_scheme() else {
            return serde_json::json!({ "ok": false, "active": crate::powercore::ultimate_active(),
                "error": "Couldn't read the active power plan to back it up, so nothing was changed." });
        };
        if let Err(e) = crate::restore::capture(
            ULTIMATE_ID,
            "Ultimate Performance power plan",
            crate::restore::RestoreTarget::PowerActiveScheme { original_guid: orig },
            false,
        ) {
            return serde_json::json!({ "ok": false, "active": crate::powercore::ultimate_active(),
                "error": crate::restore::not_saved(&e) });
        }
        return match crate::powercore::apply_profile("ultra") {
            Ok(_) => serde_json::json!({ "ok": true, "active": crate::powercore::ultimate_active(),
                "msg": "Ultimate Performance power plan active" }),
            Err(e) => serde_json::json!({ "ok": false, "active": crate::powercore::ultimate_active(), "error": e }),
        };
    }
    // Off: back to the plan that was active before (if we captured it), else Balanced.
    let mut note = String::new();
    if crate::powercore::ultimate_active() {
        let back = crate::restore::restore_one_sync(ULTIMATE_ID.to_string());
        let restored = back.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if !restored || crate::powercore::ultimate_active() {
            if let Err(e) = crate::powercore::set_balanced() {
                return serde_json::json!({ "ok": false, "active": true, "error": e });
            }
            note = " (switched to Balanced)".into();
        }
    }
    match crate::powercore::delete_gridlock_ultimate() {
        Ok(()) => serde_json::json!({ "ok": true, "active": crate::powercore::ultimate_active(),
            "msg": format!("Ultimate Performance removed{note}") }),
        Err(e) => serde_json::json!({ "ok": false, "active": crate::powercore::ultimate_active(), "error": e }),
    }
}

// ════════════════════════════════════════════════════════════
// System Restore point — a safety net before batch changes
// ════════════════════════════════════════════════════════════
// Checkpoint-Computer (Windows PowerShell 5.1). Windows silently skips a new
// point when one was made in the last 24 hours (SystemRestorePointCreationFrequency);
// GridLock does NOT lower that limit — it reads the newest point before and
// after and tells the truth about which happened.
const RESTORE_POINT_PS: &str = r#"
$ErrorActionPreference = 'Stop'
function Get-Last { Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Sort-Object SequenceNumber | Select-Object -Last 1 }
$b = Get-Last
$err = ''
try { Checkpoint-Computer -Description 'GridLock - before system tweaks' -RestorePointType MODIFY_SETTINGS -WarningAction SilentlyContinue }
catch { $err = $_.Exception.Message }
$a = Get-Last
$when = ''
if ($a) { $when = ([Management.ManagementDateTimeConverter]::ToDateTime($a.CreationTime)).ToString('yyyy-MM-dd HH:mm') }
$created = [bool]($a -and (-not $b -or $a.SequenceNumber -ne $b.SequenceNumber))
[pscustomobject]@{ created = $created; last = $when; error = $err } | ConvertTo-Json -Compress
"#;

/// Turn the script's JSON into the UI result. Pure — unit-tested below.
fn interpret_restore_point(stdout: &str, stderr: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or(serde_json::Value::Null);
    if v.is_null() {
        let e = if stderr.trim().is_empty() { "Couldn't run System Restore" } else { stderr.trim() };
        return serde_json::json!({ "ok": false, "created": false, "error": e });
    }
    let created = v.get("created").and_then(|x| x.as_bool()).unwrap_or(false);
    let last = v.get("last").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let err = v.get("error").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if created {
        return serde_json::json!({ "ok": true, "created": true, "last": last,
            "msg": format!("Restore point created ({last})") });
    }
    if !err.is_empty() {
        return serde_json::json!({ "ok": false, "created": false, "last": last,
            "error": format!("No restore point was made: {err} System Restore may be turned off — check System Properties → System Protection.") });
    }
    if !last.is_empty() {
        return serde_json::json!({ "ok": true, "created": false, "throttled": true, "last": last,
            "msg": format!("Windows allows one new restore point per 24 hours — the newest is from {last}, so no new one was made. You can still roll back to that point.") });
    }
    serde_json::json!({ "ok": false, "created": false,
        "error": "No restore point was made and none exist — System Restore looks turned off for this drive. Turn it on in System Properties → System Protection." })
}

#[tauri::command(async)]
pub fn tweak_restore_point() -> serde_json::Value {
    if !crate::regcore::is_elevated() {
        return serde_json::json!({ "ok": false, "needs_admin": true,
            "error": "Creating a restore point needs administrator rights — restart GridLock as administrator." });
    }
    let (stdout, stderr, _) = ps(RESTORE_POINT_PS);
    interpret_restore_point(&stdout, &stderr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_and_app_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (id, _, _) in ACTIONS {
            assert!(seen.insert(*id), "duplicate action id {id}");
        }
        let mut seen = std::collections::HashSet::new();
        for (id, pkg, _) in APPS {
            assert!(seen.insert(*id), "duplicate app id {id}");
            assert!(crate::debloat::is_winget_id(pkg), "bad winget id {pkg}");
        }
    }

    #[test]
    fn battery_flag_maps_honestly() {
        assert_eq!(battery_from_flag(128), Some(false));
        assert_eq!(battery_from_flag(255), None);
        assert_eq!(battery_from_flag(1), Some(true));
        assert_eq!(battery_from_flag(8), Some(true)); // charging
    }

    #[test]
    fn restore_point_results_tell_the_truth() {
        let r = interpret_restore_point(r#"{"created":true,"last":"2026-10-07 10:00","error":""}"#, "");
        assert_eq!(r["ok"], true);
        assert_eq!(r["created"], true);
        let r = interpret_restore_point(r#"{"created":false,"last":"2026-10-07 09:00","error":""}"#, "");
        assert_eq!(r["ok"], true);
        assert_eq!(r["created"], false);
        assert_eq!(r["throttled"], true);
        let r = interpret_restore_point(r#"{"created":false,"last":"","error":"The service is disabled."}"#, "");
        assert_eq!(r["ok"], false);
        let r = interpret_restore_point(r#"{"created":false,"last":"","error":""}"#, "");
        assert_eq!(r["ok"], false);
        let r = interpret_restore_point("", "boom");
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"], "boom");
    }

    #[test]
    fn classic_menu_key_is_the_win11_menu_clsid() {
        assert!(crate::regcore::is_allowed(&classic_menu_server_key()));
        assert!(!crate::watchdog::is_protected_reg_write(&classic_menu_server_key(), ""));
        assert!(classic_menu_server_key().ends_with("{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\\InprocServer32"));
    }
}
