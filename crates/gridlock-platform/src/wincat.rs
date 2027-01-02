//! The Windows tweak catalog and read-only checks, as data.
//!
//! Compiled on every OS on purpose: the catalog, the registry policy and the
//! posture rules are unit-tested on Linux against [`crate::winsim::SimWinIo`],
//! so only the thin registry / power API layer in `windows/` is Windows-only.
//!
//! Ported from the legacy React panels (SystemTweaks, FpsBoost,
//! NvidiaOptimizer, RegistryEditor). Two deliberate changes from the legacy
//! app:
//! * **Off restores what was there**, not a hard-coded "off" value: the engine
//!   snapshots the original (including "value did not exist" → delete).
//! * **Privilege follows the hive.** `HKCU` changes run in the UI process as
//!   the signed-in user; only `HKLM` changes go through the elevated helper.
//!   (An elevated helper started with another admin's credentials would
//!   otherwise write that admin's `HKCU`.)

use crate::{Check, CheckState};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};

pub const MMPROF: &str = "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile";
pub const GAMES_TASK: &str = "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile\\Tasks\\Games";
pub const DX_PREFS: &str = "HKCU\\Software\\Microsoft\\DirectX\\UserGpuPreferences";
pub const DX_GLOBAL: &str = "DirectXUserGlobalSettings";

const DESKTOP: &str = "HKCU\\Control Panel\\Desktop";
const PREF_MASK: &str = "UserPreferencesMask";
const REG_BINARY: u32 = 3;
/// `(byte, bits)` of `UserPreferencesMask`: menu, combo box and list
/// animations; selection and tooltip fades; animations inside windows.
const ANIMATION_BITS: &[(usize, u8)] = &[(0, 0x0E), (1, 0x0C), (4, 0x02)];

/// Well-known power scheme GUIDs (`powercfg /l`).
pub const SCHEME_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const SCHEME_HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// A power scheme GUID in canonical lowercase 8-4-4-4-12 form.
pub fn valid_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn reg(key: &str, name: &str) -> Target {
    Target::Registry { key: key.into(), name: name.into() }
}

#[derive(Clone)]
enum Kind {
    /// Fixed registry values.
    Values(Vec<(&'static str, &'static str, Value)>),
    /// `DirectXUserGlobalSettings`: a `k=v;` list shared with other settings
    /// (Auto HDR…). Only GridLock's two keys are changed; the rest is kept.
    DxWindowed,
    /// Fixed values plus the animation bits of `UserPreferencesMask`, a binary
    /// value that also holds unrelated settings: only those bits are cleared.
    Animations(Vec<(&'static str, &'static str, Value)>),
    /// Switch the active power scheme to High performance, when it exists.
    HighPerformance { available: Vec<String> },
}

struct WinTweak {
    meta: TweakMeta,
    kind: Kind,
}

fn dword(key: &'static str, name: &'static str, v: u32) -> (&'static str, &'static str, Value) {
    (key, name, Value::U32(v))
}

