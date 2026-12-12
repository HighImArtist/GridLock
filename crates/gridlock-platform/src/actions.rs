//! The fixed action catalog: repairs, service switches, curated installs and
//! removals — everything that is a command rather than a value to snapshot.
//! Ported from the legacy `tweaks.rs` (tweak_action, winget_install),
//! `troubleshoot.rs` (ts_repair, packs), `debloat.rs`, `precision.rs`
//! (restore point) and `diagnose.rs` (memory test), plus the Linux
//! equivalents.
//!
//! The rules are the legacy ones: the UI (and the helper protocol) only ever
//! names an action id; the command line is a literal in this file. An action
//! that takes an argument (a package to remove, a firmware device to update)
//! only accepts a value from that action's own curated list or from a list
//! GridLock just read from the system — never free text — and the argument is
//! passed as a separate argv entry (Linux) or an environment variable the
//! script reads as `$env:GL_ARG` (Windows), never spliced into script text.

use crate::Platform;
use gridlock_core::protocol::{Request, Response};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Os {
    Windows,
    Linux,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ActionSpec {
    pub id: &'static str,
    pub os: Os,
    /// UI panel and section (`("troubleshoot", "repair")`).
    pub panel: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub admin: bool,
    /// The action takes one argument from `args` (or a live list).
    pub takes_arg: bool,
}

const fn a(
    id: &'static str,
    os: Os,
    panel: &'static str,
    group: &'static str,
    label: &'static str,
    desc: &'static str,
    admin: bool,
) -> ActionSpec {
    ActionSpec { id, os, panel, group, label, desc, admin, takes_arg: false }
}

const fn arg(mut s: ActionSpec) -> ActionSpec {
    s.takes_arg = true;
    s
}

use Os::{Linux as L, Windows as W};

pub const ACTIONS: &[ActionSpec] = &[
    // ── Windows: System Tweaks service / task switches (legacy tweak_action) ──
    a(
        "win.act.temp-clean",
        W,
        "tweaks",
        "safe",
        "Clean temp files now",
        "Deletes the leftover junk that Windows and your programs pile up in the temp folders. Anything still in use is skipped. Safe to run whenever you like.",
        false,
    ),
    a(
        "win.act.diagtrack-off",
        W,
        "tweaks",
        "advanced",
        "Telemetry service (DiagTrack): disable",
        "Switches off the background service that uploads usage data to Microsoft — the main one, officially called \"Connected User Experiences and Telemetry\".",
        true,
    ),
    a(
        "win.act.diagtrack-on",
        W,
        "tweaks",
        "advanced",
        "Telemetry service (DiagTrack): restore",
        "Puts the DiagTrack service back to automatic and starts it.",
        true,
    ),
    a(
        "win.act.telemetry-tasks-off",
        W,
        "tweaks",
        "advanced",
        "Telemetry scheduled tasks: disable",
        "Switches off two jobs Windows runs on a timer to collect compatibility and usage data. They are a well-known cause of random CPU spikes while the PC is sitting idle.",
        true,
    ),
    a(
        "win.act.telemetry-tasks-on",
        W,
        "tweaks",
        "advanced",
        "Telemetry scheduled tasks: restore",
        "Re-enables the compatibility-appraiser and CEIP scheduled tasks.",
        true,
    ),
    a(
        "win.act.sysmain-off",
        W,
        "tweaks",
        "caution",
        "SysMain (Superfetch): disable",
        "SysMain preloads the apps you use most into memory. Turning it off can quieten constant disk activity on older mechanical hard drives, but on an SSD — or a PC short on RAM — it usually makes apps open SLOWER.",
        true,
    ),
    a("win.act.sysmain-on", W, "tweaks", "caution", "SysMain (Superfetch): restore", "Puts SysMain back to automatic and starts it.", true),
    a(
        "win.act.hibernate-off",
        W,
        "tweaks",
        "caution",
        "Hibernation & Fast Startup: disable",
        "Hibernation reserves a hidden file as big as your RAM on your drive. Turning it off gets that space back, but also removes Hibernate and Fast Startup.",
        true,
    ),
    a(
        "win.act.hibernate-on",
        W,
        "tweaks",
        "caution",
        "Hibernation & Fast Startup: restore",
        "Re-enables hibernation (Fast Startup available again).",
        true,
    ),
    a(
        "win.act.restore-point",
        W,
        "restore",
        "system",
        "Create a System Restore point",
        "Safety net before applying tweaks. Windows allows one per 24 hours; GridLock says honestly when it skipped one.",
        true,
    ),
    a(
        "win.act.open-system-restore",
        W,
        "restore",
        "system",
        "Open System Restore",
        "Opens Windows' own System Restore wizard to roll the whole PC back to a restore point.",
        false,
    ),
    arg(a(
        "win.act.winget-install",
        W,
        "tweaks",
        "apps",
        "Install app (winget)",
        "Installs one app from the curated list through winget by its exact package id.",
        false,
    )),
    // ── Windows: Troubleshooter repairs (legacy ts_repair) ──
    a(
        "win.repair.sfc",
        W,
        "troubleshoot",
        "repair",
        "System File Checker",
        "sfc /scannow — finds and repairs damaged Windows system files.",
        true,
    ),
    a(
        "win.repair.dism-check",
        W,
        "troubleshoot",
        "repair",
        "DISM CheckHealth",
        "Quick check whether the Windows component store is flagged as damaged.",
        true,
    ),
    a(
        "win.repair.dism-scan",
        W,
        "troubleshoot",
        "repair",
        "DISM ScanHealth",
        "Full scan of the component store for damage (several minutes).",
        true,
    ),
    a(
        "win.repair.dism-restore",
        W,
        "troubleshoot",
        "repair",
        "DISM RestoreHealth",
        "Repairs the component store from Windows Update — run before sfc when sfc can't fix something.",
        true,
    ),
    a(
        "win.repair.dism-cleanup",
        W,
        "troubleshoot",
        "repair",
        "DISM component cleanup",
        "Removes superseded component versions to free disk space.",
        true,
    ),
    a(
        "win.repair.chkdsk",
        W,
        "troubleshoot",
        "repair",
        "CHKDSK online scan",
        "Scans the system drive for file-system errors without taking it offline.",
        true,
    ),
    a(
        "win.repair.net-reset",
        W,
        "troubleshoot",
        "network",
        "Network stack reset",
        "Flushes DNS and resets Winsock and TCP/IP. Restart afterwards.",
        true,
    ),
    a(
        "win.repair.dns-renew",
        W,
        "troubleshoot",
        "network",
        "Flush DNS and renew DHCP",
        "Clears the DNS cache and asks for a fresh address, without dropping the connection first.",
        true,
    ),
    a(
        "win.repair.wu-reset",
        W,
        "troubleshoot",
        "repair",
        "Windows Update reset",
        "Stops the update services, renames the download cache and starts them again.",
        true,
    ),
    a(
        "win.repair.store-reset",
        W,
        "troubleshoot",
        "apps",
        "Microsoft Store cache reset",
        "Clears the Store cache (wsreset), then opens the Store.",
        false,
    ),
    a(
        "win.repair.temp-clean",
        W,
        "troubleshoot",
        "apps",
        "Clear temp files",
        "Deletes temp files older than a day; never follows links; files in use are skipped.",
        false,
    ),
    a(
        "win.repair.audio-restart",
        W,
        "troubleshoot",
        "apps",
        "Restart audio services",
        "Restarts the Windows audio services — fixes sound that stopped.",
        true,
    ),
    a(
        "win.repair.spooler-reset",
        W,
        "troubleshoot",
        "apps",
        "Reset print spooler",
        "Clears stuck print jobs and restarts the spooler.",
        true,
    ),
    a(
        "win.repair.shell-reregister",
        W,
        "troubleshoot",
        "apps",
        "Re-register Start menu",
        "Re-registers only the Start menu and shell packages for your account.",
        false,
    ),
    a(
        "win.repair.icon-cache",
        W,
        "troubleshoot",
        "apps",
        "Rebuild icon and thumbnail cache",
        "Restarts Explorer and deletes your icon and thumbnail cache databases.",
        false,
    ),
    a(
        "win.repair.driver-scan",
        W,
        "troubleshoot",
        "drivers",
        "Rescan devices",
        "Re-enumerates the device tree and lists devices Windows flags as broken.",
        true,
    ),
    a(
        "win.repair.memory-test",
        W,
        "troubleshoot",
        "diagnose",
        "Windows Memory Diagnostic",
        "Opens Windows' memory test scheduler; the test runs at the next restart.",
        false,
    ),
    arg(a(
        "win.pack",
        W,
        "troubleshoot",
        "packs",
        "Windows troubleshooter",
        "Launches one of Windows' built-in troubleshooters (or its Settings page on builds that retired msdt).",
        false,
    )),
    arg(a(
        "win.debloat.install",
        W,
        "debloat",
        "install",
        "Install app",
        "Installs one app from the DeBloater catalog: winget or Microsoft Store by exact id, Steam's own install dialog, or the developer's download page.",
        false,
    )),
    a(
        "win.debloat.auto",
        W,
        "debloat",
        "remove",
        "Auto-delete bloatware",
        "Removes every installed app marked auto on the list (games, trials, promos) for your account. Each removal is checked against the list again.",
        false,
    ),
    a(
        "win.nvidia.driver-install",
        W,
        "troubleshoot",
        "nvidia",
        "Download and install the NVIDIA driver",
        "Asks NVIDIA for the newest driver for your card, downloads it from NVIDIA (about 1 GB), checks that NVIDIA signed it and opens NVIDIA's installer. Close your game first: the screen can go black for a few seconds.",
        false,
    ),
    arg(a(
        "win.drivers.install",
        W,
        "troubleshoot",
        "drivers",
        "Install driver update",
        "Downloads and installs one driver update Windows Update offers for this PC.",
        true,
    )),
    arg(a(
        "win.debloat.remove",
        W,
        "debloat",
        "remove",
        "Remove app",
        "Removes one curated Microsoft Store app for your account (Remove-AppxPackage).",
        false,
    )),
    arg(a(
        "win.debloat.uninstall",
        W,
        "debloat",
        "remove",
        "Remove program",
        "Starts the uninstaller of one program from Settings > Apps, the way Settings does, and waits until it has finished. Runtimes that games need, Edge, WSL, WireGuard, the graphics driver and GridLock itself can't be named.",
        false,
    )),
    arg(a(
        "win.update.install",
        W,
        "update",
        "update",
        "Install GridLock update",
        "Downloads the new GridLock Setup over HTTPS from GitHub, checks its signature and checksum, and starts it. Windows asks for admin rights; GridLock closes and starts again when the update is in.",
        false,
    )),
    arg(a(
        "linux.update.install",
        L,
        "update",
        "update",
        "Install GridLock update",
        "The helper downloads the new GridLock over HTTPS from GitHub, checks its signature and checksum, and puts the files where the installer puts them. Restart GridLock afterwards.",
        true,
    )),
    a("win.defender.quick-scan", W, "security", "defender", "Defender quick scan", "Runs a Microsoft Defender quick scan.", true),
    a(
        "win.defender.full-scan",
        W,
        "security",
        "defender",
        "Defender full scan",
        "Runs a full Microsoft Defender scan (can take an hour).",
        true,
    ),
    // Protection boosters (legacy defense.rs): the argument is a booster id
    // from windows::defense::BOOSTERS; Defender's state is read back after.
    arg(a(
        "win.defender.booster-on",
        W,
        "security",
        "boosters",
        "Turn on a Defender protection",
        "Switches on one of Microsoft Defender's built-in protections, then reads back what Defender actually keeps.",
        true,
    )),
    arg(a(
        "win.defender.booster-off",
        W,
        "security",
        "boosters",
        "Turn off a Defender protection",
        "Returns one Defender protection to the Windows default.",
        true,
    )),
    a(
        "win.defender.boosters-recommended",
        W,
        "security",
        "boosters",
        "Turn on recommended Defender protections",
        "Switches on every protection in the recommended set in one pass, then reads back what Defender actually keeps.",
        true,
    ),
    // Windows Security / Settings pages (legacy open_windows_page), by name.
    arg(a("win.open-page", W, "system", "pages", "Open a Windows page", "Opens a Windows Security or Settings page.", false)),
    // ── Windows: EXE Interceptor (legacy policy_guard.rs, malwarebytes.rs) ──
    a(
        "win.policy-guard.audit",
        W,
        "interceptor",
        "policy",
        "Arm Policy Guard in audit mode",
        "Deploys Microsoft's Signed and Reputable App Control (WDAC) policy in audit mode: would-be blocks are only logged to the CodeIntegrity event log. Undo is one click, no reboot.",
        true,
    ),
    a(
        "win.policy-guard.enforce",
        W,
        "interceptor",
        "policy",
        "Enforce Policy Guard",
        "Blocks unsigned, non-reputable programs system-wide. Can break legitimate unsigned apps; start with audit mode. Refused unless GridLock is installed in an admin-only folder. Undo is one click, no reboot.",
        true,
    ),
    a(
        "win.policy-guard.disarm",
        W,
        "interceptor",
        "policy",
        "Disarm Policy Guard",
        "Removes GridLock's App Control policy (CiTool), takes effect at once.",
        true,
    ),
    arg(a(
        "win.latency.qos-on",
        W,
        "latency",
        "apply",
        "Throttle bulk uploaders",
        "Limits the uploads of running bulk uploaders (OBS, OneDrive, Dropbox, Google Drive, torrent clients, Backblaze) to one shared budget of 85% of the measured upload, with Windows QoS policies GridLock owns. They disappear when Windows restarts.",
        true,
    )),
    a("win.latency.qos-off", W, "latency", "apply", "Remove upload throttles", "Removes every GridLock-Throttle QoS policy.", true),
    a(
        "win.mb.open",
        W,
        "interceptor",
        "malwarebytes",
        "Open Malwarebytes",
        "Opens the Malwarebytes window; its consumer engine has no API, so scans start there.",
        false,
    ),
    a(
        "win.amd.vcache-start",
        W,
        "amd",
        "cpu",
        "Start the AMD V-Cache service",
        "Starts AMD's 3D V-Cache Performance Optimizer service (amd3dvcache) and sets it to automatic.",
        true,
    ),
    // ── Linux: System Tweaks / Troubleshooter equivalents ──
    a(
        "linux.repair.temp-clean",
        L,
        "troubleshoot",
        "apps",
        "Clear temp files",
        "Deletes your own files older than a day from /tmp and /var/tmp. Never follows links, never touches other users' files.",
        false,
    ),
    a(
        "linux.repair.thumbnails",
        L,
        "troubleshoot",
        "apps",
        "Rebuild thumbnail cache",
        "Deletes your thumbnail cache (~/.cache/thumbnails); file managers rebuild it as they need it.",
        false,
    ),
    a(
        "linux.repair.audio-restart",
        L,
        "troubleshoot",
        "apps",
        "Restart audio (PipeWire)",
        "Restarts PipeWire, its PulseAudio bridge and WirePlumber for your session — fixes sound that stopped.",
        false,
    ),
    a(
        "linux.repair.plasma-restart",
        L,
        "troubleshoot",
        "apps",
        "Restart the KDE panel and desktop",
        "Restarts plasmashell (the panel and desktop) without logging out — the Start-menu repair of KDE.",
        false,
    ),
    a(
        "linux.repair.failed-reset",
        L,
        "troubleshoot",
        "repair",
        "Clear failed services",
        "systemctl reset-failed: forgets the failed state of services (after you fixed the cause), so the list shows what fails now.",
        true,
    ),
    a(
        "linux.repair.journal-vacuum",
        L,
        "troubleshoot",
        "repair",
        "Shrink the system journal",
        "Keeps the last 14 days of system logs and deletes older ones to free disk space.",
        true,
    ),
    a(
        "linux.repair.dpkg-configure",
        L,
        "troubleshoot",
        "repair",
        "Finish interrupted package installs",
        "dpkg --configure -a: completes package installs or updates that were interrupted (power loss, a closed terminal) — the Linux counterpart of DISM RestoreHealth.",
        true,
    ),
    a("linux.repair.dns-flush", L, "troubleshoot", "network", "Flush DNS cache", "Clears systemd-resolved's DNS cache.", true),
    a(
        "linux.repair.net-restart",
        L,
        "troubleshoot",
        "network",
        "Restart networking",
        "Restarts the network service (NetworkManager, or systemd-networkd where that runs instead): every connection drops and reconnects. The counterpart of Windows' network reset.",
        true,
    ),
    a(
        "linux.repair.cups-restart",
        L,
        "troubleshoot",
        "apps",
        "Restart printing (CUPS)",
        "Restarts the CUPS print service — clears a stuck print queue's state.",
        true,
    ),
    a(
        "linux.nvidia.driver-update",
        L,
        "troubleshoot",
        "nvidia",
        "Update the NVIDIA driver",
        "Refreshes the package lists and updates the installed NVIDIA driver packages to the newest version your distribution offers. Nothing else is updated. Restart the PC straight after.",
        true,
    ),
    arg(a(
        "linux.fw.update",
        L,
        "troubleshoot",
        "drivers",
        "Install firmware update",
        "Installs a firmware update fwupd offers for one device (from the list GridLock just read).",
        true,
    )),
    a(
        "linux.debloat.auto",
        L,
        "debloat",
        "remove",
        "Auto-delete bloatware",
        "Removes every installed package marked auto on the list (reporting daemons, bundled games), one by one, each through the same checks as a single removal.",
        true,
    ),
    arg(a(
        "linux.debloat.flatpak-remove",
        L,
        "debloat",
        "remove",
        "Remove Flatpak app",
        "Uninstalls one curated Flatpak app (yours or system-wide).",
        true,
    )),
    arg(a("linux.debloat.snap-remove", L, "debloat", "remove", "Remove Snap", "Removes one curated snap.", true)),
    arg(a(
        "linux.debloat.apt-remove",
        L,
        "debloat",
        "remove",
        "Remove package",
        "Removes one curated, optional apt package. Essential and required packages are always refused.",
        true,
    )),
    a(
        "linux.clamav.scan-downloads",
        L,
        "interceptor",
        "virus",
        "Scan Downloads with ClamAV",
        "Report-only ClamAV scan of your Downloads folder (uses the clamd daemon when it runs). Nothing is removed; quarantine what it finds from the list.",
        false,
    ),
    arg(a(
        "linux.gaming.install",
        L,
        "games",
        "tools",
        "Install a gaming tool",
        "Installs GameMode or MangoHud from your distribution's own package source (apt).",
        true,
    )),
    a(
        "linux.gaming.gamemode-group",
        L,
        "games",
        "tools",
        "Add your account to GameMode's group",
        "GameMode 1.8 and newer only lets members of its group change the processor's speed setting. This creates the group when it is missing and adds your account to it.",
        true,
    ),
    arg(a(
        "linux.app.flatpak-install",
        L,
        "tweaks",
        "apps",
        "Install app (Flathub)",
        "Installs one app from the curated list from Flathub, for your account only.",
        false,
    )),
];

pub fn spec(id: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.id == id)
}

