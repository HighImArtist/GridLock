//! Game Profiles: settings bound to one game instead of the whole PC.
//!
//! Linux: the games Steam and Heroic have installed, and four per-game
//! options written into the launcher's own configuration (Steam launch
//! options, Heroic's per-game file). Windows: per-program settings live in
//! the registry and are handled by [`crate::winprofile`].
//!
//! Rules for writing a launcher's file:
//! * only while that launcher is closed (it rewrites the file from memory);
//! * one value is changed, and the result is parsed again to prove that;
//! * the file as it was before GridLock's first change is kept next to it
//!   with the ending `.gridlock-bak`;
//! * launch options that are a shell script are never edited.

pub mod launch;
pub mod vdf;

#[cfg(target_os = "linux")]
pub mod heroic;
#[cfg(target_os = "linux")]
pub mod steam;

use crate::evidence::Level;

/// One per-game option and what is known about it.
pub struct OptionInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub level: Level,
    /// The tag on the row; says what kind of gain this is.
    pub tag: &'static str,
    pub finding: &'static str,
    pub source: &'static str,
}

pub const OPTIONS: &[OptionInfo] = &[
    OptionInfo {
        id: "gamemode",
        label: "GameMode",
        desc: "Sets the processor to full speed and raises the game's priority while this game runs, then puts everything back.",
        level: Level::Situational,
        tag: "helps in some cases",
        finding: "Phoronix traced GameMode's gains to the processor's performance setting: several percent in games limited by the processor, nothing when the graphics card is the limit or that setting was already on.",
        source: "Phoronix, GameMode and P-State powersave vs performance (2018)",
    },
    OptionInfo {
        id: "mangohud",
        label: "MangoHud overlay",
        desc: "Shows FPS, frame times and temperatures on top of the game.",
        level: Level::Unproven,
        tag: "measuring tool",
        finding: "It does not make a game faster. It is here so you can see for yourself what another change did.",
        source: "MangoHud project",
    },
    OptionInfo {
        id: "smooth-motion",
        label: "NVIDIA Smooth Motion",
        desc: "The driver adds one generated frame between every two real ones.",
        level: Level::Situational,
        tag: "generated frames",
        finding: "The FPS counter goes up and motion looks smoother, but the game itself does not run faster and input delay does not get shorter. GeForce RTX 40 series and newer, Vulkan games (Proton games count).",
        source: "NVIDIA Linux driver README, NVIDIA Smooth Motion",
    },
    OptionInfo {
        id: "gl-threaded",
        label: "Threaded OpenGL",
        desc: "Moves the driver's OpenGL work to a second processor thread.",
        level: Level::Situational,
        tag: "helps in some cases",
        finding: "NVIDIA documents that this helps OpenGL games limited by the processor and can slow down others, which is why it is off by default. It does nothing for Vulkan or Proton games.",
        source: "NVIDIA Linux driver README, Threaded Optimizations",
    },
];

pub fn option(id: &str) -> Option<&'static OptionInfo> {
    OPTIONS.iter().find(|o| o.id == id)
}

/// The words each option puts in Steam launch options (and, for the two
/// settings, in Heroic's environment list).
pub fn word(id: &str) -> Option<launch::Word> {
    Some(match id {
        "gamemode" => launch::Word::Wrapper("gamemoderun"),
        "mangohud" => launch::Word::Wrapper("mangohud"),
        "smooth-motion" => launch::Word::Env("NVPRESENT_ENABLE_SMOOTH_MOTION", "1"),
        "gl-threaded" => launch::Word::Env("__GL_THREADED_OPTIMIZATIONS", "1"),
        _ => return None,
    })
}

