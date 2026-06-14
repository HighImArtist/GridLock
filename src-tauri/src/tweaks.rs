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