pub fn for_this_os() -> impl Iterator<Item = &'static ActionSpec> {
    let os = if cfg!(windows) { Os::Windows } else { Os::Linux };
    ACTIONS.iter().filter(move |a| a.os == os)
}

/// Curated arguments: (action id, argument, label). An argument-taking action
/// accepts only these — or, where noted, an id from a list read live.
pub const CURATED_ARGS: &[(&str, &str, &str)] = &[
    ("win.open-page", "reputation", "Reputation-based protection"),
    ("win.open-page", "history", "Protection history"),
    ("win.open-page", "virus", "Virus & threat protection"),
    ("win.open-page", "ransomware", "Ransomware protection"),
    ("win.open-page", "windows_update", "Windows Update"),
    ("win.open-page", "optional_updates", "Optional updates"),
    ("win.open-page", "troubleshoot", "Troubleshooters"),
    ("win.open-page", "storage", "Storage Sense"),
    ("win.open-page", "sound", "Sound settings"),
    ("win.open-page", "network", "Network status"),
    ("win.open-page", "device_manager", "Device Manager"),
    ("win.open-page", "reliability", "Reliability Monitor"),
    // winget installer (legacy tweaks.rs APPS)
    ("win.act.winget-install", "Brave.Brave", "Brave Browser"),
    ("win.act.winget-install", "MullvadVPN.MullvadVPN", "Mullvad VPN"),
    ("win.act.winget-install", "Valve.Steam", "Steam"),
    ("win.act.winget-install", "Spotify.Spotify", "Spotify"),
    ("win.act.winget-install", "Bitwarden.Bitwarden", "Bitwarden"),
    ("win.act.winget-install", "OpenWhisperSystems.Signal", "Signal"),
    ("win.act.winget-install", "Henry++.simplewall", "simplewall"),
    ("win.act.winget-install", "OO-Software.ShutUp10", "O&O ShutUp10++"),
    // Windows troubleshooter packs (legacy ts_launch_pack)
    ("win.pack", "internet", "Internet connections"),
    ("win.pack", "adapter", "Network adapter"),
    ("win.pack", "audio", "Playing audio"),
    ("win.pack", "recording", "Recording audio"),
    ("win.pack", "bluetooth", "Bluetooth"),
    ("win.pack", "update", "Windows Update"),
    ("win.pack", "printer", "Printer"),
    ("win.pack", "power", "Power"),
    ("win.pack", "search", "Search and indexing"),
    ("win.pack", "device", "Hardware and devices"),
    ("win.pack", "keyboard", "Keyboard"),
    // Linux Flathub installer (the winget list, Linux edition)
    ("linux.gaming.install", "gamemode", "GameMode"),
    ("linux.gaming.install", "mangohud", "MangoHud"),
    ("linux.app.flatpak-install", "com.brave.Browser", "Brave Browser"),
    ("linux.app.flatpak-install", "com.valvesoftware.Steam", "Steam"),
    ("linux.app.flatpak-install", "com.spotify.Client", "Spotify"),
    ("linux.app.flatpak-install", "com.bitwarden.desktop", "Bitwarden"),
    ("linux.app.flatpak-install", "org.signal.Signal", "Signal"),
    ("linux.app.flatpak-install", "net.mullvad.MullvadBrowser", "Mullvad Browser"),
    ("linux.app.flatpak-install", "com.github.tchx84.Flatseal", "Flatseal (Flatpak permissions)"),
    ("linux.app.flatpak-install", "net.davidotek.pupgui2", "ProtonUp-Qt (Proton versions)"),
];

