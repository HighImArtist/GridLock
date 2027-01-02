//! The five parts of GridLock and the tools in each.
use crate::theme::{BLUE, IVORY, LAVENDER, LIME, PINK};
use eframe::egui::Color32;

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

/// One tool: a stop on the line under the top bar.
pub struct Tool {
    pub panel: Panel,
    pub title: &'static str,
    /// What it is for, in the search and on the board.
    pub about: &'static str,
    /// Other words people look for it with.
    pub words: &'static str,
}

/// A part of GridLock: what you came to do.
pub struct Area {
    pub title: &'static str,
    pub colour: Color32,
    pub icon: &'static str,
    pub tools: &'static [Tool],
}

/// Registry values on Windows are kernel settings on Linux, which has no
/// registry.
pub const REGISTRY_TITLE: &str = if cfg!(windows) { "Registry" } else { "Kernel" };

const fn tool(panel: Panel, title: &'static str, about: &'static str, words: &'static str) -> Tool {
    Tool { panel, title, about, words }
}

pub const AREAS: &[Area] = &[
    Area {
        title: "Home",
        colour: IVORY,
        icon: crate::icons::LAYOUT_GRID,
        tools: &[
            tool(Panel::Dashboard, "Overview", "How this PC is doing, and what to do next", "home dashboard status"),
            tool(
                Panel::Sysmon,
                "What's running",
                "Programs and what they use; end one that misbehaves",
                "system monitor processes task manager cpu ram kill",
            ),
        ],
    },
    Area {
        title: "Play",
        colour: PINK,
        icon: crate::icons::GAMEPAD_2,
        tools: &[
            tool(Panel::Fps, "Game boost", "Settings that help games, with what tests show", "fps gaming performance game mode hags"),
            tool(
                Panel::Games,
                "My games",
                "Options for each Steam and Heroic game",
                "game profiles per game steam heroic proton wine launch options gamemode mangohud smooth motion fullscreen optimizations",
            ),
            tool(
                Panel::Latency,
                "Connection",
                "Where your lag comes from, and how to fix it",
                "network latency ping bufferbloat lag sqm wifi ethernet speed test jitter",
            ),
            tool(
                Panel::Display,
                "Screens",
                "Resolution, refresh rate, HDR and colour",
                "display monitors resolution refresh hz hdr gamma primary",
            ),
        ],
    },
    Area {
        title: "Speed",
        colour: LIME,
        icon: crate::icons::ZAP,
        tools: &[
            tool(Panel::Tweaks, "Switches", "Settings of the system, each with its undo", "system tweaks privacy settings services apps"),
            tool(
                Panel::Nvidia,
                "NVIDIA",
                "The driver's settings for your graphics card",
                "nvidia optimizer gpu driver 3d settings latency",
            ),
            tool(
                Panel::Amd,
                "AMD",
                "Ryzen and Radeon settings that are safe to change",
                "amd optimizer ryzen ulps core parking x3d radeon",
            ),
            tool(
                Panel::Overclock,
                "Clocks and fans",
                "Power limit, fan curve and overclock",
                "overclock suite gpu clock power limit fan profile cpu turbo throttle",
            ),
            tool(Panel::Msi, "Interrupts", "How devices call the processor, and on which core", "msi irq affinity interrupt latency"),
            tool(
                Panel::Registry,
                REGISTRY_TITLE,
                if cfg!(windows) { "Chosen registry values, each key shown first" } else { "Chosen sysctl values, each key shown first" },
                "registry editor keys sysctl kernel settings speed snappy",
            ),
        ],
    },
    Area {
        title: "Safety",
        colour: BLUE,
        icon: crate::icons::SHIELD_CHECK,
        tools: &[
            tool(
                Panel::Security,
                "Protection",
                "What guards this PC, and what is open",
                "security center defender firewall virustotal scan kill switch hardening",
            ),
            tool(
                Panel::Exe,
                "Downloads",
                "Checks what you download before you open it",
                "exe interceptor scanner signature policy guard checksum",
            ),
            tool(Panel::Vpn, "VPN", "WireGuard, with a kill switch", "vpn manager wireguard tunnel kill switch"),
        ],
    },
    Area {
        title: "Care",
        colour: LAVENDER,
        icon: crate::icons::WRENCH,
        tools: &[
            tool(
                Panel::Troubleshoot,
                "Fix problems",
                "Finds what is wrong and repairs it",
                "troubleshooter sfc dism chkdsk network reset update drivers firmware crash diagnose health journal",
            ),
            tool(
                Panel::Debloat,
                "Apps",
                "Remove what you don't use, install what you do",
                "debloater remove apps programs uninstall winget flatpak snap install",
            ),
            tool(Panel::Restore, "Undo", "Everything GridLock changed, and the way back", "restore points undo revert backup watchdog"),
            tool(Panel::Updates, "Updates", "A newer GridLock", "update version upgrade new release download"),
            tool(Panel::Theme, "Colours", "GridLock in your own colour", "theme builder accent colour color"),
        ],
    },
];

pub fn area_of(p: Panel) -> &'static Area {
    AREAS.iter().find(|a| a.tools.iter().any(|t| t.panel == p)).unwrap_or(&AREAS[0])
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
