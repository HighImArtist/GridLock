//! DeBloater (legacy `debloat.rs`): a curated list of removable apps with a
//! live "installed" flag, one-click Auto-delete of the safe subset, and a
//! curated installer catalog.
//!
//! * **Windows** — Appx removal per user by family name (the legacy list,
//!   verbatim), the legacy installer catalog (winget / Microsoft Store /
//!   Steam / official download page). Removing any installed program is in
//!   `winprograms.rs` (1.3.0; it replaced the winget removal of 1.1.1).
//! * **Linux** — suggestions for Flatpak, Snap and apt. Nothing is ever
//!   removed automatically unless it is in the curated `auto` subset, core
//!   packages are never offered, and an apt removal is first simulated: if it
//!   would take ANY other package with it, GridLock refuses. Installs come from
//!   Flathub, per user.
//!
//! The UI (and the helper protocol) can only name an entry of these lists.

use crate::Platform;
use serde::Serialize;

#[path = "debloat_data.rs"]
mod data;
pub use data::{CATALOG as WIN_CATALOG, CATEGORIES as WIN_CATEGORIES, REMOVABLE as WIN_REMOVABLE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Appx,
    Flatpak,
    Snap,
    Apt,
}

impl Kind {
    pub fn action(self) -> &'static str {
        match self {
            Kind::Appx => "win.debloat.remove",
            Kind::Flatpak => "linux.debloat.flatpak-remove",
            Kind::Snap => "linux.debloat.snap-remove",
            Kind::Apt => "linux.debloat.apt-remove",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Appx => "Store app",
            Kind::Flatpak => "Flatpak",
            Kind::Snap => "Snap",
            Kind::Apt => "apt package",
        }
    }
}

/// (kind, id, friendly name, explanation, part of Auto-delete)
pub const LINUX_REMOVABLE: &[(Kind, &str, &str, &str, bool)] = &[
    (
        Kind::Apt,
        "popularity-contest",
        "Popularity contest",
        "Sends Ubuntu a weekly list of the packages you use. Off by default, but installed.",
        true,
    ),
    (Kind::Apt, "ubuntu-report", "Ubuntu report", "Sends hardware and install statistics to Canonical after setup.", true),
    (
        Kind::Apt,
        "apport-kde",
        "Crash reporter (KDE window)",
        "The window that offers to send crash reports to Canonical. Crashes are still logged by systemd.",
        true,
    ),
    (Kind::Apt, "kerneloops", "Kernel oops reporter", "Uploads kernel crash signatures to a public database.", true),
    (Kind::Apt, "kmahjongg", "KMahjongg", "Mahjongg solitaire game from KDE.", true),
    (Kind::Apt, "kmines", "KMines", "Minesweeper-style game from KDE.", true),
    (Kind::Apt, "kpat", "KPatience", "Card games (solitaire) from KDE.", true),
    (Kind::Apt, "ksudoku", "KSudoku", "Sudoku game from KDE.", true),
    (Kind::Apt, "konversation", "Konversation", "IRC chat client.", false),
    (Kind::Apt, "ktorrent", "KTorrent", "BitTorrent client.", false),
    (Kind::Apt, "skanlite", "Skanlite", "Scanner app — keep it if you scan documents.", false),
    (Kind::Apt, "thunderbird", "Thunderbird", "Email and calendar app — keep it if you read mail on this PC.", false),
    (Kind::Apt, "elisa", "Elisa", "KDE's music player.", false),
    (Kind::Snap, "thunderbird", "Thunderbird (snap)", "Email and calendar app — keep it if you read mail on this PC.", false),
    (Kind::Snap, "firefox", "Firefox (snap)", "Ubuntu's default browser. Only remove it if you use another browser.", false),
    (Kind::Snap, "snap-store", "App Center (snap)", "Ubuntu's snap store front-end. Discover covers Flatpak and apt on KDE.", false),
    (Kind::Flatpak, "org.kde.kpat", "KPatience (Flatpak)", "Card games (solitaire) from KDE.", true),
    (Kind::Flatpak, "org.kde.kmahjongg", "KMahjongg (Flatpak)", "Mahjongg solitaire game from KDE.", true),
    (Kind::Flatpak, "org.kde.kmines", "KMines (Flatpak)", "Minesweeper-style game from KDE.", true),
];