/// Set `k=v` pairs inside a `k=v;k=v;` string, keeping every other pair.
pub fn merge_kv_list(current: &str, set: &[(&str, &str)]) -> String {
    let mut pairs: Vec<(String, String)> = current
        .split(';')
        .filter_map(|p| p.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .filter(|(k, _)| !k.is_empty())
        .collect();
    for (k, v) in set {
        match pairs.iter_mut().find(|(pk, _)| pk.eq_ignore_ascii_case(k)) {
            Some(p) => p.1 = v.to_string(),
            None => pairs.push((k.to_string(), v.to_string())),
        }
    }
    pairs.iter().map(|(k, v)| format!("{k}={v};")).collect()
}

impl Tweak for WinTweak {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }

    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        match &self.kind {
            Kind::Values(v) => Ok(v.iter().map(|(k, n, val)| (reg(k, n), Some(val.clone()))).collect()),
            Kind::Animations(v) => {
                let t = reg(DESKTOP, PREF_MASK);
                let want = match io.read(&t).map_err(Refusal::Unknown)? {
                    // Not set: Windows' own "best performance" mask.
                    None => Value::Raw { ty: REG_BINARY, bytes: vec![0x90, 0x12, 0x03, 0x80, 0x10, 0, 0, 0] },
                    Some(Value::Raw { ty: REG_BINARY, mut bytes }) if bytes.len() >= 5 => {
                        for (i, bits) in ANIMATION_BITS {
                            bytes[*i] &= !bits;
                        }
                        Value::Raw { ty: REG_BINARY, bytes }
                    }
                    Some(_) => return Err(Refusal::Unknown(format!("{t} is not the binary value Windows writes"))),
                };
                let mut out: Vec<_> = v.iter().map(|(k, n, val)| (reg(k, n), Some(val.clone()))).collect();
                out.push((t, Some(want)));
                Ok(out)
            }
            Kind::DxWindowed => {
                let t = reg(DX_PREFS, DX_GLOBAL);
                let cur = match io.read(&t).map_err(Refusal::Unknown)? {
                    None => String::new(),
                    Some(Value::Text(s)) => s,
                    Some(_) => return Err(Refusal::Unknown(format!("{t} is not a text value"))),
                };
                let want = merge_kv_list(&cur, &[("SwapEffectUpgradeEnable", "1"), ("VRROptimizeEnable", "1")]);
                Ok(vec![(t, Some(Value::Text(want)))])
            }
            Kind::HighPerformance { available } => {
                if !available.iter().any(|g| g == SCHEME_HIGH_PERFORMANCE) {
                    return Err(Refusal::Unsupported(
                        "this PC has no High performance power plan (common on Modern Standby laptops); GridLock doesn't create plans"
                            .into(),
                    ));
                }
                match io.read(&Target::WindowsPowerScheme).map_err(Refusal::Unknown)? {
                    Some(Value::Text(_)) => Ok(vec![(Target::WindowsPowerScheme, Some(Value::text(SCHEME_HIGH_PERFORMANCE)))]),
                    _ => Err(Refusal::Unknown("couldn't read the active power plan".into())),
                }
            }
        }
    }
}

fn m(id: &str, name: &str, desc: &str, cat: Category, tier: Tier, admin: bool) -> TweakMeta {
    TweakMeta::new(id, name, desc)
        .category(cat)
        .tier(tier)
        .privilege(if admin { Privilege::Admin } else { Privilege::User })
        .persistence(Persistence::Persistent)
}

/// One registry tweak of the legacy app, verbatim (see `wincat_data.rs`).
pub struct RegSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// (panel, section) pairs, as in the legacy React panels.
    pub places: &'static [(&'static str, &'static str)],
    pub writes: &'static [RegW],
    pub reboot: bool,
    pub relog: bool,
}

pub struct RegW {
    pub key: &'static str,
    pub name: &'static str,
    pub dword: bool,
    pub value: &'static str,
}

#[path = "wincat_data.rs"]
mod data;
pub use data::REG_TWEAKS;
#[path = "wincat_extra.rs"]
mod extra;
pub use extra::EXTRA_TWEAKS;

/// Every registry switch: the ported legacy rows, then the 1.1 additions.
pub fn reg_specs() -> impl Iterator<Item = &'static RegSpec> {
    REG_TWEAKS.iter().chain(EXTRA_TWEAKS)
}

fn spec_tier(places: &[(&str, &str)]) -> Tier {
    match places.iter().map(|(_, g)| *g).find(|g| matches!(*g, "safe" | "advanced" | "caution")) {
        Some("caution") => Tier::Caution,
        Some("advanced") => Tier::Advanced,
        _ => Tier::Safe,
    }
}

fn spec_category(places: &[(&str, &str)]) -> Category {
    match places.first().map(|(p, _)| *p) {
        Some("fps") => Category::Gaming,
        Some("nvidia") => Category::Gpu,
        Some("registry") => Category::Performance,
        _ => Category::Privacy,
    }
}

