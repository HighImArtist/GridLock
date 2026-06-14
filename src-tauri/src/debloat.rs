// ════════════════════════════════════════════════════════════
// DeBloater backend — curated Appx remover + winget installer
// ════════════════════════════════════════════════════════════
// Two clean, isolated surfaces:
//   • App manager — a CURATED catalog of recognizable, safely-removable Store/UWP
//     apps (Paint, Teams, Solitaire…), each with a friendly name and a plain
//     explanation. `debloat_removable` reports which are currently installed;
//     `debloat_uninstall` removes one BY its Appx family name, which must be in
//     the catalog (allowlist — the frontend can't ask to remove anything else).
//     Removals are per-user and reinstallable from the Store.
//   • Installer — winget install by package id, validated against a fixed
//     CATALOG. The id selects a literal winget id; nothing else is interpolated.
//
// Classic Win32 uninstall is intentionally NOT exposed — fragile/higher-risk.

use crate::util::ps;

// ── Curated removable catalog ────────────────────────────────
// (appx family name, friendly name, plain explanation, include-in-auto-delete)
// Only well-known consumer apps that reinstall from the Store. System-critical
// packages, the Store, Photos, Calculator, Terminal, Snipping Tool, Game Bar and
// the runtimes apps depend on are deliberately absent.
const REMOVABLE: &[(&str, &str, &str, bool)] = &[
    ("MSTeams", "Microsoft Teams (personal)", "The consumer Teams chat app that auto-starts with Windows.", true),
    ("MicrosoftTeams", "Microsoft Teams (classic)", "The older pre-installed consumer Teams chat app.", true),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", "Microsoft's ad-supported card-game pack.", true),
    ("Microsoft.BingNews", "News", "Microsoft's news-feed app.", true),
    ("Microsoft.BingWeather", "Weather", "Microsoft's weather app.", true),
    ("Microsoft.SkypeApp", "Skype", "The pre-installed Skype calling app.", true),
    ("Microsoft.WindowsMaps", "Maps", "The Windows Maps app.", true),
    ("Microsoft.People", "People", "The contacts hub used by the Mail app.", true),
    ("Microsoft.GetHelp", "Get Help", "Microsoft's built-in support/help app.", true),
    ("Microsoft.Getstarted", "Tips", "The 'Tips' welcome/onboarding app.", true),
    ("Microsoft.Todos", "Microsoft To Do", "Microsoft's task & to-do list app.", true),
    ("Microsoft.PowerAutomateDesktop", "Power Automate", "Desktop task-automation builder.", true),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub", "Sends diagnostic feedback to Microsoft.", true),
    ("Microsoft.Microsoft3DViewer", "3D Viewer", "Views 3D models — legacy, rarely used.", true),
    ("Microsoft.MixedReality.Portal", "Mixed Reality Portal", "Windows MR setup, unused on most PCs.", true),
    ("Clipchamp.Clipchamp", "Clipchamp", "Microsoft's bundled video editor.", true),
    ("Microsoft.MicrosoftOfficeHub", "Office Hub", "The Microsoft 365 / 'Office' launcher tile.", true),
    ("Microsoft.OutlookForWindows", "New Outlook", "The new web-wrapper Outlook app.", true),
    ("Microsoft.549981C3F5F10", "Cortana", "Microsoft's voice assistant app.", true),
    // Recognizable but kept OUT of Auto-Delete (some users want them) — manual only:
    ("Microsoft.Paint", "Paint", "Windows' drawing & image-editing app.", false),
    ("Microsoft.WindowsCamera", "Camera", "The built-in webcam / photo app.", false),
    ("Microsoft.ZuneMusic", "Media Player", "Microsoft's music player (formerly Groove).", false),
    ("Microsoft.ZuneVideo", "Movies & TV", "Microsoft's video player & movie store.", false),
    ("microsoft.windowscommunicationsapps", "Mail & Calendar", "The built-in Mail and Calendar apps.", false),
    ("Microsoft.YourPhone", "Phone Link", "Links your phone to Windows.", false),
    ("Microsoft.MicrosoftStickyNotes", "Sticky Notes", "Desktop sticky-note app.", false),
    ("Microsoft.GamingApp", "Xbox", "The Xbox app and Game Pass store.", false),
    ("Microsoft.Windows.DevHome", "Dev Home", "Microsoft's developer dashboard.", false),
    ("MicrosoftCorporationII.QuickAssist", "Quick Assist", "Remote-assistance helper tool.", false),
];

