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
//
// Catalog data cross-checked against Chris Titus Tech's WinUtil
// (github.com/ChrisTitusTech/winutil, MIT, © 2022 CT Tech Group LLC): every
// winget id added here appears in its applications.json, and the extra Store
// apps come from its appx.json. Descriptions are GridLock's own.

use crate::util::ps;

// ── Curated removable catalog ────────────────────────────────
// (appx family name, friendly name, plain explanation, include-in-auto-delete)
// Only well-known consumer apps that reinstall from the Store. Deliberately
// ABSENT: the Store and App Installer, Photos, Snipping Tool, Notepad, Terminal,
// Edge/WebView2 (GridLock itself runs on WebView2), OneDrive, Game Bar and the
// Xbox Identity Provider / TCUI / speech overlay (games sign in through them),
// and the AI/CoreAI system packages (removing those needs a servicing hack).
// `auto` = part of the one-click Auto-delete. Anything people commonly use stays
// manual-only so a single click never takes something away by surprise.
pub(crate) const REMOVABLE: &[(&str, &str, &str, bool)] = &[
    ("MSTeams", "Microsoft Teams (personal)", "The consumer Teams chat app that auto-starts with Windows. Work or school Teams is a separate install and is not affected.", true),
    ("MicrosoftTeams", "Microsoft Teams (classic)", "The older pre-installed consumer Teams chat app.", true),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", "Microsoft's ad-supported card-game pack.", true),
    ("Microsoft.BingNews", "News", "Microsoft's news-feed app.", true),
    ("Microsoft.BingWeather", "Weather", "Microsoft's weather app. The taskbar weather widget is separate.", true),
    ("Microsoft.BingSearch", "Bing Search", "A Store app that adds Bing web search into Windows. Searching your own files and apps keeps working without it.", true),
    ("Microsoft.Copilot", "Copilot", "The Copilot AI chat app. Reinstallable from the Store if you want it back.", true),
    ("Microsoft.SkypeApp", "Skype", "The pre-installed Skype calling app (Skype itself has been retired).", true),
    ("Microsoft.WindowsMaps", "Maps", "The Windows Maps app.", true),
    ("Microsoft.People", "People", "The contacts hub used by the old Mail app.", true),
    ("Microsoft.GetHelp", "Get Help", "Microsoft's built-in support/help app.", true),
    ("Microsoft.Getstarted", "Tips", "The 'Tips' welcome/onboarding app.", true),
    ("Microsoft.Todos", "Microsoft To Do", "Microsoft's task & to-do list app. Your lists stay in your Microsoft account.", true),
    ("Microsoft.PowerAutomateDesktop", "Power Automate", "Desktop task-automation builder.", true),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub", "Sends bug reports and suggestions to Microsoft.", true),
    ("Microsoft.Microsoft3DViewer", "3D Viewer", "Views 3D models — legacy, rarely used.", true),
    ("Microsoft.MixedReality.Portal", "Mixed Reality Portal", "Windows MR headset setup, unused on most PCs.", true),
    ("Clipchamp.Clipchamp", "Clipchamp", "Microsoft's bundled video editor.", true),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365 (Office) hub", "A launcher tile for Microsoft 365. Installed Office apps are not affected.", true),
    ("Microsoft.549981C3F5F10", "Cortana", "Microsoft's retired voice assistant app.", true),
    // Recognizable but kept OUT of Auto-delete (plenty of people use them) — manual only:
    ("Microsoft.OutlookForWindows", "Outlook (new)", "The new Outlook mail app — on Windows 11 it is the default mail app, so only remove it if you use something else.", false),
    ("Microsoft.Paint", "Paint", "Windows' drawing & image-editing app.", false),
    ("Microsoft.WindowsCamera", "Camera", "The built-in webcam / photo app.", false),
    ("Microsoft.WindowsCalculator", "Calculator", "The Windows calculator.", false),
    ("Microsoft.WindowsAlarms", "Clock", "Alarms, timers, stopwatch and focus sessions.", false),
    ("Microsoft.WindowsSoundRecorder", "Sound Recorder", "Simple microphone recorder.", false),
    ("Microsoft.ZuneMusic", "Media Player", "Microsoft's music and video player (formerly Groove).", false),
    ("Microsoft.ZuneVideo", "Movies & TV", "Microsoft's video player & movie store.", false),
    ("microsoft.windowscommunicationsapps", "Mail & Calendar", "The old built-in Mail and Calendar apps.", false),
    ("Microsoft.YourPhone", "Phone Link", "Links your phone to Windows for texts, calls and photos.", false),
    ("MicrosoftWindows.CrossDevice", "Mobile devices", "Background connection to paired phones. Removing it can stop phone features in Settings and Phone Link from working.", false),
    ("Microsoft.StartExperiencesApp", "Widgets feed", "Powers the Widgets board (news, weather, sports). Removing it empties the board — GridLock's Registry tab can hide the Widgets button instead.", false),
    ("Microsoft.MicrosoftStickyNotes", "Sticky Notes", "Desktop sticky-note app.", false),
    ("Microsoft.GamingApp", "Xbox", "The Xbox app and PC Game Pass store. Game Pass titles need it.", false),
    ("Microsoft.Windows.DevHome", "Dev Home", "Microsoft's developer dashboard.", false),
    ("MicrosoftCorporationII.QuickAssist", "Quick Assist", "Remote-assistance helper. Scammers often ask victims to open it, so removing it is reasonable if nobody helps you remotely.", false),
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
            .map(|(appx, name, desc, auto)| {
                serde_json::json!({
                    "appx": appx,
                    "name": name,
                    "desc": desc,
                    "auto": auto,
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
// (id, winget package id, display name, category, short description). The id is
// the only thing the frontend sends back to install; it must match an entry here
// (allowlist). Every new id was checked against WinUtil's applications.json; the
// few older GridLock-only ids (older VC++ runtimes, VS 2019 / 2022 Pro & Ent,
// Rainmeter, Windhawk) are long-standing winget packages. A wrong id fails
// gracefully (winget reports "No package found"), it is never dangerous.
//
// Microsoft Store-only apps use `msstore:<product id>`; Steam games use
// `steam:<appid>` and open Steam's own install dialog (see `parse_source`).
//
// Left out on purpose: AnyDesk and VNC (remote-control tools often used in
// support scams — TeamViewer is included with that warning), auto-clickers (anti-cheat bans), RGB suites that
// load the WinRing0 driver, driver-updater tools, VirtualBox (its kernel drivers
// upset some anti-cheats) and OneDrive (already part of Windows).
pub(crate) const CATEGORIES: &[&str] = &[
    "Browsers",
    "Communication",
    "Gaming",
    "Steam games",
    "Security & Privacy",
    "Utilities",
    "Hardware & Diagnostics",
    "Multimedia",
    "Documents",
    "Development",
    "AI",
    "Microsoft & Runtimes",
    "Customization",
];

const BR: &str = "Browsers";
const CO: &str = "Communication";
const GA: &str = "Gaming";
const SE: &str = "Security & Privacy";
const UT: &str = "Utilities";
const HW: &str = "Hardware & Diagnostics";
const MM: &str = "Multimedia";
const DO: &str = "Documents";
const DE: &str = "Development";
const AI: &str = "AI";
const SG: &str = "Steam games";
const MS: &str = "Microsoft & Runtimes";
const CU: &str = "Customization";

pub(crate) const CATALOG: &[(&str, &str, &str, &str, &str)] = &[
    // Browsers
    ("brave", "Brave.Brave", "Brave", BR, "Chromium browser with ad and tracker blocking built in."),
    ("chrome", "Google.Chrome", "Google Chrome", BR, "Google's browser."),
    ("firefox", "Mozilla.Firefox", "Firefox", BR, "Mozilla's open-source browser."),
    ("librewolf", "LibreWolf.LibreWolf", "LibreWolf", BR, "Firefox with telemetry stripped and privacy defaults."),
    ("vivaldi", "Vivaldi.Vivaldi", "Vivaldi", BR, "Highly customisable Chromium browser."),
    ("waterfox", "Waterfox.Waterfox", "Waterfox", BR, "Privacy-minded Firefox fork."),
    ("zen", "Zen-Team.Zen-Browser", "Zen Browser", BR, "Firefox-based browser with vertical tabs and workspaces."),
    ("torbrowser", "TorProject.TorBrowser", "Tor Browser", BR, "Browses through the Tor network for anonymity."),
    ("mullvadbrowser", "MullvadVPN.MullvadBrowser", "Mullvad Browser", BR, "Tor Browser's anti-fingerprinting without the Tor network."),
    ("ungoogled", "eloston.ungoogled-chromium", "Ungoogled Chromium", BR, "Chromium with Google services removed."),
    // Communication
    ("discord", "Discord.Discord", "Discord", CO, "Voice, video and text chat for communities and gaming."),
    ("vesktop", "Vencord.Vesktop", "Vesktop", CO, "Lighter Discord desktop app with the Vencord mod built in."),
    ("signal", "OpenWhisperSystems.Signal", "Signal", CO, "End-to-end encrypted messenger."),
    ("telegram", "Telegram.TelegramDesktop", "Telegram", CO, "Cloud-based messenger."),
    ("element", "Element.Element", "Element", CO, "Client for the decentralised Matrix chat network."),
    ("slack", "SlackTechnologies.Slack", "Slack", CO, "Team chat and channels."),
    ("teams", "Microsoft.Teams", "Microsoft Teams", CO, "Microsoft's work chat and meetings app."),
    ("zoom", "Zoom.Zoom", "Zoom", CO, "Video meetings."),
    ("teamspeak", "TeamSpeakSystems.TeamSpeakClient", "TeamSpeak 3", CO, "Low-latency voice chat for gaming."),
    ("thunderbird", "Mozilla.Thunderbird", "Thunderbird", CO, "Open-source email and calendar client."),
    ("protonmail", "Proton.ProtonMail", "Proton Mail", CO, "Desktop app for Proton's encrypted email."),
    // Gaming
    ("steam", "Valve.Steam", "Steam", GA, "Valve's game store and launcher."),
    ("epic", "EpicGames.EpicGamesLauncher", "Epic Games Launcher", GA, "Epic Games Store and launcher."),
    ("ubisoft", "Ubisoft.Connect", "Ubisoft Connect", GA, "Ubisoft's launcher."),
    ("ea", "ElectronicArts.EADesktop", "EA App", GA, "Electronic Arts' launcher."),
    ("battlenet", "Blizzard.BattleNet", "Battle.net", GA, "Blizzard / Activision launcher."),
    ("gog", "GOG.Galaxy", "GOG Galaxy", GA, "GOG's DRM-free store and library."),
    ("heroic", "HeroicGamesLauncher.HeroicGamesLauncher", "Heroic Games Launcher", GA, "Open-source launcher for Epic, GOG and Amazon games."),
    ("playnite", "Playnite.Playnite", "Playnite", GA, "One library for games from every launcher."),
    ("itch", "ItchIo.Itch", "itch.io", GA, "Indie game store and launcher."),
    ("prism", "PrismLauncher.PrismLauncher", "Prism Launcher", GA, "Minecraft launcher with multiple instances and mods."),
    ("modrinth", "Modrinth.ModrinthApp", "Modrinth App", GA, "Minecraft mod and modpack manager."),
    ("roblox", "Roblox.Roblox", "Roblox", GA, "Roblox player."),
    ("geforcenow", "Nvidia.GeForceNow", "GeForce NOW", GA, "NVIDIA's cloud-gaming client."),
    ("moonlight", "MoonlightGameStreamingProject.Moonlight", "Moonlight", GA, "Streams games from your gaming PC to other devices."),
    ("sunshine", "LizardByte.Sunshine", "Sunshine", GA, "Self-hosted game-stream host for Moonlight."),
    ("parsec", "Parsec.Parsec", "Parsec", GA, "Low-latency remote play and desktop sharing."),
    // Security & Privacy
    ("bitwarden", "Bitwarden.Bitwarden", "Bitwarden", SE, "Open-source password manager."),
    ("keepassxc", "KeePassXCTeam.KeePassXC", "KeePassXC", SE, "Offline password manager — your vault stays a local file."),
    ("onepassword", "AgileBits.1Password", "1Password", SE, "Password manager."),
    ("protonpass", "Proton.ProtonPass", "Proton Pass", SE, "Encrypted password manager with email aliases."),
    ("mullvad", "MullvadVPN.MullvadVPN", "Mullvad VPN", SE, "No-account, flat-fee privacy VPN."),
    ("protonvpn", "Proton.ProtonVPN", "Proton VPN", SE, "No-logs VPN with a free tier."),
    ("wireguard", "WireGuard.WireGuard", "WireGuard", SE, "Fast, modern VPN tunnel client."),
    ("openvpn", "OpenVPNTechnologies.OpenVPNConnect", "OpenVPN Connect", SE, "Official OpenVPN client."),
    ("warp", "Cloudflare.Warp", "Cloudflare WARP", SE, "Cloudflare's encrypted DNS + tunnel."),
    ("tailscale", "Tailscale.Tailscale", "Tailscale", SE, "Private network between your own devices (WireGuard-based)."),
    ("simplewall", "Henry++.simplewall", "simplewall", SE, "Shows and blocks which programs talk to the internet."),
    ("wireshark", "WiresharkFoundation.Wireshark", "Wireshark", SE, "Network traffic analyser."),
    // Utilities
    ("7zip", "7zip.7zip", "7-Zip", UT, "Open-source archive manager."),
    ("nanazip", "M2Team.NanaZip", "NanaZip", UT, "7-Zip fork with the Windows 11 right-click menu."),
    ("everything", "voidtools.Everything", "Everything", UT, "Finds any file by name instantly."),
    ("files", "FilesCommunity.Files", "Files", UT, "Modern tabbed file manager."),
    ("wiztree", "AntibodySoftware.WizTree", "WizTree", UT, "Shows what is filling up your drive, fast."),
    ("bcuninstaller", "Klocman.BulkCrapUninstaller", "Bulk Crap Uninstaller", UT, "Removes many programs at once, including leftovers."),
    ("unigetui", "Devolutions.UniGetUI", "UniGetUI", UT, "Graphical front end for winget and other package managers."),
    ("autohotkey", "AutoHotkey.AutoHotkey", "AutoHotkey", UT, "Keyboard shortcuts and automation scripts."),
    ("flux", "flux.flux", "f.lux", UT, "Warms screen colour at night."),
    ("localsend", "LocalSend.LocalSend", "LocalSend", UT, "AirDrop-style file sharing over your local network."),
    ("dropbox", "Dropbox.Dropbox", "Dropbox", UT, "Cloud file sync."),
    ("googledrive", "Google.GoogleDrive", "Google Drive", UT, "Google's cloud file sync."),
    ("nextcloud", "Nextcloud.NextcloudDesktop", "Nextcloud", UT, "Sync client for a self-hosted Nextcloud."),
    ("protondrive", "Proton.ProtonDrive", "Proton Drive", UT, "End-to-end encrypted cloud storage."),
    ("rufus", "Rufus.Rufus", "Rufus", UT, "Makes bootable USB drives."),
    ("ventoy", "Ventoy.Ventoy", "Ventoy", UT, "Boot many ISO files from one USB drive."),
    ("glazewm", "glzr-io.glazewm", "GlazeWM", UT, "Tiling window manager."),
    ("policyplus", "Fleex255.PolicyPlus", "Policy Plus", UT, "Group Policy editor that also works on Home editions."),
    ("qbittorrent", "qBittorrent.qBittorrent", "qBittorrent", UT, "Open-source, ad-free BitTorrent client."),
    ("notepadpp", "Notepad++.Notepad++", "Notepad++", UT, "Fast text and code editor."),
    // Hardware & Diagnostics
    ("cpuz", "CPUID.CPU-Z", "CPU-Z", HW, "Shows CPU, motherboard and memory details."),
    ("gpuz", "TechPowerUp.GPU-Z", "GPU-Z", HW, "Shows graphics card details and sensors."),
    ("hwinfo", "REALiX.HWiNFO", "HWiNFO", HW, "In-depth hardware info and sensor logging."),
    ("hwmonitor", "CPUID.HWMonitor", "HWMonitor", HW, "Temperatures, voltages and fan speeds."),
    ("crystaldiskinfo", "CrystalDewWorld.CrystalDiskInfo", "CrystalDiskInfo", HW, "Drive health (SMART) monitor."),
    ("crystaldiskmark", "CrystalDewWorld.CrystalDiskMark", "CrystalDiskMark", HW, "Drive speed benchmark."),
    ("cinebench", "Maxon.CinebenchR23", "Cinebench R23", HW, "CPU rendering benchmark."),
    ("afterburner", "Guru3D.Afterburner", "MSI Afterburner", HW, "GPU monitoring, fan curves and overclocking."),
    ("ddu", "Wagnardsoft.DisplayDriverUninstaller", "Display Driver Uninstaller (DDU)", HW, "Fully removes NVIDIA/AMD/Intel graphics drivers before a clean install."),
    ("nvcleanstall", "TechPowerUp.NVCleanstall", "NVCleanstall", HW, "Install NVIDIA drivers with only the parts you choose."),
    ("processlasso", "BitSum.ProcessLasso", "Process Lasso", HW, "Process priority and CPU-affinity rules."),
    ("systeminformer", "WinsiderSS.SystemInformer", "System Informer", HW, "Advanced task manager and resource monitor."),
    // Multimedia
    ("vlc", "VideoLAN.VLC", "VLC", MM, "Plays almost any audio or video file."),
    ("mpv", "shinchiro.mpv", "mpv", MM, "Minimal, high-quality video player."),
    ("mpchc", "clsid2.mpc-hc", "MPC-HC", MM, "Lightweight classic media player."),
    ("obs", "OBSProject.OBSStudio", "OBS Studio", MM, "Screen recording and live streaming."),
    ("sharex", "ShareX.ShareX", "ShareX", MM, "Screenshots, screen recording and quick sharing."),
    ("audacity", "Audacity.Audacity", "Audacity", MM, "Audio recording and editing."),
    ("handbrake", "HandBrake.HandBrake", "HandBrake", MM, "Converts and compresses video."),
    ("gimp", "GIMP.GIMP.3", "GIMP", MM, "Open-source image editor."),
    ("paintnet", "dotPDN.PaintDotNet", "Paint.NET", MM, "Easy, fast image editor."),
    ("blender", "BlenderFoundation.Blender", "Blender", MM, "3D modelling, animation and rendering."),
    ("imageglass", "DuongDieuPhap.ImageGlass", "ImageGlass", MM, "Fast image viewer."),
    ("irfanview", "IrfanSkiljan.IrfanView", "IrfanView", MM, "Lightweight image viewer with batch tools."),
    ("foobar2000", "PeterPawlowski.foobar2000", "foobar2000", MM, "Customisable music player."),
    ("eartrumpet", "File-New-Project.EarTrumpet", "EarTrumpet", MM, "Per-app volume control in the tray."),
    ("calibre", "calibre.calibre", "Calibre", MM, "E-book library, viewer and converter."),
    ("jellyfinmp", "Jellyfin.JellyfinMediaPlayer", "Jellyfin Media Player", MM, "Player for a Jellyfin media server."),
    ("kodi", "XBMCFoundation.Kodi", "Kodi", MM, "Home-theatre media centre."),
    ("plex", "Plex.Plex", "Plex", MM, "Player for a Plex media server."),
    // Documents
    ("libreoffice", "TheDocumentFoundation.LibreOffice", "LibreOffice", DO, "Free office suite."),
    ("onlyoffice", "ONLYOFFICE.DesktopEditors", "ONLYOFFICE", DO, "Office suite with strong Microsoft Office compatibility."),
    ("acrobat", "Adobe.Acrobat.Reader.64-bit", "Adobe Acrobat Reader", DO, "Adobe's PDF reader."),
    ("sumatrapdf", "SumatraPDF.SumatraPDF", "Sumatra PDF", DO, "Tiny, fast PDF and e-book reader."),
    ("pdf24", "geeksoftwareGmbH.PDF24Creator", "PDF24 Creator", DO, "Free PDF toolbox: merge, compress, convert."),
    ("pdfsam", "PDFsam.PDFsam", "PDFsam Basic", DO, "Split, merge and rotate PDFs."),
    ("obsidian", "Obsidian.Obsidian", "Obsidian", DO, "Markdown notes and knowledge base."),
    ("joplin", "Joplin.Joplin", "Joplin", DO, "Open-source notes with sync."),
    ("zotero", "DigitalScholar.Zotero", "Zotero", DO, "Research and citation manager."),
    ("naps2", "Cyanfish.NAPS2", "NAPS2", DO, "Scan documents to PDF."),
    // Development
    ("vscode", "Microsoft.VisualStudioCode", "Visual Studio Code", DE, "Microsoft's code editor."),
    ("vscodium", "VSCodium.VSCodium", "VSCodium", DE, "VS Code built without Microsoft telemetry."),
    ("vs2026community", "Microsoft.VisualStudio.Community", "Visual Studio 2026 Community", DE, "Microsoft's full IDE (shows its own installer)."),
    ("vs2022community", "Microsoft.VisualStudio.2022.Community", "Visual Studio 2022 Community", DE, "Microsoft's full IDE (shows its own installer)."),
    ("vs2022pro", "Microsoft.VisualStudio.2022.Professional", "Visual Studio 2022 Professional", DE, "Paid edition — needs a licence."),
    ("vs2022ent", "Microsoft.VisualStudio.2022.Enterprise", "Visual Studio 2022 Enterprise", DE, "Paid edition — needs a licence."),
    ("vs2019community", "Microsoft.VisualStudio.2019.Community", "Visual Studio 2019 Community", DE, "Previous IDE version for older projects."),
    ("git", "Git.Git", "Git", DE, "Version control."),
    ("githubdesktop", "GitHub.GitHubDesktop", "GitHub Desktop", DE, "Graphical Git client."),
    ("githubcli", "GitHub.cli", "GitHub CLI", DE, "GitHub from the terminal."),
    ("nodelts", "OpenJS.NodeJS.LTS", "Node.js LTS", DE, "JavaScript runtime, long-term-support release."),
    ("pnpm", "pnpm.pnpm", "pnpm", DE, "Fast, disk-efficient JavaScript package manager."),
    ("python", "Python.Python.3.14", "Python 3.14", DE, "Python language runtime."),
    ("uv", "astral-sh.uv", "uv", DE, "Fast Python package and project manager."),
    ("rust", "Rustlang.Rust.MSVC", "Rust (MSVC)", DE, "Rust toolchain."),
    ("go", "GoLang.Go", "Go", DE, "Go language toolchain."),
    ("docker", "Docker.DockerDesktop", "Docker Desktop", DE, "Containers on Windows (turns on WSL 2 / the hypervisor)."),
    ("postman", "Postman.Postman", "Postman", DE, "API client and testing."),
    ("bruno", "Bruno.Bruno", "Bruno", DE, "Offline-first API client."),
    ("neovim", "Neovim.Neovim", "Neovim", DE, "Extensible Vim-based editor."),
    ("zed", "ZedIndustries.Zed", "Zed", DE, "Fast, modern code editor."),
    ("sublime", "SublimeHQ.SublimeText.4", "Sublime Text", DE, "Fast text and code editor."),
    ("jetbrains", "JetBrains.Toolbox", "JetBrains Toolbox", DE, "Installs and updates JetBrains IDEs."),
    ("cmake", "Kitware.CMake", "CMake", DE, "Cross-platform build system."),
    ("unityhub", "Unity.UnityHub", "Unity Hub", DE, "Installs the Unity game engine."),
    // Microsoft & Runtimes
    ("vcredist64", "Microsoft.VCRedist.2015+.x64", "VC++ Redistributable 2015–2022 (x64)", MS, "Runtime most modern games and apps need."),
    ("vcredist86", "Microsoft.VCRedist.2015+.x86", "VC++ Redistributable 2015–2022 (x86)", MS, "32-bit runtime for older games and apps."),
    ("vcredist2013", "Microsoft.VCRedist.2013.x64", "VC++ Redistributable 2013 (x64)", MS, "Older runtime some games still need."),
    ("vcredist2012", "Microsoft.VCRedist.2012.x64", "VC++ Redistributable 2012 (x64)", MS, "Older runtime some games still need."),
    ("vcredist2010", "Microsoft.VCRedist.2010.x64", "VC++ Redistributable 2010 (x64)", MS, "Older runtime some games still need."),
    ("vcredist2008", "Microsoft.VCRedist.2008.x64", "VC++ Redistributable 2008 (x64)", MS, "Older runtime some games still need."),
    ("dotnet10", "Microsoft.DotNet.DesktopRuntime.10", ".NET Desktop Runtime 10", MS, "Runtime for apps built on .NET 10."),
    ("dotnet9", "Microsoft.DotNet.DesktopRuntime.9", ".NET Desktop Runtime 9", MS, "Runtime for apps built on .NET 9."),
    ("dotnet8", "Microsoft.DotNet.DesktopRuntime.8", ".NET Desktop Runtime 8", MS, "Runtime for apps built on .NET 8."),
    ("dotnet6", "Microsoft.DotNet.DesktopRuntime.6", ".NET Desktop Runtime 6", MS, "Runtime for apps built on .NET 6."),
    ("powershell", "Microsoft.PowerShell", "PowerShell 7", MS, "Current cross-platform PowerShell."),
    ("terminal", "Microsoft.WindowsTerminal", "Windows Terminal", MS, "Tabbed terminal for PowerShell, cmd and WSL."),
    ("powertoys", "Microsoft.PowerToys", "PowerToys", MS, "Microsoft's power-user utilities (FancyZones, PowerRename…)."),
    ("autoruns", "Microsoft.Sysinternals.Autoruns", "Autoruns", MS, "Everything that starts with Windows, in one list."),
    ("procexp", "Microsoft.Sysinternals.ProcessExplorer", "Process Explorer", MS, "Detailed task manager."),
    ("procmon", "Microsoft.Sysinternals.ProcessMonitor", "Process Monitor", MS, "Live file, registry and process activity."),
    ("tcpview", "Microsoft.Sysinternals.TCPView", "TCPView", MS, "Every open network connection."),
    // Customization
    ("rainmeter", "Rainmeter.Rainmeter", "Rainmeter", CU, "Desktop widgets and skins."),
    ("windhawk", "RamenSoftware.Windhawk", "Windhawk", CU, "Small, reviewable mods for Windows' shell."),
    ("translucenttb", "CharlesMilette.TranslucentTB", "TranslucentTB", CU, "Transparent or blurred taskbar."),
    ("nilesoft", "Nilesoft.Shell", "Nilesoft Shell", CU, "Customisable right-click menu."),
    // ── Added from the user's own setup (ids verified against winget-pkgs) ──
    // AI
    ("claude", "Anthropic.Claude", "Claude", AI, "Anthropic's Claude desktop app."),
    ("claudecode", "Anthropic.ClaudeCode", "Claude Code", AI, "Anthropic's agentic coding tool for the terminal."),
    ("chatgpt", "msstore:9NT1R1C2HH7J", "ChatGPT", AI, "OpenAI's official ChatGPT desktop app (Microsoft Store)."),
    ("codexcli", "OpenAI.Codex", "Codex CLI", AI, "OpenAI's coding agent for the terminal."),
    ("codexapp", "msstore:9PLM9XGG6VKS", "Codex", AI, "OpenAI's Codex desktop app (Microsoft Store)."),
    ("opencode", "SST.opencode", "OpenCode", AI, "Open-source AI coding agent for the terminal."),
    ("opencodedesktop", "SST.OpenCodeDesktop", "OpenCode Desktop", AI, "Desktop app for the OpenCode coding agent."),
    ("t3code", "T3Tools.T3Code", "T3 Code", AI, "Desktop GUI for running coding agents."),
    ("gemini", "Google.GeminiDesktop", "Gemini", AI, "Google's official Gemini desktop app."),
    ("lmstudio", "ElementLabs.LMStudio", "LM Studio", AI, "Download and run local AI models with a chat UI."),
    ("llamacpp", "ggml.llamacpp", "llama.cpp", AI, "Run local AI models from the command line."),
    ("wisprflow", "WisprFlow.WisprFlow", "Wispr Flow", AI, "Voice dictation into any app."),
    ("herdr", "Herdr.Herdr.Preview", "Herdr (preview)", AI, "Keeps coding agents' terminals alive and organised."),
    ("munderdifflin", "ChaitanyaGiri.MunderDifflin", "Munder Difflin", AI, "Runs a team of AI coding agents side by side."),
    // Coding
    ("vsbuildtools", "Microsoft.VisualStudio.2022.BuildTools", "VS 2022 Build Tools", DE, "MSVC compiler and Windows build tools without the full IDE (needed by Rust, Node native modules)."),
    ("deno", "DenoLand.Deno", "Deno", DE, "Secure JavaScript/TypeScript runtime."),
    ("python312", "Python.Python.3.12", "Python 3.12", DE, "Python 3.12 runtime, for tools that don't support 3.14 yet."),
    ("pymanager", "Python.PythonInstallManager", "Python Install Manager", DE, "python.org's `py` manager for installing and switching Python versions."),
    ("rustup", "Rustlang.Rustup", "Rustup", DE, "Rust toolchain installer and version manager."),
    ("wsl", "Microsoft.WSL", "WSL", DE, "Windows Subsystem for Linux. Turns on the hypervisor; a few anti-cheats dislike that."),
    ("innosetup", "JRSoftware.InnoSetup", "Inno Setup", DE, "Builds Windows installers."),
    ("jq", "jqlang.jq", "jq", DE, "Command-line JSON processor."),
    ("ripgrep", "BurntSushi.ripgrep.MSVC", "ripgrep", DE, "Very fast recursive code search (rg)."),
    ("ffmpeg", "Gyan.FFmpeg", "FFmpeg", MM, "Command-line video and audio converter."),
    ("winsdk", "Microsoft.WindowsSDK.10.0.26100", "Windows SDK", DE, "Windows 11 SDK headers, libraries and tools (includes Application Verifier)."),
    ("superfile", "yorukot.superfile", "superfile", UT, "Modern terminal file manager."),
    // Gaming & controllers
    ("ghub", "Logitech.GHUB", "Logitech G HUB", HW, "Settings for Logitech gaming mice, keyboards and headsets."),
    ("psaccessories", "PlayStation.PlayStationAccessories", "PlayStation Accessories", HW, "Sony's app for DualSense controller firmware updates."),
    ("hidhide", "Nefarius.HidHide", "HidHide", HW, "Hides the real controller from games when using a virtual one (DSX, DS4Windows)."),
    ("vigembus", "ViGEm.ViGEmBus", "ViGEmBus", HW, "Virtual Xbox/DS4 controller driver used by DSX and DS4Windows (project retired, still widely used)."),
    ("wand", "WeMod.WeMod", "Wand (WeMod)", GA, "Mods and trainers for single-player games. Never use it in online or anti-cheat games — that can get you banned."),
    // Customization
    ("flowlauncher", "Flow-Launcher.Flow-Launcher", "Flow Launcher", CU, "Keyboard launcher for apps, files and web searches."),
    ("dwmblurglass", "Maplespe.DWMBlurGlass", "DWMBlurGlass", CU, "Adds blur/acrylic to window title bars."),
    ("voicemeeter", "VB-Audio.Voicemeeter", "Voicemeeter", MM, "Virtual audio mixer."),
    ("voicemeeterbanana", "VB-Audio.Voicemeeter.Banana", "Voicemeeter Banana", MM, "Virtual audio mixer with more inputs and outputs."),
    ("voicemeeterpotato", "VB-Audio.Voicemeeter.Potato", "Voicemeeter Potato", MM, "The largest Voicemeeter mixer, for streaming setups."),
    // Communication
    ("whatsapp", "msstore:9NKSQGP7F2NH", "WhatsApp", CO, "WhatsApp desktop app (Microsoft Store)."),
    ("outlook", "Microsoft.Outlook", "Outlook (new)", CO, "Microsoft's new Outlook for Windows, also works with iCloud mail."),
    ("icloud", "msstore:9PKTQ5699M62", "iCloud", CO, "Apple's iCloud for Windows: photos, drive, passwords (Microsoft Store)."),
    ("teamviewer", "TeamViewer.TeamViewer", "TeamViewer", CO, "Remote desktop. Never let a stranger who contacts you connect — scammers use it."),
    // Other
    ("malwarebytes", "Malwarebytes.Malwarebytes", "Malwarebytes", SE, "Second-opinion malware scanner; GridLock reads its detections."),
    ("edge", "Microsoft.Edge", "Microsoft Edge", BR, "Microsoft's browser (reinstall or repair)."),
    ("fdm", "SoftDeluxe.FreeDownloadManager", "Free Download Manager", UT, "Download accelerator and manager."),
    ("filelight", "KDE.Filelight", "Filelight", UT, "Shows what's using your disk space as a ring chart."),
    // Steam games — opens Steam's own install dialog
    ("wallpaperengine", "steam:431960", "Wallpaper Engine", SG, "Animated wallpapers (paid)."),
    ("mydockfinder", "steam:1787090", "MyDockFinder", SG, "macOS-style dock and taskbar (paid)."),
    ("dsx", "steam:1812620", "DSX", SG, "Use a PlayStation DualSense controller in PC games (paid)."),
    ("palworld", "steam:1623730", "Palworld", SG, "Monster-catching survival crafting."),
    ("enshrouded", "steam:1203620", "Enshrouded", SG, "Co-op survival action RPG."),
    ("fallout76", "steam:1151340", "Fallout 76", SG, "Online post-apocalyptic RPG."),
    ("zomboid", "steam:108600", "Project Zomboid", SG, "Zombie survival sandbox."),
    ("deadisland2", "steam:934700", "Dead Island 2", SG, "Zombie action game set in Los Angeles."),
    ("conanexiles", "steam:440900", "Conan Exiles", SG, "Open-world survival (Enhanced is the same game)."),
    ("lordsofthefallen", "steam:1501750", "Lords of the Fallen", SG, "Dark-fantasy action RPG (2023)."),
    ("chernobylite", "steam:1016800", "Chernobylite", SG, "Sci-fi survival horror in the Chernobyl zone (Complete Edition)."),
    ("sonsoftheforest", "steam:1326470", "Sons Of The Forest", SG, "Survival horror on a cannibal island."),
    ("thelongdark", "steam:305620", "The Long Dark", SG, "Wilderness survival."),
    ("schedule1", "steam:3164500", "Schedule I", SG, "Co-op business simulation."),
    ("shiftatmidnight", "steam:3722330", "Shift At Midnight", SG, "Horror game."),
    // Direct downloads (not in winget or the Store)
    ("explorerblurmica", "github:Maplespe/ExplorerBlurMica", "ExplorerBlurMica", CU, "Mica/blur for File Explorer. Downloads the official GitHub release (scanned first); run its register.cmd as administrator to turn it on."),
    ("uxthemepatcher", "page:https://mhoefs.eu/software_uxtheme.php?lang=en", "UltraUXThemePatcher", CU, "Lets Windows load third-party themes. It patches system files: make a restore point first, and expect Windows updates to undo it."),
    ("letsview", "page:https://letsview.com/", "LetsView", MM, "Mirror your phone's screen to the PC."),
    ("aniimo", "steam:4126040", "Aniimo", SG, "Creature-collecting open-world adventure (free to play)."),
];

/// winget package-id shape: `Publisher.Name[.More]` — dot-separated segments of
/// letters, digits and `+ - _`. Doubles as proof that no id can carry spaces,
/// quotes or shell syntax into the install command line.
pub(crate) fn is_winget_id(s: &str) -> bool {
    let segs: Vec<&str> = s.split('.').collect();
    segs.len() >= 2
        && segs.iter().all(|seg| {
            !seg.is_empty()
                && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
        })
}

#[tauri::command]
pub fn debloat_catalog() -> serde_json::Value {
    let apps: Vec<serde_json::Value> = CATALOG
        .iter()
        .map(|(id, pkg, name, cat, desc)| {
            let source = match parse_source(pkg) {
                Some(Source::Store(_)) => "store",
                Some(Source::Steam(_)) => "steam",
                Some(Source::GitHub(..)) => "github",
                Some(Source::Page(_)) => "web",
                _ => "winget",
            };
            serde_json::json!({ "id": id, "name": name, "category": cat, "desc": desc, "source": source })
        })
        .collect();
    serde_json::json!({ "ok": true, "apps": apps, "categories": CATEGORIES })
}

/// Where a catalog entry installs from. Catalog strings:
///   `Publisher.Name`      → winget community source
///   `msstore:9NKSQGP7F2NH` → Microsoft Store through winget (`--source msstore`)
///   `steam:1623730`       → Steam's own install dialog (`steam://install/<appid>`)
///   `github:Owner/Repo`   → latest official GitHub release, scanned before opening (direct.rs)
///   `page:https://…`      → opens the official download page (the interceptor scans the file)
#[derive(Debug, PartialEq)]
pub(crate) enum Source<'a> {
    Winget(&'a str),
    Store(&'a str),
    Steam(u32),
    GitHub(&'a str, &'a str),
    Page(&'a str),
}

pub(crate) fn parse_source(pkg: &str) -> Option<Source<'_>> {
    if let Some(id) = pkg.strip_prefix("msstore:") {
        let ok = id.len() == 12 && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        return ok.then_some(Source::Store(id));
    }
    if let Some(app) = pkg.strip_prefix("steam:") {
        if app.is_empty() || app.len() > 9 || !app.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        return app.parse().ok().filter(|&n: &u32| n > 0).map(Source::Steam);
    }
    if let Some(r) = pkg.strip_prefix("github:") {
        let (owner, repo) = r.split_once('/')?;
        return crate::direct::valid_repo(owner, repo).then_some(Source::GitHub(owner, repo));
    }
    if let Some(url) = pkg.strip_prefix("page:") {
        let ok = url.starts_with("https://") && url.len() < 300
            && !url.chars().any(|c| c.is_whitespace() || c == '"' || c.is_control());
        return ok.then_some(Source::Page(url));
    }
    is_winget_id(pkg).then_some(Source::Winget(pkg))
}

#[tauri::command]
pub async fn debloat_install(id: String, confirm: Option<String>) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, pkg, label, _, _) = match CATALOG.iter().find(|(k, _, _, _, _)| *k == id) {
            Some(a) => *a,
            None => return serde_json::json!({ "ok": false, "error": "App not in the curated catalog" }),
        };
        // Defence in depth: the id is a literal, but it is spliced into a command
        // line, so refuse anything that isn't a validated source (unit-tested too).
        let cmd = match parse_source(pkg) {
            Some(Source::Winget(w)) => format!(
                "winget install --id {w} -e --silent --source winget \
                 --accept-source-agreements --accept-package-agreements"
            ),
            Some(Source::Store(s)) => format!(
                "winget install --id {s} -e --source msstore \
                 --accept-source-agreements --accept-package-agreements"
            ),
            Some(Source::Steam(app)) => {
                // Steam shows its own install dialog (library folder, size); the
                // game downloads inside Steam. Requires Steam to be installed.
                use std::os::windows::process::CommandExt;
                let ok = std::process::Command::new("explorer.exe")
                    .arg(format!("steam://install/{app}"))
                    .creation_flags(crate::util::NO_WINDOW)
                    .spawn()
                    .is_ok();
                return serde_json::json!({
                    "ok": ok,
                    "msg": if ok { format!("Opened Steam to install {label} — confirm in Steam") } else { String::new() },
                    "error": if ok { String::new() } else { "Couldn't open Steam. Install Steam first.".to_string() },
                });
            }
            Some(Source::GitHub(owner, repo)) => return crate::direct::install_github(&id, owner, repo, label, confirm),
            Some(Source::Page(url)) => return crate::direct::open_page(url, label),
            None => return serde_json::json!({ "ok": false, "error": "Invalid package id in catalog" }),
        };
        let (stdout, stderr, ok) = ps(&cmd);
        let already = stdout.contains("already installed") || stderr.contains("already installed")
            || stdout.contains("No available upgrade found");
        serde_json::json!({
            "ok": ok || already,
            "msg": if already { format!("{label} is already installed") }
                   else if ok { format!("{label} installed successfully") }
                   else { format!("{label} install failed") },
            "error": if ok || already { String::new() } else if stderr.trim().is_empty() { stdout } else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn winget_id_shape() {
        for ok in ["Brave.Brave", "Notepad++.Notepad++", "Microsoft.VCRedist.2015+.x64",
                   "eloston.ungoogled-chromium", "7zip.7zip", "Adobe.Acrobat.Reader.64-bit"] {
            assert!(is_winget_id(ok), "{ok}");
        }
        for bad in ["Brave", "Brave.", ".Brave", "a..b", "Foo.Bar; calc", "Foo.Bar baz",
                    "msstore:9NKSQGP7F2NH", "Foo.'Bar'", "Foo.$x"] {
            assert!(!is_winget_id(bad), "{bad}");
        }
    }

    #[test]
    fn sources_parse_strictly() {
        assert_eq!(parse_source("Brave.Brave"), Some(Source::Winget("Brave.Brave")));
        assert_eq!(parse_source("msstore:9NKSQGP7F2NH"), Some(Source::Store("9NKSQGP7F2NH")));
        assert_eq!(parse_source("steam:1623730"), Some(Source::Steam(1623730)));
        assert_eq!(parse_source("github:Maplespe/ExplorerBlurMica"), Some(Source::GitHub("Maplespe", "ExplorerBlurMica")));
        assert_eq!(parse_source("page:https://letsview.com/"), Some(Source::Page("https://letsview.com/")));
        for bad in ["github:a/b/c", "github:a", "github:../x", "page:http://x", "page:https://x y", "page:https://\"\""] {
            assert_eq!(parse_source(bad), None, "{bad}");
        }
        for bad in ["msstore:9nksqgp7f2nh", "msstore:9NKSQ", "msstore:9NKSQGP7F2NH;x", "steam:", "steam:0",
                    "steam:12a", "steam:1234567890", "steam:-1", "Foo.Bar baz"] {
            assert_eq!(parse_source(bad), None, "{bad}");
        }
    }

    #[test]
    fn catalog_is_well_formed() {
        let mut ids = HashSet::new();
        let mut pkgs = HashSet::new();
        for (id, pkg, name, cat, desc) in CATALOG {
            assert!(ids.insert(*id), "duplicate id {id}");
            assert!(pkgs.insert(pkg.to_ascii_lowercase()), "duplicate winget id {pkg}");
            assert!(parse_source(pkg).is_some(), "bad package source {pkg}");
            assert!(id.chars().all(|c| c.is_ascii_alphanumeric()), "id {id} must be plain alphanumeric");
            assert!(!name.trim().is_empty() && !desc.trim().is_empty(), "{id} needs a name and description");
            assert!(CATEGORIES.contains(cat), "{id} has unknown category {cat}");
        }
        // Every category is used, and the catalog is the size the UI expects.
        for c in CATEGORIES {
            assert!(CATALOG.iter().any(|a| a.3 == *c), "empty category {c}");
        }
        assert!(CATALOG.len() >= 100, "catalog shrank to {}", CATALOG.len());
    }

    #[test]
    fn catalog_fixes_and_exclusions() {
        let pkg = |id: &str| CATALOG.iter().find(|a| a.0 == id).map(|a| a.1);
        assert_eq!(pkg("ddu"), Some("Wagnardsoft.DisplayDriverUninstaller"));
        assert_eq!(pkg("vesktop"), Some("Vencord.Vesktop"));
        assert_eq!(pkg("vencord"), None);
        let lower: Vec<String> = CATALOG.iter().map(|a| a.1.to_ascii_lowercase()).collect();
        for banned in ["guru3d.displaydriveruninstaller", "vencord.vencord",
                       "microsoft.onedrive", "anydesk.anydesk",
                       "openrgb.openrgb", "whirlwindfx.signalrgb", "oracle.virtualbox",
                       "blur009.blurautoclicker", "opautoclicker.opautoclicker"] {
            assert!(!lower.iter().any(|p| p == banned), "{banned} must not be in the catalog");
        }
    }

    #[test]
    fn removable_names_are_plausible_appx_families() {
        let mut seen = HashSet::new();
        for (appx, name, desc, _) in REMOVABLE {
            assert!(seen.insert(appx.to_ascii_lowercase()), "duplicate {appx}");
            assert!((3..=64).contains(&appx.len()), "{appx} length");
            assert!(appx.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'), "{appx} has odd characters");
            assert!(!appx.starts_with('.') && !appx.ends_with('.') && !appx.contains(".."), "{appx}");
            assert!(!name.is_empty() && !desc.is_empty());
        }
        // Things that must never be removable: GridLock runs on WebView2/Edge,
        // games sign in through the Xbox identity pieces, and the Store/App
        // Installer are how everything here comes back.
        for keep in ["microsoft.microsoftedge", "microsoft.microsoftedge.stable", "microsoft.webview2",
                     "microsoft.windowsstore", "microsoft.desktopappinstaller", "microsoft.xboxidentityprovider",
                     "microsoft.xbox.tcui", "microsoft.xboxgamingoverlay", "microsoft.onedrive",
                     "microsoftwindows.client.coreai", "microsoft.windows.photos", "microsoft.screensketch",
                     "microsoft.windowsnotepad", "microsoft.windowsterminal"] {
            assert!(!seen.contains(keep), "{keep} must not be removable");
        }
    }

    // Every installer id and removable appx name has its own AppIcon glyph
    // (brand logo or line icon) rather than the generic fallback tile.
    #[test]
    fn every_catalog_entry_has_an_app_icon() {
        const ICONS: &str = include_str!("../../src/components/AppIcon.tsx");
        let has = |k: &str| ICONS.contains(&format!(" {k}: ")) || ICONS.contains(&format!("'{k}': "));
        for (id, ..) in CATALOG {
            assert!(has(id), "AppIcon GLYPHS is missing installer id {id}");
        }
        for (appx, ..) in REMOVABLE {
            assert!(has(appx), "AppIcon GLYPHS is missing removable app {appx}");
        }
    }

    #[test]
    fn auto_delete_leaves_commonly_used_apps_alone() {
        let auto = |n: &str| REMOVABLE.iter().find(|a| a.0 == n).map(|a| a.3);
        for manual in ["Microsoft.Paint", "Microsoft.WindowsCamera", "Microsoft.WindowsCalculator",
                       "Microsoft.WindowsAlarms", "Microsoft.GamingApp", "Microsoft.OutlookForWindows",
                       "Microsoft.YourPhone", "MicrosoftWindows.CrossDevice", "Microsoft.StartExperiencesApp"] {
            assert_eq!(auto(manual), Some(false), "{manual} must be manual-only");
        }
    }
}
