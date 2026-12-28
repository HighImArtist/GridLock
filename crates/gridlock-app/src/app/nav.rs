//! The panels and how the sidebar lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Dashboard,
    Sysmon,
    Security,
    Exe,
    Vpn,
    Overclock,
    Nvidia,
    Amd,
    Display,
    Msi,
    Tweaks,
    Restore,
    Registry,
    Latency,
    Fps,
    Games,
    Debloat,
    Troubleshoot,
    Theme,
    Updates,
}

pub struct NavItem {
    pub panel: Panel,
    pub title: &'static str,
    pub keywords: &'static str,
}

/// The Registry Editor page holds sysctl settings on Linux, which has no
/// registry, so it carries a Linux name there.
pub const REGISTRY_TITLE: &str = if cfg!(windows) { "Registry Editor" } else { "Kernel Settings" };

const fn nav(panel: Panel, title: &'static str, keywords: &'static str) -> NavItem {
    NavItem { panel, title, keywords }
}

/// The old app's sidebar icon for each panel (lucide, `shell/nav.ts`).
pub fn panel_icon(p: Panel) -> &'static str {
    use crate::icons::*;
    match p {
        Panel::Dashboard => LAYOUT_GRID,
        Panel::Sysmon => ACTIVITY,
        Panel::Security => SHIELD_CHECK,
        Panel::Exe => FILE_SEARCH,
        Panel::Vpn => NETWORK,
        Panel::Overclock => GAUGE,
        Panel::Nvidia => CIRCUIT_BOARD,
        Panel::Amd => CPU,
        Panel::Display => MONITOR,
        Panel::Msi => WAYPOINTS,
        Panel::Tweaks => SLIDERS_HORIZONTAL,
        Panel::Restore => HISTORY,
        Panel::Registry => FILE_CODE_2,
        Panel::Latency => WIFI,
        Panel::Fps => GAMEPAD_2,
        Panel::Games => JOYSTICK,
        Panel::Debloat => PACKAGE_MINUS,
        Panel::Troubleshoot => WRENCH,
        Panel::Theme => PALETTE,
        Panel::Updates => DOWNLOAD,
    }
}

/// The legacy navigation, group by group.
pub const NAV: &[(&str, &[NavItem])] = &[
    (
        "Overview",
        &[
            nav(Panel::Dashboard, "Dashboard", "home overview status"),
            nav(Panel::Sysmon, "System Monitor", "processes task manager cpu ram kill"),
        ],
    ),
    (
        "Security",
        &[
            nav(Panel::Security, "Security Center", "defender firewall virustotal scan kill switch hardening"),
            nav(Panel::Exe, "EXE Interceptor", "downloads scanner signature policy guard checksum"),
            nav(Panel::Vpn, "VPN Manager", "wireguard tunnel kill switch"),
        ],
    ),
    (
        "Hardware",
        &[
            nav(Panel::Overclock, "Overclock Suite", "gpu clock power limit fan profile cpu turbo throttle"),
            nav(Panel::Nvidia, "NVIDIA Optimizer", "gpu driver 3d settings latency"),
            nav(Panel::Amd, "AMD Optimizer", "ryzen ulps core parking x3d radeon"),
            nav(Panel::Display, "Display & Monitors", "resolution refresh hz hdr gamma primary"),
            nav(Panel::Msi, "MSI / IRQ Affinity", "interrupt msi affinity latency irq"),
        ],
    ),
    (
        "Optimization",
        &[
            nav(Panel::Tweaks, "System Tweaks", "privacy settings services apps"),
            nav(Panel::Restore, "Restore Points", "undo revert backup watchdog"),
            nav(Panel::Registry, REGISTRY_TITLE, "registry keys sysctl kernel settings"),
            nav(Panel::Latency, "Network & Latency", "ping bufferbloat lag sqm wifi ethernet speed test jitter"),
            nav(Panel::Fps, "Game FPS Boost", "gaming performance game mode hags"),
            nav(
                Panel::Games,
                "Game Profiles",
                "per game steam heroic proton wine launch options gamemode mangohud smooth motion fullscreen optimizations",
            ),
            nav(Panel::Debloat, "DeBloater", "remove apps programs uninstall winget flatpak snap install"),
        ],
    ),
    (
        "Repair",
        &[
            nav(
                Panel::Troubleshoot,
                "Troubleshooter",
                "sfc dism chkdsk network reset update drivers firmware crash diagnose health journal",
            ),
            nav(Panel::Theme, "Theme Builder", "accent colour color"),
            nav(Panel::Updates, "Updates", "update version upgrade new release download"),
        ],
    ),
];

pub fn panel_title(p: Panel) -> &'static str {
    NAV.iter().flat_map(|(_, items)| items.iter()).find(|n| n.panel == p).map(|n| n.title).unwrap_or("")
}

/// A placement's panel id → panel.
pub fn panel_for(id: &str) -> Panel {
    match id {
        "security" => Panel::Security,
        "overclock" => Panel::Overclock,
        "nvidia" => Panel::Nvidia,
        "amd" => Panel::Amd,
        "display" => Panel::Display,
        "msimode" => Panel::Msi,
        "registry" => Panel::Registry,
        "latency" => Panel::Latency,
        "fps" => Panel::Fps,
        "games" => Panel::Games,
        "debloat" => Panel::Debloat,
        "troubleshoot" => Panel::Troubleshoot,
        "restore" => Panel::Restore,
        "update" => Panel::Updates,
        _ => Panel::Tweaks,
    }
}