/// Packages GridLock refuses to remove whatever a list says (defence in depth).
const NEVER: &[&str] = &[
    "snapd",
    "core",
    "core18",
    "core20",
    "core22",
    "core24",
    "bare",
    "gtk-common-themes",
    "gnome-42-2204",
    "plasma-desktop",
    "kde-plasma-desktop",
    "kubuntu-desktop",
    "ubuntu-desktop",
    "systemd",
    "dpkg",
    "apt",
    "sudo",
    "linux-image-generic",
    "network-manager",
    "pipewire",
    "sddm",
];

/// Linux installer catalog: (Flathub app id, name, category, description).
pub const LINUX_CATALOG: &[(&str, &str, &str, &str)] = &[
    ("com.brave.Browser", "Brave", "Browsers", "Chromium browser with ad and tracker blocking built in."),
    ("com.google.Chrome", "Google Chrome", "Browsers", "Google's browser."),
    ("org.mozilla.firefox", "Firefox", "Browsers", "Mozilla's open-source browser."),
    ("io.gitlab.librewolf-community", "LibreWolf", "Browsers", "Firefox with telemetry stripped and privacy defaults."),
    ("com.vivaldi.Vivaldi", "Vivaldi", "Browsers", "Highly customisable Chromium browser."),
    ("app.zen_browser.zen", "Zen Browser", "Browsers", "Firefox-based browser with vertical tabs and workspaces."),
    ("org.torproject.torbrowser-launcher", "Tor Browser", "Browsers", "Browses through the Tor network for anonymity."),
    ("net.mullvad.MullvadBrowser", "Mullvad Browser", "Browsers", "Tor Browser's anti-fingerprinting without the Tor network."),
    ("io.github.ungoogled_software.ungoogled_chromium", "Ungoogled Chromium", "Browsers", "Chromium with Google services removed."),
    ("com.discordapp.Discord", "Discord", "Communication", "Voice, video and text chat for communities and gaming."),
    (
        "dev.vencord.Vesktop",
        "Vesktop",
        "Communication",
        "Lighter Discord app with the Vencord mod built in (and working screen sharing on Wayland).",
    ),
    ("org.signal.Signal", "Signal", "Communication", "End-to-end encrypted messenger."),
    ("org.telegram.desktop", "Telegram", "Communication", "Cloud-based messenger."),
    ("im.riot.Riot", "Element", "Communication", "Client for the decentralised Matrix chat network."),
    ("com.slack.Slack", "Slack", "Communication", "Team chat and channels."),
    ("us.zoom.Zoom", "Zoom", "Communication", "Video meetings."),
    ("org.mozilla.Thunderbird", "Thunderbird", "Communication", "Open-source email and calendar client."),
    ("com.valvesoftware.Steam", "Steam", "Gaming", "Valve's game store and launcher, with Proton for Windows games."),
    ("com.heroicgameslauncher.hgl", "Heroic Games Launcher", "Gaming", "Epic Games, GOG and Amazon games on Linux."),
    ("net.lutris.Lutris", "Lutris", "Gaming", "Game manager for Wine, emulators and other launchers."),
    ("com.usebottles.bottles", "Bottles", "Gaming", "Runs Windows programs in managed Wine prefixes."),
    ("net.davidotek.pupgui2", "ProtonUp-Qt", "Gaming", "Installs Proton-GE and other compatibility tools."),
    ("com.github.Matoking.protontricks", "Protontricks", "Gaming", "Winetricks for Steam's Proton games."),
    ("org.prismlauncher.PrismLauncher", "Prism Launcher", "Gaming", "Minecraft launcher with multiple instances and mods."),
    ("com.bitwarden.desktop", "Bitwarden", "Security & Privacy", "Open-source password manager."),
    ("org.keepassxc.KeePassXC", "KeePassXC", "Security & Privacy", "Offline password manager."),
    ("com.github.tchx84.Flatseal", "Flatseal", "Security & Privacy", "Review and change what each Flatpak app may access."),
    ("org.localsend.localsend_app", "LocalSend", "Utilities", "Share files with nearby phones and PCs without the internet."),
    (
        "io.missioncenter.MissionCenter",
        "Mission Center",
        "Hardware & Diagnostics",
        "Task-manager style CPU, GPU, disk and network monitor.",
    ),
    ("io.github.flattool.Warehouse", "Warehouse", "Utilities", "Manage Flatpak apps, their data and old versions."),
    ("org.qbittorrent.qBittorrent", "qBittorrent", "Utilities", "Ad-free BitTorrent client."),
    ("org.videolan.VLC", "VLC", "Multimedia", "Plays nearly every audio and video format."),
    ("io.mpv.Mpv", "mpv", "Multimedia", "Minimal, very capable video player."),
    ("com.obsproject.Studio", "OBS Studio", "Multimedia", "Screen recording and streaming."),
    ("com.spotify.Client", "Spotify", "Multimedia", "Music streaming."),
    ("org.audacityteam.Audacity", "Audacity", "Multimedia", "Audio recording and editing."),
    ("org.gimp.GIMP", "GIMP", "Multimedia", "Image editing."),
    ("org.inkscape.Inkscape", "Inkscape", "Multimedia", "Vector graphics."),
    ("org.blender.Blender", "Blender", "Multimedia", "3D modelling, animation and video editing."),
    ("org.kde.kdenlive", "Kdenlive", "Multimedia", "KDE's video editor."),
    ("com.github.wwmm.easyeffects", "Easy Effects", "Multimedia", "Equalizer and effects for PipeWire audio."),
    ("org.libreoffice.LibreOffice", "LibreOffice", "Documents", "Office suite: documents, spreadsheets, presentations."),
    ("md.obsidian.Obsidian", "Obsidian", "Documents", "Markdown notes and knowledge base."),
    ("com.visualstudio.code", "Visual Studio Code", "Development", "Microsoft's code editor."),
    ("io.podman_desktop.PodmanDesktop", "Podman Desktop", "Development", "Containers without a root daemon."),
];

