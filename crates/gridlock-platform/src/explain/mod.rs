//! The longer explanation behind every switch, lever, action and setting:
//! what it is in everyday words, who it helps and what to keep in mind. The
//! interface shows it when a row's text is clicked.
//!
//! Written for someone who has never heard of a registry or a kernel: no
//! term is used without saying what it is.

mod actions;
mod linux;
mod windows;

pub struct Explain {
    /// The id it belongs to, or an id prefix ending in `.` for things that
    /// exist once per device or per game.
    pub id: &'static str,
    /// What it is and what happens, without jargon.
    pub what: &'static str,
    /// Who or what it helps.
    pub good: &'static str,
    /// What you give up or what can go wrong. Empty when there is nothing.
    pub watch: &'static str,
}

const fn x(id: &'static str, what: &'static str, good: &'static str, watch: &'static str) -> Explain {
    Explain { id, what, good, watch }
}

/// Every explanation.
pub fn all() -> impl Iterator<Item = &'static Explain> {
    linux::LINUX.iter().chain(linux::SETTINGS).chain(windows::WINDOWS).chain(actions::ACTIONS)
}

/// The explanation for an id: an exact entry, else the longest prefix entry.
pub fn of(id: &str) -> Option<&'static Explain> {
    all().find(|e| e.id == id).or_else(|| all().filter(|e| e.id.ends_with('.') && id.starts_with(e.id)).max_by_key(|e| e.id.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_unique_complete_and_readable() {
        let list: Vec<&Explain> = all().collect();
        assert!(list.len() > 190, "{} explanations", list.len());
        for (i, e) in list.iter().enumerate() {
            assert!(list[i + 1..].iter().all(|o| o.id != e.id), "{} twice", e.id);
            assert!(e.what.len() >= 40, "{}: the explanation is too short to explain anything", e.id);
            assert!(!e.good.is_empty(), "{}: who is it for?", e.id);
            for text in [e.what, e.good, e.watch] {
                assert!(text.is_empty() || text.ends_with('.') || text.ends_with('?'), "{}: {text:?} is not a full sentence", e.id);
                assert!(text.len() <= 620, "{}: too long to read in a row ({} characters)", e.id, text.len());
                assert!(!text.contains("  ") && !text.contains('\n'), "{}: stray whitespace", e.id);
            }
        }
    }

    #[test]
    fn every_action_on_both_systems_has_one() {
        for a in crate::actions::ACTIONS {
            assert!(of(a.id).is_some(), "the action {} ({}) has no explanation", a.id, a.label);
        }
    }

    #[test]
    fn every_windows_registry_switch_has_one() {
        let mut n = 0;
        for s in crate::wincat::reg_specs() {
            n += 1;
            assert!(of(&format!("win.{}", s.id)).is_some(), "the switch win.{} ({}) has no explanation", s.id, s.name);
        }
        assert!(n >= 78);
    }

    #[test]
    fn every_switch_and_lever_this_system_can_offer_has_one() {
        let t = tempfile::tempdir().unwrap();
        let p = crate::Platform::simulated(t.path().to_path_buf());
        let gpus = p.gpus();
        let mut ids: Vec<String> = p.catalog(&gpus).iter().map(|t| t.meta().id.clone()).collect();
        ids.extend(p.levers(&gpus).iter().map(|l| l.meta().id.clone()));
        // Seen on real machines: things that depend on hardware or on a game.
        ids.extend(
            [
                "linux.power.profile-performance",
                "linux.cpu.governor-performance",
                "linux.cpu.epp-performance",
                "linux.amd.x3d-cache",
                "linux.io.scheduler",
                "linux.net.bbr",
                "linux.fw.inbound-deny",
                "linux.kde.baloo-off",
                "linux.kde.animations-instant",
                "linux.kde.blur-off",
                "linux.kde.splash-off",
                "linux.latency.wifi-power",
                "linux.latency.cake",
                "linux.cpu.tune",
                "linux.irq.145",
                "gpu.nvidia.power-max.gpu393b1452a33f8",
                "gpu.nvidia.fan.gpu393b1452a33f8",
                "gpu.nvidia.oc.gpu393b1452a33f8",
                "gpu.amd.perf-high.card0",
                "gpu.amd.profile-3d.card0",
                "gpu.amd.power-max.card0",
                "win.power.high-performance",
                "win.power.ultimate",
                "win.cpu.core-parking-off",
                "win.cpu.tune",
                "win.amd.ulps-off",
                "win.sec.smb1-server-off",
                "win.sec.rdp-off",
                "win.latency.wifi-power",
                "win.latency.autotune-cap",
                "win.latency.do-cap",
                "win.msi.222a81ede5c06e7d",
                "win.fso.00000000deadbeef",
                "win.gpu-pref.00000000deadbeef",
                "linux.gaming.install.gamemode",
                "linux.gaming.install.mangohud",
                "gameprofile.fso",
                "gameprofile.gpu",
            ]
            .map(String::from),
        );
        for id in &ids {
            // The NVIDIA driver settings are explained per setting (`nv.<name>`).
            if id.starts_with("linux.nvprofile.") || id.starts_with("win.nvcpl.") {
                continue;
            }
            assert!(of(id).is_some(), "{id} has no explanation");
        }
    }

    #[test]
    fn every_driver_setting_and_game_option_has_one() {
        for s in crate::nvcpl::DRS.iter().chain(crate::nvcpl::PROFILE) {
            assert!(of(&format!("nv.{}", s.slug)).is_some(), "the NVIDIA setting {} ({}) has no explanation", s.slug, s.name);
        }
        for o in crate::games::OPTIONS {
            assert!(of(&format!("game.{}", o.id)).is_some(), "the game option {} has no explanation", o.id);
        }
        for (id, ..) in crate::winprofile::SETTINGS {
            assert!(of(&format!("gameprofile.{id}")).is_some(), "the game setting {id} has no explanation");
        }
    }

    #[test]
    fn a_device_id_finds_its_kind_and_unknown_ids_find_nothing() {
        assert_eq!(of("linux.irq.17").unwrap().id, "linux.irq.");
        assert_eq!(of("linux.gaming.install").unwrap().id, "linux.gaming.install");
        assert_eq!(of("linux.gaming.install.gamemode").unwrap().id, "linux.gaming.install.gamemode");
        assert!(of("win.nothing").is_none() && of("").is_none());
    }
}
