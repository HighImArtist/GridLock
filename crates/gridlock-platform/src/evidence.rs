//! What is actually known about each performance switch: the result of
//! checking every row on the Game FPS Boost page (both systems) against
//! vendor documentation and published tests, December 2026. Full links are in
//! `EVIDENCE.md`.
//!
//! The rule for the page: "Boost everything" only turns on rows with evidence
//! behind them. Rows without a measured gain stay available as plain switches
//! in their own section, labelled as such.

/// How well a switch is supported by tests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// A gain that shows up in controlled tests on ordinary hardware.
    Measured,
    /// Helps on some hardware or in some games; little or nothing elsewhere.
    Situational,
    /// Fixes a crash, stutter or slowdown some games have; no general gain.
    Fix,
    /// No controlled test shows more FPS from it.
    Unproven,
}

impl Level {
    /// The state tag on the row.
    pub fn label(self) -> &'static str {
        match self {
            Level::Measured => "measured gain",
            Level::Situational => "helps in some cases",
            Level::Fix => "fixes a problem",
            Level::Unproven => "no measured gain",
        }
    }

    /// Whether "Boost everything" may include it.
    pub fn in_bundle(self) -> bool {
        self != Level::Unproven
    }
}

pub struct Evidence {
    /// Tweak id, or an id prefix ending in `.` for per-device tweaks.
    pub id: &'static str,
    pub level: Level,
    /// What the tests and documents show, in one or two sentences.
    pub finding: &'static str,
    /// Who measured or documented it.
    pub source: &'static str,
}

const fn e(id: &'static str, level: Level, finding: &'static str, source: &'static str) -> Evidence {
    Evidence { id, level, finding, source }
}

use Level::*;