/// Removal catalogs live in `debloat.rs`; firmware ids come from fwupd.
fn arg_allowed(p: &Platform, id: &str, a: &str) -> Result<(), String> {
    if !gridlock_core::protocol::valid_arg(a) {
        return Err(format!("invalid argument {a:?}"));
    }
    if CURATED_ARGS.iter().any(|(i, v, _)| *i == id && *v == a) {
        return Ok(());
    }
    match id {
        "win.debloat.remove" | "linux.debloat.flatpak-remove" | "linux.debloat.snap-remove" | "linux.debloat.apt-remove" => {
            crate::debloat::removal_allowed(p, id, a)
        }
        "linux.fw.update" => crate::troubleshoot::firmware_device_allowed(p, a),
        "win.drivers.install" if is_update_id(a) => Ok(()),
        #[cfg(windows)]
        "win.defender.booster-on" if crate::windows::defense::BOOSTERS.iter().any(|b| b.id == a) => Ok(()),
        #[cfg(windows)]
        "win.defender.booster-off" if crate::windows::defense::BOOSTERS.iter().any(|b| b.id == a && b.reversible()) => Ok(()),
        // Measured upload speed in whole Mbit/s.
        "win.latency.qos-on" if a.parse::<u32>().is_ok_and(|m| (1..=10_000).contains(&m)) => Ok(()),
        "win.debloat.install" if crate::debloat::WIN_CATALOG.iter().any(|(k, ..)| *k == a) => Ok(()),
        "win.debloat.uninstall" => crate::winprograms::removal_allowed(a),
        "win.update.install" | "linux.update.install" => crate::update::version_allowed(a),
        "linux.app.flatpak-install" if crate::debloat::LINUX_CATALOG.iter().any(|(k, ..)| *k == a) => Ok(()),
        _ => Err(format!("{a:?} is not on the list for this action")),
    }
}

