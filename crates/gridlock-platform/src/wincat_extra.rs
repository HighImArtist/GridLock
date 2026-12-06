//! Windows switches added in 1.1, written by hand (the rows in
//! `wincat_data.rs` are generated from the old app and stay as they were).
//!
//! Each value was checked against a named source before it went in:
//! Chris Titus Tech's WinUtil (`config/tweaks.json`, MIT licence), Microsoft
//! Learn, or NVIDIA's support pages. None of these is an FPS switch, and none
//! is placed on the Game FPS Boost page.

use super::{RegSpec, RegW};

pub const EXTRA_TWEAKS: &[RegSpec] = &[
    RegSpec {
        id: "x-numlock",
        name: "Num Lock on at sign-in",
        desc: "The number pad is ready as soon as you sign in, instead of typing arrows until you press Num Lock. Fast Startup can remember the last state instead.",
        places: &[("registry", "safe")],
        // WinUtil WPFToggleNumLock.
        writes: &[RegW { key: "HKCU\\Control Panel\\Keyboard", name: "InitialKeyboardIndicators", dword: false, value: "2" }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-snap-off",
        name: "Turn off window snapping",
        desc: "Windows stop jumping to half the screen or full size when you drag them to an edge. The same switch as Settings → System → Multitasking → Snap windows.",
        places: &[("registry", "safe")],
        // WinUtil WPFToggleWindowSnapping.
        writes: &[RegW { key: "HKCU\\Control Panel\\Desktop", name: "WindowArrangementActive", dword: false, value: "0" }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-notepad-ai",
        name: "Turn off AI features in Notepad",
        desc: "Removes the Copilot button and the Rewrite and Summarize features from Notepad, for every account on this PC. Uses Microsoft's own policy for it.",
        places: &[("registry", "advanced")],
        // WinUtil WPFTweaksWindowsAI; policy "Disable AI features in Notepad".
        writes: &[RegW { key: "HKLM\\SOFTWARE\\Policies\\WindowsNotepad", name: "DisableAIFeatures", dword: true, value: "1" }],
        reboot: false,
        relog: false,
    },
    RegSpec {
        id: "x-utc-clock",
        name: "Keep the PC's clock in UTC (dual boot with Linux)",
        desc: "Windows normally stores local time in the PC's hardware clock and Linux stores UTC, so the clock is hours off after every switch between the two. This makes Windows use UTC too. Only useful on a PC that also starts Linux.",
        places: &[("tweaks", "advanced")],
        // WinUtil WPFTweaksUTC.
        writes: &[RegW {
            key: "HKLM\\SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation",
            name: "RealTimeIsUniversal",
            dword: true,
            value: "1",
        }],
        reboot: true,
        relog: false,
    },
    RegSpec {
        id: "x-mpo-off",
        name: "Turn off multiplane overlay (flicker and stutter fix)",
        desc: "A workaround NVIDIA published for desktop apps and browsers that flicker, go black or stutter on some PCs. It is not a speed-up: leave it off unless you see that problem, because windowed games can lose a little smoothness without the overlay. CAUTION: only for PCs that show the problem.",
        places: &[("tweaks", "caution")],
        // NVIDIA support answer 5157 (mpo_disable.reg); WinUtil WPFMultiplaneOverlay.
        writes: &[RegW { key: "HKLM\\SOFTWARE\\Microsoft\\Windows\\Dwm", name: "OverlayTestMode", dword: true, value: "5" }],
        reboot: true,
        relog: false,
    },
    RegSpec {
        id: "x-wu-defer",
        name: "Windows Update: wait before installing new versions",
        desc: "Holds back the yearly feature update for 365 days and monthly quality updates for 4 days, so problems other people run into are fixed before the update reaches this PC. Security fixes still arrive, four days later. CAUTION: those four days are a real, if small, delay in protection.",
        places: &[("tweaks", "caution")],
        // Microsoft Learn, Configure Windows Update for Business (deferral policies).
        writes: &[
            RegW {
                key: "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                name: "DeferFeatureUpdates",
                dword: true,
                value: "1",
            },
            RegW {
                key: "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                name: "DeferFeatureUpdatesPeriodInDays",
                dword: true,
                value: "365",
            },
            RegW {
                key: "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                name: "DeferQualityUpdates",
                dword: true,
                value: "1",
            },
            RegW {
                key: "HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                name: "DeferQualityUpdatesPeriodInDays",
                dword: true,
                value: "4",
            },
        ],
        reboot: false,
        relog: false,
    },
];