pub const EVIDENCE: &[Evidence] = &[
    // ── Windows ─────────────────────────────────────────────
    e(
        "win.gamemode",
        Situational,
        "Average FPS barely moves on a fast PC (under 1%). On mid-range PCs with a browser and chat apps open, tests show 2–4% more FPS and clearly better 1% lows. One test on a CPU-limited PC measured a small loss, so check it with a proof run.",
        "MakeUseOf month-long test (2026), fpstweak three-tier test (2026)",
    ),
    e(
        "win.gamedvr",
        Situational,
        "Only matters when background recording was on: Windows then encodes video the whole time you play, and its own setting warns that this may affect performance. Off by default on most PCs.",
        "Windows capture settings; Microsoft Q&A",
    ),
    e(
        "win.fps-gamedvr-policy",
        Situational,
        "Keeps background recording off for every account. Same effect as the switch above: a gain only if recording was on.",
        "Windows capture settings; Microsoft Q&A",
    ),
    e(
        "win.hags",
        Situational,
        "On its own it changes FPS by 0–2% in tests, which is within normal run-to-run variation. It is required for DLSS Frame Generation on RTX 40 and 50 cards, and that is where the real gain is.",
        "fpstweak and The Infobits HAGS tests; CD PROJEKT RED support page on Frame Generation",
    ),
    e(
        "win.power.high-performance",
        Situational,
        "Desktop tests put High Performance within 0–3% of Balanced, often inside the margin of error (CS2: 236.6 against 236.9 FPS). AMD recommends Balanced for Ryzen.",
        "dtptips four-game test (2025), ThourCS2 CS2 test (2025)",
    ),
    e(
        "win.fse",
        Unproven,
        "Microsoft measured fullscreen optimizations at equal or better performance than exclusive fullscreen for almost all users. Turn this off for one game only if that game stutters or lags with it.",
        "Microsoft DirectX blog, Demystifying Fullscreen Optimizations",
    ),
    e("win.fps-gamebarpanel", Unproven, "A convenience: it stops a popup. It does not change FPS.", "Not a performance setting"),
    e(
        "win.fps-sysresp",
        Unproven,
        "Only affects programs that register with the Windows multimedia scheduler, which few games do. Microsoft documents that values under 10 are treated as 20. No controlled test shows an FPS gain.",
        "Microsoft Learn, Multimedia Class Scheduler Service",
    ),
    e(
        "win.fps-netthrottle",
        Unproven,
        "Lifts a packet limit that applies to other network traffic while multimedia is playing. It can help very fast downloads; no controlled test shows a game FPS gain.",
        "Microsoft Learn, Multimedia Class Scheduler Service",
    ),
    e(
        "win.fps-gametask",
        Unproven,
        "Microsoft documents two of these three values as not used by Windows (SFIO Priority, GPU Priority) and says Priority is always treated as 2 in the High category. Games also have to register for the Games task, and most don't.",
        "Microsoft Learn, Multimedia Class Scheduler Service",
    ),
    e(
        "win.fps-prisep",
        Unproven,
        "Changes how long the foreground program runs before others get a turn. Widely recommended, but no controlled before/after test shows more FPS.",
        "No published benchmark found (checked December 2026)",
    ),
    e(
        "win.tw-powerthrottle",
        Unproven,
        "Stops Windows slowing background apps to save power. The game in front is never throttled, so it gains nothing.",
        "Microsoft, Power Throttling design notes",
    ),
    e(
        "win.fps-mouseaccel",
        Unproven,
        "Makes aiming consistent, which is why players turn it off. It has no effect on FPS.",
        "Not a performance setting",
    ),
    e(
        "win.visualfx",
        Unproven,
        "Desktop animations cost nothing while a game runs fullscreen on a dedicated graphics card. May help on very old integrated graphics.",
        "No published benchmark found (checked December 2026)",
    ),
    e(
        "win.transparency",
        Unproven,
        "The blur is drawn by the desktop, not by the game. No measurable FPS change on a dedicated graphics card.",
        "No published benchmark found (checked December 2026)",
    ),
    // ── Linux ───────────────────────────────────────────────
    e(
        "linux.power.profile-performance",
        Situational,
        "The performance profile keeps the CPU at full speed. Phoronix's tests of that setting show gains that vary by game and CPU: largest when the processor limits the game, none when the graphics card does.",
        "Phoronix, GameMode and P-State powersave vs performance (2018)",
    ),
    e(
        "linux.cpu.governor-performance",
        Situational,
        "Same effect as the performance power profile: it helps when the processor limits the game, and does nothing when the graphics card does.",
        "Phoronix, GameMode and P-State powersave vs performance (2018)",
    ),
    e(
        "linux.cpu.epp-performance",
        Situational,
        "Tells the CPU to prefer speed over saving power. Same pattern as the performance governor: a gain only in processor-limited games.",
        "Phoronix, GameMode and P-State powersave vs performance (2018)",
    ),
    e(
        "linux.vm.max-map-count",
        Fix,
        "Stops crashes and failed launches in games that map many memory areas. It does not change FPS. SteamOS, Fedora and Ubuntu ship this value for that reason.",
        "Fedora change IncreaseVmMaxMapCount; Valve SteamOS default",
    ),
    e(
        "linux.kernel.split-lock-off",
        Fix,
        "Since kernel 5.19 Linux deliberately slows a program each time it takes a split lock, and some games do (first reported for God of War under Proton). The kernel added this switch in version 6.2 for exactly that. No effect on games that don't.",
        "Phoronix, Linux splitlock detector hurts gaming (2022); LWN, split-lock misery",
    ),
    e(
        "linux.vm.swappiness",
        Unproven,
        "Changes when the kernel moves memory to swap, not how fast a game renders. It only helps when RAM is nearly full.",
        "Linux kernel documentation, vm.swappiness",
    ),
    e(
        "gpu.nvidia.power-max.",
        Situational,
        "Raises the card's power limit to its maximum. It only helps when the card is held back by that limit under load, and then by a few percent. Throttle status on Overclock Suite shows whether it is.",
        "NVIDIA NVML power-limit documentation",
    ),
];

