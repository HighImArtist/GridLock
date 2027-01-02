//! Windows switches added in 1.1, written by hand (the rows in
//! `wincat_data.rs` are generated from the old app and stay as they were).
//!
//! Each value was checked against a named source before it went in:
//! Chris Titus Tech's WinUtil (`config/tweaks.json`, MIT licence), Microsoft
//! Learn, or NVIDIA's support pages. None of these is an FPS switch, and none
//! is placed on the Game boost page.

use super::{RegSpec, RegW};

pub const EXTRA_TWEAKS: &[RegSpec] = &[
    // ── Speed: waits and extra work Windows adds to everyday clicks ──
    RegSpec {
        id: "x-classic-menu",
        name: "Instant right-click menu (Windows 11)",
        desc: "Brings back the full Windows 10 right-click menu on the desktop, files and folders. It opens noticeably faster than the Windows 11 one and needs no 'Show more options'. No change on Windows 10. Sign out and back in for it to take effect.",
        places: &[("registry", "speed")],
        // An empty default value here stops Explorer loading the new menu.
        writes: &[RegW {
            key: "HKCU\\Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\\InprocServer32",
            name: "",
            dword: false,
            value: "",
        }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-hover",
        name: "Show tooltips and hover menus sooner",
        desc: "Windows waits 400 milliseconds with the mouse resting on something before it reacts. This makes it 20. Sign out and back in for it to take effect.",
        places: &[("registry", "speed")],
        writes: &[RegW { key: "HKCU\\Control Panel\\Mouse", name: "MouseHoverTime", dword: false, value: "20" }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-thumb-hover",
        name: "Show taskbar previews sooner",
        desc: "Shortens the wait before the small window previews appear when you point at a taskbar icon. Sign out and back in for it to take effect.",
        places: &[("registry", "speed")],
        writes: &[RegW {
            key: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            name: "ExtendedUIHoverTime",
            dword: true,
            value: "100",
        }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-folder-type",
        name: "Open big folders faster",
        desc: "File Explorer looks through a folder's files to guess whether it holds pictures, music or documents before it picks a layout, which makes folders such as Downloads slow to open. This stops the guessing: folders you have not set up yourself show as a normal list.",
        places: &[("registry", "speed")],
        // WinUtil WPFTweaksDisableExplorerAutoDiscovery, without deleting saved views.
        writes: &[RegW {
            key: "HKCU\\Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\Bags\\AllFolders\\Shell",
            name: "FolderType",
            dword: false,
            value: "NotSpecified",
        }],
        reboot: false,
        relog: true,
    },
    RegSpec {
        id: "x-home-recent",
        name: "Open File Explorer without the recent files list",
        desc: "File Explorer's start page collects your recent files and frequent folders every time it opens, which can stall it when some are on a slow or missing drive. This leaves them out. Your pinned folders stay.",
        places: &[("registry", "speed")],
        writes: &[
            RegW { key: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer", name: "ShowRecent", dword: true, value: "0" },
            RegW { key: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer", name: "ShowFrequent", dword: true, value: "0" },
        ],
        reboot: false,
        relog: false,
    },
    RegSpec {
        id: "x-service-timeout",
        name: "Shut down faster when a service hangs",
        desc: "At shutdown Windows gives background services five seconds to close before it ends them. This gives them two. CAUTION: a database or sync service that needs longer is cut off and can lose what it was writing. Needs a restart.",
        places: &[("registry", "caution")],
        writes: &[RegW { key: "HKLM\\SYSTEM\\CurrentControlSet\\Control", name: "WaitToKillServiceTimeout", dword: false, value: "2000" }],
        reboot: true,
        relog: false,
    },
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