/// A Windows Update id (GUID shape).
fn is_update_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36 && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

/// Run an action. `privileged` = we are the helper (or the simulation);
/// admin actions from the UI go through the helper instead.
pub fn run(p: &Platform, id: &str, a: Option<&str>, privileged: bool) -> Response {
    let Some(s) = spec(id) else { return Response::err(format!("unknown action {id}")) };
    let os = if cfg!(windows) { Os::Windows } else { Os::Linux };
    if s.os != os {
        return Response::err(format!("{} is not available on this OS", s.label));
    }
    if s.takes_arg != a.is_some() {
        return Response::err(if s.takes_arg { "this action needs a choice from its list" } else { "this action takes no argument" });
    }
    if let Some(a) = a
        && let Err(e) = arg_allowed(p, id, a)
    {
        return Response::err(e);
    }
    if s.admin && !privileged {
        return p.run_admin(Request::RunAction { id: id.into(), arg: a.map(str::to_string) }, None);
    }
    if !s.admin && privileged && !p.is_simulated() {
        return Response::err("this action runs as you; GridLock runs it without the helper");
    }
    if p.is_simulated() {
        return Response::ok(format!("{} — simulated, nothing was run", s.label), serde_json::json!({ "simulated": true }));
    }
    #[cfg(target_os = "linux")]
    return crate::linux::actions::run(p, s, a);
    #[cfg(windows)]
    return crate::windows::actions::run(p, s, a);
}