#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::Platform;
    use gridlock_core::protocol::Response;
    use serde::Serialize;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// How a launcher is installed; decides where its tools come from.
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Packaging {
        Native,
        Snap,
        Flatpak,
    }

    impl Packaging {
        pub fn label(self) -> &'static str {
            match self {
                Packaging::Native => "",
                Packaging::Snap => " (snap)",
                Packaging::Flatpak => " (Flatpak)",
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Store {
        Steam,
        Heroic,
    }

    #[derive(Serialize, Debug, Clone)]
    pub struct OptState {
        pub id: &'static str,
        pub on: bool,
        /// Why this option can't be switched on for this game, if it can't.
        pub blocked: Option<String>,
        /// Steam: the launch options this switch would produce, to copy
        /// into Steam by hand while Steam is open.
        pub preview: Option<String>,
    }

    #[derive(Serialize, Debug, Clone)]
    pub struct Game {
        pub key: String,
        pub title: String,
        pub launcher: String,
        /// What starts the game: a Proton or Wine build, or "Linux version".
        pub runner: String,
        /// Steam: the launch options as they are now.
        pub launch: Option<String>,
        /// Why nothing can be changed right now, if so.
        pub locked: Option<String>,
        pub options: Vec<OptState>,
    }

    #[derive(Serialize, Debug, Clone)]
    pub struct LauncherInfo {
        pub name: String,
        pub path: String,
        pub running: bool,
        pub games: usize,
        pub note: Option<String>,
    }

    #[derive(Serialize, Debug, Default)]
    pub struct Report {
        pub launchers: Vec<LauncherInfo>,
        pub games: Vec<Game>,
    }

    /// What this PC has, read once per report.
    pub struct Facts {
        pub host_gamemode: bool,
        pub host_mangohud: bool,
        pub flatpak_mangohud: bool,
        pub snap_gamemode: bool,
        pub snap_mangohud: bool,
        pub nvidia: bool,
        /// A GeForce RTX 40 series or newer card is present.
        pub rtx40: bool,
        /// GameMode's group, when it has one and this account is not in it.
        pub gamemode_missing_group: Option<String>,
    }

    /// The account name used in simulation.
    pub const SIM_USER: &str = "player";

    /// A user or group name that is safe to pass to a tool as one argument.
    pub fn valid_name(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 32
            && !s.starts_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    }

    /// The group GameMode's polkit rule asks for. GameMode 1.8 and newer only
    /// lets members of a group change the CPU governor; older versions have
    /// no such rule and return `None`.
    pub fn gamemode_group(root: &Path) -> Option<String> {
        ["usr/share/polkit-1/rules.d/gamemode.rules", "etc/polkit-1/rules.d/gamemode.rules"].iter().find_map(|rel| {
            let rules = read_small(&root.join(rel), 64 * 1024)?;
            let rest = &rules[rules.find("isInGroup(\"")? + 11..];
            let name = &rest[..rest.find('"')?];
            valid_name(name).then(|| name.to_string())
        })
    }

    /// The members listed for `group` in the group file; `None` when the
    /// group does not exist.
    pub fn group_members(root: &Path, group: &str) -> Option<Vec<String>> {
        let text = read_small(&root.join("etc/group"), 1024 * 1024)?;
        text.lines().find_map(|l| {
            let mut f = l.split(':');
            (f.next()? == group).then(|| f.nth(2).unwrap_or("").split(',').filter(|m| !m.is_empty()).map(str::to_string).collect())
        })
    }

    /// The account name of `uid` in the passwd file.
    pub fn user_name(root: &Path, uid: u32) -> Option<String> {
        let text = read_small(&root.join("etc/passwd"), 1024 * 1024)?;
        text.lines().find_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            (f.nth(1)?.parse::<u32>().ok()? == uid && valid_name(name)).then(|| name.to_string())
        })
    }

    /// The account GridLock runs for.
    fn account(p: &Platform) -> Option<String> {
        if p.is_simulated() {
            return Some(SIM_USER.into());
        }
        use std::os::unix::fs::MetadataExt;
        let uid = fs::metadata("/proc/self").ok()?.uid();
        user_name(p.root(), uid).or_else(|| std::env::var("USER").ok().filter(|u| valid_name(u)))
    }

    /// GameMode's group when this account still has to join it.
    fn missing_group(p: &Platform) -> Option<String> {
        let group = gamemode_group(p.root())?;
        let user = account(p)?;
        let member = group_members(p.root(), &group).is_some_and(|m| m.contains(&user));
        (!member).then_some(group)
    }

    /// The home folder: the real one, or `<root>/home` in simulation.
    pub fn home(p: &Platform) -> Option<PathBuf> {
        if p.is_simulated() {
            return Some(p.root().join("home"));
        }
        std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute())
    }

    /// Running programs with exactly this name. (Proton starts a `steam.exe`
    /// for every game, so a prefix match would see Steam where there is none.)
    pub fn is_running(root: &Path, names: &[&str]) -> bool {
        let Ok(rd) = fs::read_dir(root.join("proc")) else { return false };
        rd.filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
            .filter_map(|e| fs::read_to_string(e.path().join("comm")).ok())
            .any(|c| names.contains(&c.trim()))
    }

    /// `GeForce RTX 5060 Ti` → 50. `None` for anything that is not an RTX card.
    pub fn rtx_series(name: &str) -> Option<u32> {
        let rest = &name[name.find("RTX")? + 3..];
        let digits: String = rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
        (digits.len() == 4).then(|| digits[..2].parse().ok()).flatten()
    }

    pub fn facts(p: &Platform) -> Facts {
        let root = p.root();
        let has = |rel: &str| root.join(rel).exists();
        let gpus = p.gpus();
        let nvidia = gpus.iter().any(|g| g.vendor == gridlock_gpu::Vendor::Nvidia);
        let layer = "org.freedesktop.Platform.VulkanLayer.MangoHud";
        let user_layer = home(p).is_some_and(|h| h.join(".local/share/flatpak/runtime").join(layer).exists());
        let host_gamemode = has("usr/bin/gamemoded") || has("usr/games/gamemoded");
        Facts {
            host_gamemode,
            gamemode_missing_group: if host_gamemode { missing_group(p) } else { None },
            host_mangohud: has("usr/bin/mangohud"),
            flatpak_mangohud: user_layer || has(&format!("var/lib/flatpak/runtime/{layer}")),
            snap_gamemode: has("snap/steam/current/usr/bin/gamemoderun"),
            snap_mangohud: has("snap/steam/current/usr/bin/mangohud"),
            nvidia,
            rtx40: gpus.iter().any(|g| g.vendor == gridlock_gpu::Vendor::Nvidia && rtx_series(&g.name).is_some_and(|s| s >= 40)),
        }
    }

    /// Why `opt` can't be switched on for a game of this launcher.
    pub fn blocked(opt: &str, store: Store, pack: Packaging, proton: bool, f: &Facts) -> Option<String> {
        match opt {
            "gamemode" => match (store, pack) {
                (Store::Steam, Packaging::Snap) if f.snap_gamemode => None,
                (Store::Steam, Packaging::Snap) => Some("This Steam snap has no GameMode inside it.".into()),
                _ if f.host_gamemode => None,
                _ => Some("GameMode is not installed on this PC. Install it at the top of this page.".into()),
            },
            "mangohud" => match pack {
                Packaging::Snap if f.snap_mangohud => None,
                Packaging::Snap => Some("This Steam snap has no MangoHud inside it.".into()),
                Packaging::Flatpak if f.flatpak_mangohud => None,
                Packaging::Flatpak => Some(
                    "Flatpak apps need the MangoHud add-on. In a terminal: flatpak install flathub org.freedesktop.Platform.VulkanLayer.MangoHud".into(),
                ),
                Packaging::Native if f.host_mangohud => None,
                Packaging::Native => Some("MangoHud is not installed on this PC. Install it at the top of this page.".into()),
            },
            "smooth-motion" if f.rtx40 => None,
            "smooth-motion" => Some("Needs a GeForce RTX 40 series or newer card.".into()),
            "gl-threaded" if !f.nvidia => Some("This is a setting of the NVIDIA driver.".into()),
            "gl-threaded" if proton => Some("This game runs through Proton, which draws with Vulkan. The setting only affects OpenGL games.".into()),
            "gl-threaded" => None,
            _ => Some("Unknown option.".into()),
        }
    }

    /// Everything the Game Profiles page shows.
    pub fn report(p: &Platform) -> Report {
        let Some(home) = home(p) else { return Report::default() };
        let f = facts(p);
        let mut r = Report::default();
        steam::collect(p, &home, &f, &mut r);
        heroic::collect(p, &home, &f, &mut r);
        r.games.sort_by_key(|a| a.title.to_lowercase());
        r
    }

    /// Switch one option for one game. `key` must be a game from [`report`].
    pub fn set_option(p: &Platform, key: &str, opt: &str, on: bool) -> Response {
        let Some(info) = option(opt) else { return Response::err("Unknown option.") };
        let Some(home) = home(p) else { return Response::err("No home folder.") };
        let f = facts(p);
        let res = match key.split_once('|') {
            Some(("steam", rest)) => steam::set(p, &home, &f, rest, opt, on),
            Some(("heroic", rest)) => heroic::set(p, &home, &f, rest, opt, on),
            _ => Err("Unknown game.".into()),
        };
        match res {
            Ok(title) => Response::ok(format!("{} {} for {title}", info.label, if on { "on" } else { "off" }), serde_json::Value::Null),
            Err(e) => Response::err(e),
        }
    }

    /// Proton and Wine builds found in the launchers' own folders.
    fn proton_builds(home: &Path) -> Vec<String> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        for r in steam::roots(home) {
            dirs.push(r.path.join("compatibilitytools.d"));
            dirs.push(r.path.join("steamapps/common"));
        }
        for r in heroic::roots(home) {
            dirs.push(r.path.join("tools/proton"));
            dirs.push(r.path.join("tools/wine"));
        }
        let mut out: Vec<String> = dirs
            .iter()
            .filter_map(|d| fs::read_dir(d).ok())
            .flat_map(|rd| rd.filter_map(|e| e.ok()))
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| {
                let l = n.to_lowercase();
                l.contains("proton") || l.starts_with("wine") || l.starts_with("ge-")
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The gaming status lines (Dashboard and Game Profiles).
    pub fn readiness(p: &Platform) -> Vec<crate::Check> {
        use crate::{Check, CheckState};
        let f = facts(p);
        let home = home(p);
        let steam = home.as_deref().map(steam::roots).unwrap_or_default();
        let heroic = home.as_deref().map(heroic::roots).unwrap_or_default();
        let snap = steam.iter().any(|r| r.pack == Packaging::Snap);
        let flatpak = steam.iter().any(|r| r.pack == Packaging::Flatpak) || heroic.iter().any(|r| r.pack == Packaging::Flatpak);
        let mut out = Vec::new();

        // Heroic games that ask for GameMode.
        let wants: usize =
            heroic.iter().map(|r| heroic::apps(&r.path).iter().filter(|a| heroic::is_on(&a.settings, "gamemode")).count()).sum();
        out.push(match (f.host_gamemode, wants, snap && f.snap_gamemode) {
            (true, ..) => match &f.gamemode_missing_group {
                Some(g) => Check::new(
                    "Feral GameMode",
                    CheckState::Warn,
                    &format!(
                        "installed, but your account is not in the group {g}: GameMode starts, but is not allowed to set the processor to full speed. Add your account on Game Profiles"
                    ),
                ),
                None => Check::new("Feral GameMode", CheckState::Pass, "installed; switch it on per game on Game Profiles"),
            },
            (false, n, _) if n > 0 => Check::new(
                "Feral GameMode",
                CheckState::Warn,
                &format!(
                    "not installed, but Heroic has \"Use GameMode\" on for {n} game{}: that switch does nothing until GameMode is installed (package: gamemode)",
                    if n == 1 { "" } else { "s" }
                ),
            ),
            (false, _, true) => Check::new(
                "Feral GameMode",
                CheckState::Warn,
                "not installed on this PC; the Steam snap has its own copy for Steam games, other launchers need the package gamemode",
            ),
            (false, ..) => Check::new(
                "Feral GameMode",
                CheckState::Warn,
                "not installed: it sets the processor to full speed while a game runs (package: gamemode)",
            ),
        });

        let mut hud = Vec::new();
        if f.host_mangohud {
            hud.push("installed on this PC");
        }
        if snap && f.snap_mangohud {
            hud.push("inside the Steam snap");
        }
        if f.flatpak_mangohud {
            hud.push("Flatpak add-on installed");
        }
        out.push(if hud.is_empty() {
            Check::new(
                "MangoHud",
                CheckState::Warn,
                "not installed: the overlay that shows FPS and frame times in a game (package: mangohud)",
            )
        } else if flatpak && !f.flatpak_mangohud {
            Check::new(
                "MangoHud",
                CheckState::Warn,
                &format!("{}; Flatpak launchers need their own add-on (org.freedesktop.Platform.VulkanLayer.MangoHud)", hud.join(", ")),
            )
        } else {
            Check::new("MangoHud", CheckState::Pass, &hud.join(", "))
        });

        if snap {
            out.push(Check::new(
                "Steam package",
                CheckState::Warn,
                "Steam is installed as a snap. Valve does not support the snap and asks Ubuntu users to use its own .deb package from store.steampowered.com; Valve's developers report game problems that only happen in the snap",
            ));
        } else if !steam.is_empty() {
            let kind = if steam.iter().any(|r| r.pack == Packaging::Flatpak) { "Flatpak" } else { "Valve's own package" };
            out.push(Check::new("Steam package", CheckState::Pass, kind));
        }

        if p.root().join("dev/ntsync").exists() {
            out.push(Check::new("NTSYNC", CheckState::Pass, "offered by the kernel; Proton 11 and newer use it by themselves"));
        } else if !steam.is_empty() || !heroic.is_empty() {
            out.push(Check::new(
                "NTSYNC",
                CheckState::Pass,
                "not loaded, nothing to do: Proton uses fsync instead, and tests show no consistent FPS difference between the two",
            ));
        }

        let builds = home.as_deref().map(proton_builds).unwrap_or_default();
        if !builds.is_empty() {
            let more = builds.len().saturating_sub(6);
            let mut text = builds.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            if more > 0 {
                text.push_str(&format!(" and {more} more"));
            }
            out.push(Check::new("Proton builds", CheckState::Pass, &text));
        }
        out
    }

    /// Replace `path` with `text`: the first time, the original is copied to
    /// `<name>.gridlock-bak`; the new text goes to a temporary file in the
    /// same folder and is renamed over the old one.
    pub fn replace_file(path: &Path, text: &str) -> Result<(), String> {
        let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        let name = path.file_name().and_then(|n| n.to_str()).ok_or("bad file name")?;
        let dir = path.parent().ok_or("bad path")?;
        let bak = dir.join(format!("{name}.gridlock-bak"));
        if !bak.exists() {
            fs::copy(path, &bak).map_err(|e| format!("couldn't keep a copy of the original: {e}"))?;
        }
        let tmp = dir.join(format!(".{name}.gridlock-new"));
        fs::write(&tmp, text).map_err(|e| format!("couldn't write: {e}"))?;
        let done = fs::set_permissions(&tmp, meta.permissions()).and_then(|_| fs::rename(&tmp, path));
        if let Err(e) = done {
            let _ = fs::remove_file(&tmp);
            return Err(format!("couldn't replace {}: {e}", path.display()));
        }
        Ok(())
    }

    /// Read a configuration file of sane size.
    pub fn read_small(path: &Path, max: u64) -> Option<String> {
        let m = fs::metadata(path).ok()?;
        (m.is_file() && m.len() <= max).then(|| fs::read_to_string(path).ok()).flatten()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn rtx_series_from_names() {
            assert_eq!(rtx_series("NVIDIA GeForce RTX 5060 Ti"), Some(50));
            assert_eq!(rtx_series("GeForce RTX 4090"), Some(40));
            assert_eq!(rtx_series("GeForce RTX 3080"), Some(30));
            assert_eq!(rtx_series("GeForce GTX 1080"), None);
            assert_eq!(rtx_series("RTX A6000"), None);
            assert_eq!(rtx_series("Radeon RX 7800 XT"), None);
        }

        /// GameMode 1.8's rule, as Ubuntu 26.04 ships it.
        const RULE: &str = r#"polkit.addRule(function (action, subject) {
    if ((action.id == "com.feralinteractive.GameMode.governor-helper" ||
         action.id == "com.feralinteractive.GameMode.procsys-helper") &&
        subject.isInGroup("gamemode"))
    {
        return polkit.Result.YES;
    }
});
"#;

        #[test]
        fn gamemode_group_and_membership_are_read_from_the_system_files() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path();
            let w = |rel: &str, text: &str| {
                let f = root.join(rel);
                fs::create_dir_all(f.parent().unwrap()).unwrap();
                fs::write(f, text).unwrap();
            };
            // Older GameMode: no rule, no group to join.
            assert!(gamemode_group(root).is_none());
            w("usr/share/polkit-1/rules.d/gamemode.rules", RULE);
            assert_eq!(gamemode_group(root).as_deref(), Some("gamemode"));
            assert!(group_members(root, "gamemode").is_none(), "no group file yet");
            w("etc/group", "root:x:0:\nsudo:x:27:player,other\ngamemode:x:973:\n");
            assert_eq!(group_members(root, "gamemode"), Some(vec![]));
            assert_eq!(group_members(root, "sudo"), Some(vec!["player".to_string(), "other".to_string()]));
            assert!(group_members(root, "game").is_none(), "a name is matched whole");
            w(
                "etc/passwd",
                "root:x:0:0:root:/root:/bin/bash\nplayer:x:1000:1000:Player,,,:/home/player:/bin/bash\n-rf:x:1001:1001::/:/bin/sh\n",
            );
            assert_eq!(user_name(root, 1000).as_deref(), Some("player"));
            assert!(user_name(root, 1001).is_none(), "a name that could be read as an option is refused");
            assert!(user_name(root, 4242).is_none());
            // A rule naming something that is not a plain group name is ignored.
            w("usr/share/polkit-1/rules.d/gamemode.rules", "subject.isInGroup(\"a b; rm\")");
            assert!(gamemode_group(root).is_none());
            assert!(valid_name("quin") && valid_name("game.mode_1") && !valid_name("") && !valid_name("-x") && !valid_name("a/b"));
        }

        #[test]
        fn gamemode_without_group_membership_is_a_warning_not_a_pass() {
            use crate::CheckState;
            let t = tempfile::tempdir().unwrap();
            let root = t.path();
            let w = |rel: &str, text: &str| {
                let f = root.join(rel);
                fs::create_dir_all(f.parent().unwrap()).unwrap();
                fs::write(f, text).unwrap();
            };
            let p = Platform::simulated(root.to_path_buf());
            let gamemode = |p: &Platform| readiness(p).into_iter().find(|c| c.name == "Feral GameMode").unwrap();
            w("usr/bin/gamemoded", "");
            // No rule: installed is enough.
            assert!(facts(&p).gamemode_missing_group.is_none());
            assert_eq!(gamemode(&p).state, CheckState::Pass);
            // Rule, but the group was never created (what apt left on Ubuntu 26.04).
            w("usr/share/polkit-1/rules.d/gamemode.rules", RULE);
            assert_eq!(facts(&p).gamemode_missing_group.as_deref(), Some("gamemode"));
            let c = gamemode(&p);
            assert_eq!(c.state, CheckState::Warn);
            assert!(c.detail.contains("not in the group gamemode"), "{}", c.detail);
            // Group exists, account not in it.
            w("etc/group", "gamemode:x:973:someone\n");
            assert_eq!(gamemode(&p).state, CheckState::Warn);
            // Member: pass.
            w("etc/group", &format!("gamemode:x:973:someone,{SIM_USER}\n"));
            assert!(facts(&p).gamemode_missing_group.is_none());
            assert_eq!(gamemode(&p).state, CheckState::Pass);
            // Not installed: the group is not looked at.
            fs::remove_file(root.join("usr/bin/gamemoded")).unwrap();
            fs::write(root.join("etc/group"), "").unwrap();
            assert!(facts(&p).gamemode_missing_group.is_none());
        }

        #[test]
        fn every_option_has_words_and_text() {
            for o in OPTIONS {
                assert!(word(o.id).is_some(), "{}", o.id);
                assert!(!o.finding.is_empty() && !o.source.is_empty() && !o.tag.is_empty());
            }
            assert!(option("nope").is_none() && word("nope").is_none());
        }

        #[test]
        fn blocked_reasons_follow_the_packaging() {
            let none = Facts {
                host_gamemode: false,
                host_mangohud: false,
                flatpak_mangohud: false,
                snap_gamemode: true,
                snap_mangohud: true,
                nvidia: true,
                rtx40: false,
                gamemode_missing_group: None,
            };
            // The Steam snap brings its own tools; nothing else does.
            assert!(blocked("gamemode", Store::Steam, Packaging::Snap, true, &none).is_none());
            assert!(blocked("mangohud", Store::Steam, Packaging::Snap, true, &none).is_none());
            assert!(blocked("gamemode", Store::Heroic, Packaging::Flatpak, true, &none).is_some());
            assert!(blocked("gamemode", Store::Steam, Packaging::Native, true, &none).is_some());
            assert!(blocked("mangohud", Store::Heroic, Packaging::Flatpak, true, &none).unwrap().contains("VulkanLayer.MangoHud"));
            assert!(blocked("smooth-motion", Store::Steam, Packaging::Snap, true, &none).is_some());
            assert!(blocked("gl-threaded", Store::Steam, Packaging::Snap, true, &none).unwrap().contains("Proton"));
            assert!(blocked("gl-threaded", Store::Steam, Packaging::Snap, false, &none).is_none());
            let all = Facts {
                host_gamemode: true,
                host_mangohud: true,
                flatpak_mangohud: true,
                snap_gamemode: false,
                snap_mangohud: false,
                nvidia: false,
                rtx40: true,
                gamemode_missing_group: None,
            };
            assert!(blocked("gamemode", Store::Heroic, Packaging::Flatpak, true, &all).is_none());
            assert!(blocked("gamemode", Store::Steam, Packaging::Snap, true, &all).is_some());
            assert!(blocked("smooth-motion", Store::Heroic, Packaging::Native, true, &all).is_none());
            assert!(blocked("gl-threaded", Store::Steam, Packaging::Native, false, &all).is_some());
        }

        #[test]
        fn replace_keeps_the_first_original() {
            let t = tempfile::tempdir().unwrap();
            let f = t.path().join("a.vdf");
            fs::write(&f, "one").unwrap();
            replace_file(&f, "two").unwrap();
            replace_file(&f, "three").unwrap();
            assert_eq!(fs::read_to_string(&f).unwrap(), "three");
            assert_eq!(fs::read_to_string(t.path().join("a.vdf.gridlock-bak")).unwrap(), "one");
            assert!(!t.path().join(".a.vdf.gridlock-new").exists());
            // A link is never written through.
            std::os::unix::fs::symlink(&f, t.path().join("l.vdf")).unwrap();
            assert!(replace_file(&t.path().join("l.vdf"), "x").is_err());
            assert_eq!(fs::read_to_string(&f).unwrap(), "three");
        }
    }
}