/// Report the curated catalog with a live `installed` flag for each entry.
#[tauri::command]
pub async fn debloat_removable() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        // One cheap call: every installed package family name, one per line.
        let (stdout, stderr, ok) =
            ps("$ErrorActionPreference='SilentlyContinue'; Get-AppxPackage | ForEach-Object { $_.Name }");
        if !ok && stdout.is_empty() {
            return serde_json::json!({ "ok": false, "error": stderr });
        }
        let installed: std::collections::HashSet<String> =
            stdout.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        let apps: Vec<serde_json::Value> = REMOVABLE
            .iter()
            .map(|(appx, name, desc, _auto)| {
                serde_json::json!({
                    "appx": appx,
                    "name": name,
                    "desc": desc,
                    "installed": installed.contains(&appx.to_lowercase()),
                })
            })
            .collect();
        serde_json::json!({ "ok": true, "apps": apps })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn debloat_uninstall(name: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        // Allowlist: only catalog apps may be removed.
        let entry = REMOVABLE.iter().find(|(appx, _, _, _)| *appx == name);
        let Some((appx, friendly, _, _)) = entry else {
            return serde_json::json!({ "ok": false, "error": "That app is not in the removable catalog." });
        };
        // appx is a compile-time literal, but escape defensively anyway.
        let safe = appx.replace('\'', "''");
        let cmd = format!(
            "Get-AppxPackage -Name '{safe}' | Remove-AppxPackage -ErrorAction Stop"
        );
        let (_, stderr, ok) = ps(&cmd);
        serde_json::json!({
            "ok": ok,
            "msg": if ok { format!("Removed {friendly}") } else { String::new() },
            "error": if ok { String::new() }
                     else if stderr.is_empty() { "Removal failed (the app may be provisioned system-wide or in use)".to_string() }
                     else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn debloat_auto() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        // Auto-Delete targets the auto-safe subset of the curated catalog only —
        // all compile-time literals, nothing from the frontend reaches the shell.
        let list = REMOVABLE
            .iter()
            .filter(|(_, _, _, auto)| *auto)
            .map(|(appx, _, _, _)| format!("'{appx}'"))
            .collect::<Vec<_>>()
            .join(",");
        let cmd = format!(
            "$ErrorActionPreference='SilentlyContinue'; $removed=@(); \
             foreach ($t in @({list})) {{ \
               $p = Get-AppxPackage -Name $t; \
               if ($p) {{ try {{ $p | Remove-AppxPackage -ErrorAction Stop; $removed += $t }} catch {{}} }} \
             }} \
             ([pscustomobject]@{{ removed=@($removed) }}) | ConvertTo-Json -Compress"
        );
        let (stdout, stderr, ok) = ps(&cmd);
        let parsed: serde_json::Value =
            serde_json::from_str(stdout.trim()).unwrap_or(serde_json::Value::Null);
        let removed = parsed
            .get("removed")
            .map(|v| if v.is_array() { v.as_array().unwrap().len() } else if v.is_string() { 1 } else { 0 })
            .unwrap_or(0);
        serde_json::json!({
            "ok": ok,
            "msg": format!("Auto-Delete finished — {removed} bloatware app(s) removed"),
            "removed": removed,
            "error": if ok { String::new() } else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── Installer catalog ────────────────────────────────────────
// (id, winget package id, display name, category). The id is the only thing the
// frontend sends back to install; it must match an entry here (allowlist).
//
// NOTE: two ids could not be verified offline and may need a `winget search`
// confirmation on this machine — `Vencord.Vencord` and
// `Guru3D.DisplayDriverUninstaller`. A wrong id fails gracefully (winget reports
// "No package found"), it is never dangerous.
const CATALOG: &[(&str, &str, &str, &str)] = &[
    // Runtimes & Dev
    ("vs2022community", "Microsoft.VisualStudio.2022.Community", "Visual Studio 2022 Community", "Runtimes & Dev"),
    ("vs2022pro", "Microsoft.VisualStudio.2022.Professional", "Visual Studio 2022 Professional", "Runtimes & Dev"),
    ("vs2022ent", "Microsoft.VisualStudio.2022.Enterprise", "Visual Studio 2022 Enterprise", "Runtimes & Dev"),
    ("vs2019community", "Microsoft.VisualStudio.2019.Community", "Visual Studio 2019 Community", "Runtimes & Dev"),
    ("vcredist64", "Microsoft.VCRedist.2015+.x64", "VC++ Redistributable 2015–2022 (x64)", "Runtimes & Dev"),
    ("vcredist86", "Microsoft.VCRedist.2015+.x86", "VC++ Redistributable 2015–2022 (x86)", "Runtimes & Dev"),
    ("vcredist2013", "Microsoft.VCRedist.2013.x64", "VC++ Redistributable 2013 (x64)", "Runtimes & Dev"),
    ("vcredist2012", "Microsoft.VCRedist.2012.x64", "VC++ Redistributable 2012 (x64)", "Runtimes & Dev"),
    ("vcredist2010", "Microsoft.VCRedist.2010.x64", "VC++ Redistributable 2010 (x64)", "Runtimes & Dev"),
    ("vcredist2008", "Microsoft.VCRedist.2008.x64", "VC++ Redistributable 2008 (x64)", "Runtimes & Dev"),
    ("dotnet8", "Microsoft.DotNet.DesktopRuntime.8", ".NET Desktop Runtime 8", "Runtimes & Dev"),
    ("dotnet6", "Microsoft.DotNet.DesktopRuntime.6", ".NET Desktop Runtime 6", "Runtimes & Dev"),
    // Communication
    ("discord", "Discord.Discord", "Discord", "Communication"),
    ("vencord", "Vencord.Vencord", "Vencord (Discord mod)", "Communication"),
    ("signal", "OpenWhisperSystems.Signal", "Signal", "Communication"),
    // Launchers
    ("epic", "EpicGames.EpicGamesLauncher", "Epic Games Launcher", "Launchers"),
    ("ubisoft", "Ubisoft.Connect", "Ubisoft Connect", "Launchers"),
    ("ea", "ElectronicArts.EADesktop", "EA App", "Launchers"),
    // General Tools
    ("qbittorrent", "qBittorrent.qBittorrent", "qBittorrent", "General Tools"),
    ("firefox", "Mozilla.Firefox", "Firefox", "General Tools"),
    ("chrome", "Google.Chrome", "Google Chrome", "General Tools"),
    ("wireguard", "WireGuard.WireGuard", "WireGuard", "General Tools"),
    ("notepadpp", "Notepad++.Notepad++", "Notepad++", "General Tools"),
    ("vscode", "Microsoft.VisualStudioCode", "Visual Studio Code", "General Tools"),
    ("ddu", "Guru3D.DisplayDriverUninstaller", "Display Driver Uninstaller (DDU)", "General Tools"),
    // Customization
    ("rainmeter", "Rainmeter.Rainmeter", "Rainmeter (desktop widgets)", "Customization"),
    ("windhawk", "RamenSoftware.Windhawk", "Windhawk (Windows mods)", "Customization"),
];

#[tauri::command]
pub fn debloat_catalog() -> serde_json::Value {
    let apps: Vec<serde_json::Value> = CATALOG
        .iter()
        .map(|(id, _pkg, name, cat)| serde_json::json!({ "id": id, "name": name, "category": cat }))
        .collect();
    serde_json::json!({ "ok": true, "apps": apps })
}

#[tauri::command]
pub async fn debloat_install(id: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, pkg, label, _) = match CATALOG.iter().find(|(k, _, _, _)| *k == id) {
            Some(a) => *a,
            None => return serde_json::json!({ "ok": false, "error": "App not in the curated catalog" }),
        };
        let cmd = format!(
            "winget install --id {pkg} -e --silent \
             --accept-source-agreements --accept-package-agreements"
        );
        let (stdout, stderr, ok) = ps(&cmd);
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