/// Last `n` meaningful lines of a tool's output (sfc/dism print progress junk).
pub fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_protocol_safe() {
        let mut seen = HashSet::new();
        for a in ACTIONS {
            assert!(seen.insert(a.id), "duplicate {}", a.id);
            assert!(gridlock_core::protocol::valid_id(a.id), "{}", a.id);
        }
        for (id, v, _) in CURATED_ARGS {
            let s = spec(id).unwrap_or_else(|| panic!("{id}"));
            assert!(s.takes_arg, "{id}");
            assert!(v.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-_".contains(&b)), "{v}");
        }
    }

    #[test]
    fn program_removal_and_update_take_only_checked_arguments() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let id = "win.debloat.uninstall";
        assert!(spec(id).is_some_and(|s| s.takes_arg && !s.admin && s.os == Os::Windows));
        // Never a path, a command or free text (and off Windows nothing at all).
        for bad in ["C:\\Windows\\System32\\cmd.exe", "m64-0123 /x", "", "nope", "m64-00000000000000000000"] {
            assert!(arg_allowed(&p, id, bad).is_err(), "{bad:?}");
        }
        assert!(!run(&p, id, None, false).ok);
        for id in ["win.update.install", "linux.update.install"] {
            let s = spec(id).unwrap();
            assert!(s.takes_arg, "{id}");
            // Linux installs through the helper; Windows' Setup asks for admin rights itself.
            assert_eq!(s.admin, s.os == Os::Linux, "{id}");
            assert!(arg_allowed(&p, id, "999.0.0").is_ok());
            for bad in [crate::update::current(), "0.0.1", "1.3", "v9.0.0", "9.0.0-rc1", "../9.0.0", ""] {
                assert!(arg_allowed(&p, id, bad).is_err(), "{id} {bad:?}");
            }
        }
    }

    #[test]
    fn simulation_runs_nothing_and_refuses_free_text() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        let lx = "linux.app.flatpak-install";
        let r = run(&p, lx, Some("com.valvesoftware.Steam"), false);
        if cfg!(windows) {
            assert!(!r.ok);
        } else {
            assert!(r.ok, "{}", r.message);
            assert!(!run(&p, lx, Some("org.evil.App"), false).ok);
            assert!(!run(&p, lx, Some("a;rm -rf"), false).ok);
            assert!(!run(&p, lx, None, false).ok);
            assert!(run(&p, "linux.repair.journal-vacuum", None, false).ok);
            assert!(!run(&p, "linux.repair.journal-vacuum", Some("x"), false).ok);
        }
        assert!(!run(&p, "nope", None, false).ok);
        // Windows pages and Defender boosters: only names from the lists.
        assert!(arg_allowed(&p, "win.open-page", "reputation").is_ok());
        assert!(arg_allowed(&p, "win.open-page", "ms-settings:privacy").is_err());
        assert!(arg_allowed(&p, "win.defender.booster-on", "made_up").is_err());
    }

    #[test]
    fn tail_keeps_last_lines() {
        assert_eq!(tail("a\n\n b \nc\nd", 2), "c\nd");
    }
}