/// The tweak for one legacy row. `vrr` merges into the shared
/// `DirectXUserGlobalSettings` list instead of overwriting it.
fn from_spec(s: &'static RegSpec) -> Box<dyn Tweak> {
    let admin = s.writes.iter().any(|w| w.key.starts_with("HKLM"));
    let mut meta = m(&format!("win.{}", s.id), s.name, s.desc, spec_category(s.places), spec_tier(s.places), admin);
    for (p, g) in s.places {
        meta = meta.place(p, g);
    }
    meta.needs_reboot = s.reboot;
    meta.needs_relog = s.relog;
    let values = || {
        s.writes
            .iter()
            .map(|w| {
                let v = if w.dword { Value::U32(w.value.parse().unwrap_or(0)) } else { Value::text(w.value) };
                (w.key, w.name, v)
            })
            .collect()
    };
    let kind = match s.id {
        "vrr" => Kind::DxWindowed,
        "visualfx" => Kind::Animations(values()),
        _ => Kind::Values(values()),
    };
    Box::new(WinTweak { meta, kind })
}

/// `available_schemes`: GUIDs of the power schemes present on this PC.
pub fn catalog(available_schemes: Vec<String>) -> Vec<Box<dyn Tweak>> {
    use Category::*;
    use Tier::*;
    let t = |meta: TweakMeta, kind: Kind| -> Box<dyn Tweak> { Box::new(WinTweak { meta, kind }) };
    let mut v: Vec<Box<dyn Tweak>> = reg_specs().map(from_spec).collect();
    v.extend([
        // FPS Boost's "High Performance power plan" row.
        t(
            m(
                "win.power.high-performance",
                "High Performance power plan",
                "Stops the processor idling down between frames, so it is always ready for the next one. Balanced puts the normal Windows setting back.",
                Power,
                Safe,
                false,
            )
            .place("fps", "power"),
            Kind::HighPerformance { available: available_schemes },
        ),
        // Protection hardening switches.
        t(
            m(
                "win.sec.smb1-server-off",
                "Turn off the SMBv1 file-sharing server",
                "SMBv1 is the protocol WannaCry spread through. Modern Windows has it off; this makes sure. Very old NAS boxes and printers that only speak SMBv1 can no longer reach shares on this PC. Needs a restart.",
                Security,
                Advanced,
                true,
            )
            .place("security", "hardening"),
            Kind::Values(vec![dword("HKLM\\SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters", "SMB1", 0)]),
        ),
        t(
            m(
                "win.sec.rdp-off",
                "Refuse Remote Desktop connections",
                "No one can sign in to this PC over Remote Desktop. Breaks remote support tools that rely on RDP.",
                Security,
                Caution,
                true,
            )
            .place("security", "hardening"),
            Kind::Values(vec![dword("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Terminal Server", "fDenyTSConnections", 1)]),
        ),
    ]);
    v
}

/// FPS Boost's "Boost everything": every switch on that page plus the High
/// Performance plan. On a dual-CCD X3D CPU AMD's V-Cache optimizer needs Game
/// Mode and the Balanced plan, so those two are left out there (as in the
/// legacy app).
pub fn fps_bundle_ids(dual_ccd_x3d: bool) -> Vec<String> {
    let mut ids: Vec<String> = REG_TWEAKS
        .iter()
        .filter(|s| s.places.iter().any(|(p, _)| *p == "fps"))
        .filter(|s| !(dual_ccd_x3d && s.id == "gamemode"))
        .map(|s| format!("win.{}", s.id))
        // Only rows with evidence behind them (see `evidence.rs`).
        .filter(|id| crate::evidence::in_bundle(id))
        .collect();
    if !dual_ccd_x3d {
        ids.push("win.power.high-performance".into());
    }
    ids
}

pub const SNAPPY_ID: &str = "win.bundle.snappy";

pub const BUNDLES: &[crate::Bundle] = &[
    crate::Bundle {
        id: "win.bundle.fps",
        name: "Boost everything",
        description: "Turns on the switches that have evidence behind them (Game Mode, background recording off, HAGS) and the High Performance power plan. Rows without a measured gain are left alone. Each change gets its own restore point; Revert all puts every one back. HAGS needs a restart.",
        tweaks: &[],
    },
    crate::Bundle {
        id: SNAPPY_ID,
        name: "Make Windows snappy",
        description: "Removes the waits Windows adds to right-click, menus, hovering, sign-in and folders, and turns off animations. Each change gets its own restore point. Sign out and back in once to feel all of it.",
        tweaks: &[
            "win.x-classic-menu",
            "win.rg-menudelay",
            "win.x-hover",
            "win.x-thumb-hover",
            "win.visualfx",
            "win.rg-startupdelay",
            "win.x-folder-type",
        ],
    },
];