pub const LINUX_CATEGORIES: &[&str] = &[
    "Browsers",
    "Communication",
    "Gaming",
    "Security & Privacy",
    "Utilities",
    "Hardware & Diagnostics",
    "Multimedia",
    "Documents",
    "Development",
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Removable {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    pub desc: String,
    pub auto: bool,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Installable {
    pub id: String,
    pub name: String,
    pub category: String,
    pub desc: String,
    /// `winget`, `store`, `steam`, `github`, `web`, `flathub`.
    pub source: String,
}

/// A winget package id (`Publisher.Name`, `Microsoft.VCRedist.2015+.x64`).
pub fn is_winget_id(s: &str) -> bool {
    let segs: Vec<&str> = s.split('.').collect();
    segs.len() >= 2
        && segs.iter().all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_')))
}

#[derive(Debug, PartialEq)]
pub enum Source<'a> {
    Winget(&'a str),
    Store(&'a str),
    Steam(u32),
    GitHub(&'a str, &'a str),
    Page(&'a str),
}

fn valid_repo_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn parse_source(pkg: &str) -> Option<Source<'_>> {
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
        return (valid_repo_part(owner) && valid_repo_part(repo)).then_some(Source::GitHub(owner, repo));
    }
    if let Some(url) = pkg.strip_prefix("page:") {
        let ok = url.starts_with("https://") && url.len() < 300 && !url.chars().any(|c| c.is_whitespace() || c == '"' || c.is_control());
        return ok.then_some(Source::Page(url));
    }
    is_winget_id(pkg).then_some(Source::Winget(pkg))
}

pub fn catalog() -> (Vec<&'static str>, Vec<Installable>) {
    if cfg!(windows) {
        let apps = WIN_CATALOG
            .iter()
            .map(|(id, pkg, name, cat, desc)| Installable {
                id: id.to_string(),
                name: name.to_string(),
                category: cat.to_string(),
                desc: desc.to_string(),
                source: match parse_source(pkg) {
                    Some(Source::Store(_)) => "store",
                    Some(Source::Steam(_)) => "steam",
                    Some(Source::GitHub(..)) => "github",
                    Some(Source::Page(_)) => "web",
                    _ => "winget",
                }
                .into(),
            })
            .collect();
        (WIN_CATEGORIES.to_vec(), apps)
    } else {
        let apps = LINUX_CATALOG
            .iter()
            .map(|(id, name, cat, desc)| Installable {
                id: id.to_string(),
                name: name.to_string(),
                category: cat.to_string(),
                desc: desc.to_string(),
                source: "flathub".into(),
            })
            .collect();
        (LINUX_CATEGORIES.to_vec(), apps)
    }
}

/// The curated removable list with a live installed flag.
pub fn removable(p: &Platform) -> Result<Vec<Removable>, String> {
    if p.is_simulated() {
        return Ok(entries(&|_, _| false));
    }
    #[cfg(windows)]
    {
        let installed = crate::windows::apps::appx_names()?;
        Ok(entries(&|_, id| installed.contains(&id.to_ascii_lowercase())))
    }
    #[cfg(target_os = "linux")]
    {
        let inst = crate::linux::packages::installed();
        Ok(entries(&|k, id| inst.has(k, id)))
    }
}

fn entries(installed: &dyn Fn(Kind, &str) -> bool) -> Vec<Removable> {
    if cfg!(windows) {
        WIN_REMOVABLE
            .iter()
            .map(|(appx, name, desc, auto)| Removable {
                kind: Kind::Appx,
                id: appx.to_string(),
                name: name.to_string(),
                desc: desc.to_string(),
                auto: *auto,
                installed: installed(Kind::Appx, appx),
            })
            .collect()
    } else {
        LINUX_REMOVABLE
            .iter()
            .map(|(k, id, name, desc, auto)| Removable {
                kind: *k,
                id: id.to_string(),
                name: name.to_string(),
                desc: desc.to_string(),
                auto: *auto,
                installed: installed(*k, id),
            })
            .collect()
    }
}

/// Gate for `actions::run`: only a curated entry, never a core package, and
/// (apt) only when removing it takes nothing else with it.
pub fn removal_allowed(p: &Platform, action: &str, id: &str) -> Result<(), String> {
    if NEVER.contains(&id) {
        return Err(format!("{id} is part of the system; GridLock never removes it"));
    }
    let listed = match action {
        "win.debloat.remove" => WIN_REMOVABLE.iter().any(|(a, ..)| *a == id),
        _ => LINUX_REMOVABLE.iter().any(|(k, i, ..)| k.action() == action && *i == id),
    };
    if !listed {
        return Err(format!("{id} is not on GridLock's removable list"));
    }
    if action == "linux.debloat.apt-remove" && !p.is_simulated() {
        #[cfg(target_os = "linux")]
        return crate::linux::packages::apt_removal_is_contained(id);
    }
    Ok(())
}

/// Entries of the Auto-delete subset that are installed now.
pub fn auto_targets(list: &[Removable]) -> Vec<&Removable> {
    list.iter().filter(|r| r.auto && r.installed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn legacy_windows_lists_are_intact() {
        assert!(WIN_REMOVABLE.len() >= 35, "{}", WIN_REMOVABLE.len());
        assert!(WIN_CATALOG.len() >= 100, "{}", WIN_CATALOG.len());
        let mut ids = HashSet::new();
        for (id, pkg, _, cat, _) in WIN_CATALOG {
            assert!(ids.insert(*id), "duplicate {id}");
            assert!(parse_source(pkg).is_some(), "bad source {pkg}");
            assert!(WIN_CATEGORIES.contains(cat));
        }
        let names: HashSet<String> = WIN_REMOVABLE.iter().map(|r| r.0.to_ascii_lowercase()).collect();
        for keep in
            ["microsoft.windowsstore", "microsoft.desktopappinstaller", "microsoft.xboxidentityprovider", "microsoft.windowsterminal"]
        {
            assert!(!names.contains(keep), "{keep}");
        }
    }

    #[test]
    fn linux_lists_are_safe() {
        for (k, id, _, _, _) in LINUX_REMOVABLE {
            assert!(!NEVER.contains(id), "{id}");
            assert!(gridlock_core::protocol::valid_id(id), "{id}");
            assert!(crate::actions::spec(k.action()).is_some());
        }
        let mut seen = HashSet::new();
        for (id, _, cat, _) in LINUX_CATALOG {
            assert!(seen.insert(*id));
            assert!(gridlock_core::protocol::valid_id(id), "{id}");
            assert!(LINUX_CATEGORIES.contains(cat), "{cat}");
        }
    }

    #[test]
    fn sources_parse_strictly() {
        assert_eq!(parse_source("Brave.Brave"), Some(Source::Winget("Brave.Brave")));
        assert_eq!(parse_source("steam:1623730"), Some(Source::Steam(1623730)));
        for bad in ["github:a/b/c", "github:../x", "page:http://x", "msstore:9nksqgp7f2nh", "steam:0", "Foo.Bar baz"] {
            assert_eq!(parse_source(bad), None, "{bad}");
        }
    }

    #[test]
    fn removal_gate() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        assert!(removal_allowed(&p, "linux.debloat.apt-remove", "kpat").is_ok());
        assert!(removal_allowed(&p, "linux.debloat.apt-remove", "systemd").is_err());
        assert!(removal_allowed(&p, "linux.debloat.apt-remove", "bash").is_err());
        assert!(removal_allowed(&p, "linux.debloat.snap-remove", "kpat").is_err());
        assert!(removal_allowed(&p, "win.debloat.remove", "Microsoft.BingNews").is_ok());
        assert!(removal_allowed(&p, "win.debloat.remove", "Microsoft.WindowsStore").is_err());
    }
}