/// The evidence entry for a tweak id.
pub fn of(id: &str) -> Option<&'static Evidence> {
    EVIDENCE.iter().find(|e| e.id == id || (e.id.ends_with('.') && id.starts_with(e.id)))
}

/// Whether "Boost everything" may turn this tweak on. A tweak with no entry
/// is left out: nothing joins the bundle unchecked.
pub fn in_bundle(id: &str) -> bool {
    of(id).is_some_and(|e| e.level.in_bundle())
}

/// Things people recommend for more FPS that GridLock deliberately does not
/// offer, and why. Shown on the Game FPS Boost page.
pub struct NotShipped {
    pub name: &'static str,
    pub why: &'static str,
    /// `None` = applies to both systems.
    pub windows: Option<bool>,
}

pub const NOT_SHIPPED: &[NotShipped] = &[
    NotShipped {
        name: "Setting every service to Manual",
        why: "Stopped services use no processor time, so there is nothing to win, and Windows features break in ways that are hard to trace back.",
        windows: Some(true),
    },
    NotShipped {
        name: "Timer resolution tools",
        why: "Since Windows 10 version 2004 a timer request only affects the program that made it. Games already request what they need.",
        windows: Some(true),
    },
    NotShipped {
        name: "Turning off CPU security mitigations",
        why: "Phoronix measured almost no difference on Intel Raptor Lake, and Ryzen 7000 was often slower with them off. It also removes protection against Spectre-class attacks, which a security tool does not trade away.",
        windows: None,
    },
    NotShipped {
        name: "NTSYNC as an FPS tweak",
        why: "Proton 11 uses it by itself when the kernel offers it. Against fsync, which Proton already used, user tests show no consistent FPS difference in either direction.",
        windows: Some(false),
    },
    NotShipped {
        name: "Memory and scheduler sysctl lists",
        why: "Lists that change compaction, watermarks or scheduler tunables circulate without before/after measurements. Nothing joins this page without one.",
        windows: Some(false),
    },
    NotShipped {
        name: "Transparent huge pages set to always",
        why: "One blog measured 8% in one game; there is no frame-time test under Proton, and the related defrag setting is known to cause pauses. Not enough to recommend.",
        windows: Some(false),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fps_row_on_both_systems_has_an_entry() {
        // Windows: every registry row placed on the FPS page, plus the plan.
        let mut ids: Vec<String> = crate::wincat::REG_TWEAKS
            .iter()
            .filter(|s| s.places.iter().any(|(p, _)| *p == "fps"))
            .map(|s| format!("win.{}", s.id))
            .collect();
        ids.push("win.power.high-performance".into());
        // Linux: the catalog rows placed there.
        #[cfg(target_os = "linux")]
        {
            let t = tempfile::tempdir().unwrap();
            for tw in crate::linux::tweaks::catalog(t.path()) {
                if tw.meta().places.iter().any(|(p, _)| p == "fps") {
                    ids.push(tw.meta().id.clone());
                }
            }
        }
        for id in &ids {
            assert!(of(id).is_some(), "{id} is on the FPS page without an evidence entry");
        }
        assert!(ids.len() >= 15);
    }

    #[test]
    fn entries_are_unique_and_complete() {
        for (i, a) in EVIDENCE.iter().enumerate() {
            assert!(!a.finding.is_empty() && !a.source.is_empty(), "{}", a.id);
            assert!(EVIDENCE[i + 1..].iter().all(|b| b.id != a.id), "{} twice", a.id);
        }
        assert!(of("gpu.nvidia.power-max.gpu1234").is_some());
        assert!(of("win.nothing").is_none());
        assert!(!in_bundle("win.nothing"), "unchecked tweaks never join the bundle");
        assert!(in_bundle("win.gamemode") && !in_bundle("win.fps-prisep"));
    }
}