/// Read a registry value for a check; `None` = not set or unreadable.
pub type RegReader<'a> = &'a dyn Fn(&str, &str) -> Option<Value>;

fn dw(r: RegReader, key: &str, name: &str) -> Option<u32> {
    match r(key, name)? {
        Value::U32(v) => Some(v),
        Value::Text(s) => s.trim().parse().ok(),
        Value::Raw { .. } => None,
    }
}

/// Windows security posture from registry values only (no WMI, no admin).
/// Values that a standard user can't read come back `Unknown`, not `Pass`.
pub fn security_checks(r: RegReader) -> Vec<Check> {
    let mut v = Vec::new();
    v.push(match dw(r, "HKLM\\SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State", "UEFISecureBootEnabled") {
        Some(1) => Check::new("Secure Boot", CheckState::Pass, "enabled"),
        Some(_) => Check::new("Secure Boot", CheckState::Fail, "off — enable it in the UEFI setup"),
        None => Check::new("Secure Boot", CheckState::Unknown, "not reported (legacy BIOS boot?)"),
    });
    let fw = "HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy";
    let profiles: Vec<(&str, Option<u32>)> = ["DomainProfile", "StandardProfile", "PublicProfile"]
        .into_iter()
        .map(|p| (p, dw(r, &format!("{fw}\\{p}"), "EnableFirewall")))
        .collect();
    v.push(if profiles.iter().all(|(_, s)| *s == Some(1)) {
        Check::new("Windows Firewall", CheckState::Pass, "on for domain, private and public networks")
    } else if profiles.iter().any(|(_, s)| *s == Some(0)) {
        let off: Vec<&str> = profiles.iter().filter(|(_, s)| *s == Some(0)).map(|(p, _)| p.trim_end_matches("Profile")).collect();
        Check::new("Windows Firewall", CheckState::Fail, &format!("off for: {}", off.join(", ")))
    } else {
        Check::new("Windows Firewall", CheckState::Unknown, "couldn't read the firewall profiles")
    });
    v.push(match dw(r, "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System", "EnableLUA") {
        Some(0) => Check::new("User Account Control", CheckState::Fail, "off — every program runs with full admin rights"),
        _ => Check::new("User Account Control", CheckState::Pass, "on"),
    });
    v.push(match dw(r, "HKLM\\SOFTWARE\\Microsoft\\Windows Defender\\Real-Time Protection", "DisableRealtimeMonitoring") {
        Some(1) => Check::new(
            "Defender real-time protection",
            CheckState::Warn,
            "off, or another antivirus has taken over — check Windows Security",
        ),
        Some(0) | None => Check::new("Defender real-time protection", CheckState::Pass, "not disabled"),
        Some(_) => Check::new("Defender real-time protection", CheckState::Unknown, "unexpected value"),
    });
    let hvci = "HKLM\\SYSTEM\\CurrentControlSet\\Control\\DeviceGuard\\Scenarios\\HypervisorEnforcedCodeIntegrity";
    v.push(match dw(r, hvci, "Enabled") {
        Some(1) => Check::new("Memory integrity (HVCI)", CheckState::Pass, "on"),
        Some(_) => {
            Check::new("Memory integrity (HVCI)", CheckState::Warn, "off — turn on in Windows Security › Device security › Core isolation")
        }
        None => Check::new("Memory integrity (HVCI)", CheckState::Warn, "not configured (off)"),
    });
    v.push(match dw(r, "HKLM\\SYSTEM\\CurrentControlSet\\Control\\Lsa", "RunAsPPL") {
        Some(1) | Some(2) => Check::new("LSA protection", CheckState::Pass, "on — credential theft tools can't read LSASS"),
        _ => Check::new(
            "LSA protection",
            CheckState::Warn,
            "off — Windows Security › Device security › Core isolation › Local Security Authority protection",
        ),
    });
    v.push(match dw(r, "HKLM\\SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters", "SMB1") {
        Some(1) => Check::new("SMBv1 server", CheckState::Fail, "on — the protocol WannaCry used"),
        _ => Check::new("SMBv1 server", CheckState::Pass, "off"),
    });
    v.push(match dw(r, "HKLM\\SYSTEM\\CurrentControlSet\\Control\\Terminal Server", "fDenyTSConnections") {
        Some(0) => Check::new("Remote Desktop", CheckState::Warn, "accepting connections — turn off if you don't use it"),
        Some(_) => Check::new("Remote Desktop", CheckState::Pass, "not accepting connections"),
        None => Check::new("Remote Desktop", CheckState::Unknown, "couldn't read the setting"),
    });
    v.push(match dw(r, "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced", "HideFileExt") {
        Some(0) => Check::new("File extensions visible", CheckState::Pass, "shown"),
        _ => Check::new("File extensions visible", CheckState::Warn, "hidden — \"invoice.pdf.exe\" shows as \"invoice.pdf\""),
    });
    v.push(Check::new(
        "Disk encryption (BitLocker)",
        CheckState::Unknown,
        "not checked: reading BitLocker status needs admin rights; see Settings › Privacy & security › Device encryption",
    ));
    v
}

pub fn gaming_checks(r: RegReader) -> Vec<Check> {
    vec![
        match dw(r, "HKCU\\Software\\Microsoft\\GameBar", "AutoGameModeEnabled") {
            Some(0) => Check::new("Game Mode", CheckState::Warn, "off"),
            _ => Check::new("Game Mode", CheckState::Pass, "on (Windows default)"),
        },
        match dw(r, "HKLM\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers", "HwSchMode") {
            Some(2) => Check::new("GPU scheduling (HAGS)", CheckState::Pass, "on"),
            Some(1) => Check::new("GPU scheduling (HAGS)", CheckState::Warn, "off — needed for DLSS Frame Generation"),
            _ => Check::new("GPU scheduling (HAGS)", CheckState::Unknown, "driver default"),
        },
        match dw(r, "HKCU\\System\\GameConfigStore", "GameDVR_Enabled") {
            Some(0) => Check::new("Background recording", CheckState::Pass, "off"),
            _ => Check::new("Background recording", CheckState::Warn, "on — costs encoder time and memory while gaming"),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::winreg_policy;
    use crate::winsim::SimWinIo;
    use gridlock_core::SnapshotStore;
    use gridlock_core::tweak::{Detection, Verification};
    use std::collections::HashSet;

    #[test]
    fn every_target_passes_the_registry_policy_and_ids_are_unique() {
        let cat = catalog(vec![SCHEME_BALANCED.into(), SCHEME_HIGH_PERFORMANCE.into()]);
        let io = SimWinIo::in_memory();
        io.set(&Target::WindowsPowerScheme, Value::text(SCHEME_BALANCED));
        let mut ids = HashSet::new();
        for t in &cat {
            let meta = t.meta();
            assert!(ids.insert(meta.id.clone()), "duplicate id {}", meta.id);
            assert!(gridlock_core::protocol::valid_id(&meta.id), "{}", meta.id);
            let plan = t.preview(&io).unwrap_or_else(|e| panic!("{}: {e}", meta.id));
            for c in &plan.changes {
                if let Target::Registry { key, name } = &c.target {
                    winreg_policy::check(key, name).unwrap_or_else(|e| panic!("{}: {e}", meta.id));
                    // Privilege follows the hive.
                    let hkcu = key.to_ascii_uppercase().starts_with("HKCU\\");
                    assert_eq!(meta.privilege == Privilege::User, hkcu, "{}: {key}", meta.id);
                }
            }
        }
    }

    #[test]
    fn apply_and_rollback_restore_absent_values_by_deleting() {
        let io = SimWinIo::in_memory();
        let d = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(d.path().join("s.json"));
        let cat = catalog(vec![]);
        let t = cat.iter().find(|t| t.meta().id == "win.gamedvr").unwrap();
        let dvr = Target::Registry { key: "HKCU\\System\\GameConfigStore".into(), name: "GameDVR_Enabled".into() };
        io.set(&dvr, Value::U32(1));
        assert_eq!(t.detect(&io), Detection::NotApplied { pending: 2, total: 2 });
        t.apply(&io, &store).unwrap();
        assert_eq!(t.verify(&io), Verification::Verified);
        t.rollback(&io, &store).unwrap();
        assert_eq!(io.get(&dvr), Some(Value::U32(1)));
        // AppCaptureEnabled did not exist before, so it is deleted again.
        let cap = Target::Registry {
            key: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR".into(),
            name: "AppCaptureEnabled".into(),
        };
        assert_eq!(io.get(&cap), None);
    }

    #[test]
    fn dx_settings_keep_other_keys() {
        assert_eq!(
            merge_kv_list("AutoHDREnable=1;VRROptimizeEnable=0;", &[("SwapEffectUpgradeEnable", "1"), ("VRROptimizeEnable", "1")]),
            "AutoHDREnable=1;VRROptimizeEnable=1;SwapEffectUpgradeEnable=1;"
        );
        assert_eq!(merge_kv_list("", &[("A", "1")]), "A=1;");
        let io = SimWinIo::in_memory();
        io.set(&reg(DX_PREFS, DX_GLOBAL), Value::text("AutoHDREnable=1;"));
        let cat = catalog(vec![]);
        let t = cat.iter().find(|t| t.meta().id == "win.vrr").unwrap();
        let p = t.preview(&io).unwrap();
        assert_eq!(p.changes[0].to, Some(Value::text("AutoHDREnable=1;SwapEffectUpgradeEnable=1;VRROptimizeEnable=1;")));
    }

    #[test]
    fn high_performance_needs_the_plan() {
        let io = SimWinIo::in_memory();
        io.set(&Target::WindowsPowerScheme, Value::text(SCHEME_BALANCED));
        let none = catalog(vec![SCHEME_BALANCED.into()]);
        let t = none.iter().find(|t| t.meta().id == "win.power.high-performance").unwrap();
        assert!(matches!(t.detect(&io), Detection::Refused { refusal: Refusal::Unsupported(_) }));
        let has = catalog(vec![SCHEME_BALANCED.into(), SCHEME_HIGH_PERFORMANCE.into()]);
        let t = has.iter().find(|t| t.meta().id == "win.power.high-performance").unwrap();
        let d = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(d.path().join("s.json"));
        t.apply(&io, &store).unwrap();
        assert_eq!(io.get(&Target::WindowsPowerScheme), Some(Value::text(SCHEME_HIGH_PERFORMANCE)));
        t.rollback(&io, &store).unwrap();
        assert_eq!(io.get(&Target::WindowsPowerScheme), Some(Value::text(SCHEME_BALANCED)));
    }

    #[test]
    fn bundles_name_real_tweaks() {
        let cat = catalog(vec![]);
        for b in BUNDLES {
            assert!(gridlock_core::protocol::valid_id(b.id));
        }
        for x3d in [false, true] {
            let ids = fps_bundle_ids(x3d);
            // Game Mode, both recording switches, HAGS and the power plan;
            // on a dual-CCD X3D neither Game Mode nor the plan.
            assert_eq!(ids.len(), if x3d { 3 } else { 5 }, "{ids:?}");
            assert!(!ids.iter().any(|i| i == "win.fps-prisep"), "unproven rows stay out");
            for id in &ids {
                assert!(cat.iter().any(|t| &t.meta().id == id), "unknown tweak {id}");
            }
            assert_eq!(ids.contains(&"win.gamemode".to_string()), !x3d);
        }
    }

    #[test]
    fn every_legacy_registry_row_is_ported() {
        // 40 Switches + 21 Registry + FPS/NVIDIA rows (shared ids merged).
        assert_eq!(REG_TWEAKS.len(), 72);
        let ids: HashSet<&str> = REG_TWEAKS.iter().map(|s| s.id).collect();
        for id in ["tw-ext", "rg-uacdim", "fps-prisep", "hags", "vrr", "tw-brave", "rg-autoend"] {
            assert!(ids.contains(id), "{id}");
        }
        let hags = REG_TWEAKS.iter().find(|s| s.id == "hags").unwrap();
        assert!(hags.places.iter().any(|(p, _)| *p == "fps") && hags.places.iter().any(|(p, _)| *p == "nvidia"));
    }

    #[test]
    fn the_added_rows_are_unique_allowed_and_off_the_fps_page() {
        let legacy: HashSet<&str> = REG_TWEAKS.iter().map(|s| s.id).collect();
        let mut seen = HashSet::new();
        for s in EXTRA_TWEAKS {
            assert!(!legacy.contains(s.id) && seen.insert(s.id), "{}", s.id);
            assert!(s.places.iter().all(|(p, _)| *p != "fps"), "{} claims no FPS gain", s.id);
            assert!(!s.writes.is_empty() && !s.desc.is_empty());
            for w in s.writes {
                assert!(crate::winreg_policy::check(w.key, w.name).is_ok(), "{}\\{}", w.key, w.name);
                assert!(!w.dword || w.value.parse::<u32>().is_ok(), "{}", s.id);
                // No legacy row writes the same value.
                assert!(
                    !REG_TWEAKS
                        .iter()
                        .flat_map(|l| l.writes)
                        .any(|l| l.key.eq_ignore_ascii_case(w.key) && l.name.eq_ignore_ascii_case(w.name)),
                    "{} repeats a legacy write",
                    s.id
                );
            }
        }
        assert_eq!(reg_specs().count(), 72 + EXTRA_TWEAKS.len());
        let cat = catalog(Vec::new());
        assert!(cat.iter().any(|t| t.meta().id == "win.x-utc-clock"));
    }

    #[test]
    fn guid_format() {
        assert!(valid_guid(SCHEME_HIGH_PERFORMANCE));
        assert!(!valid_guid("8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C"));
        assert!(!valid_guid("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c; rm"));
    }

    #[test]
    fn posture_is_honest_about_unreadable_values() {
        let empty = |_: &str, _: &str| None;
        let checks = security_checks(&empty);
        let fw = checks.iter().find(|c| c.name == "Windows Firewall").unwrap();
        assert_eq!(fw.state, CheckState::Unknown);
        let sb = checks.iter().find(|c| c.name == "Secure Boot").unwrap();
        assert_eq!(sb.state, CheckState::Unknown);
        let one = |k: &str, n: &str| (n == "EnableFirewall" && k.ends_with("PublicProfile")).then_some(Value::U32(0));
        let fw = security_checks(&one).into_iter().find(|c| c.name == "Windows Firewall").unwrap();
        assert_eq!(fw.state, CheckState::Fail);
        assert!(fw.detail.contains("Public"));
    }
}

#[cfg(test)]
mod snappy_tests {
    use super::*;
    use crate::winsim::SimWinIo;
    use gridlock_core::snapshot::SnapshotStore;

    #[test]
    fn snappy_bundle_applies_and_undoes_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open_private(dir.path().join("s.json"));
        let io = SimWinIo::in_memory();
        let mask = reg(DESKTOP, PREF_MASK);
        let before = Value::Raw { ty: REG_BINARY, bytes: vec![0x9E, 0x3E, 0x07, 0x80, 0x12, 0, 0, 0] };
        io.set(&mask, before.clone());
        let cat = catalog(Vec::new());
        let ids = BUNDLES.iter().find(|b| b.id == SNAPPY_ID).unwrap().tweaks;
        for id in ids {
            let t = cat.iter().find(|t| t.meta().id == *id).unwrap_or_else(|| panic!("{id} is not in the catalog"));
            assert_eq!(t.meta().privilege, Privilege::User, "{id}: the bundle needs no administrator");
            t.apply(&io, &store).unwrap();
        }
        // Only the animation bits change: the best-performance bytes plus the cursor shadow Windows had on.
        assert_eq!(io.get(&mask), Some(Value::Raw { ty: REG_BINARY, bytes: vec![0x90, 0x32, 0x07, 0x80, 0x10, 0, 0, 0] }));
        for id in ids {
            cat.iter().find(|t| t.meta().id == *id).unwrap().rollback(&io, &store).unwrap();
        }
        assert_eq!(io.get(&mask), Some(before));
        assert_eq!(io.reg("HKCU\\Control Panel\\Desktop", "MenuShowDelay"), None);
    }
}
