//! Ported from the legacy `src-tauri/src/anticheat.rs` (Tauri command
//! attributes removed; behaviour unchanged). Windows only.
#![allow(dead_code, clippy::all)]
// ════════════════════════════════════════════════════════════
// ANTI-CHEAT GATING — the *offer* shield for the OPTIMIZE subsystem.
// ════════════════════════════════════════════════════════════
// `apply_registry`'s deny-list (main.rs) is the *write* shield: it stops a
// caller from ever editing an anti-cheat service key. THIS module is the
// complementary *offer* shield: before any AC-sensitive lever is applied
// (MSI/interrupt affinity, core parking, process suspension, global timer
// resolution, BCD edits) the backend asks `gate()` whether a kernel anti-cheat
// is present on this machine and, if so, refuses to apply and reports which one.
//
// PRINCIPLE (from the plan): PROPOSE, never auto-apply, and hard-gate OFF on
// detection. Touching interrupt affinity, suspending processes, or changing the
// scheduler tick while EAC / BattlEye / Vanguard / Ricochet is live is exactly
// the behaviour those drivers flag — so GridLock simply does not offer it.
//
// Detection is fully NATIVE — four independent, cheap signals, no PowerShell:
//   1. Service install state — read HKLM\SYSTEM\CurrentControlSet\Services\
//      <svc>\Start via the shared `restore::reg_read_raw` (a key present ⇒ the
//      anti-cheat's service/driver is installed, even if not running right now).
//   2. Service NAME match — one enumeration of that same Services key, then a
//      substring match. Needed because vendors suffix their key: Activision's
//      Ricochet is `atvi-randgrid_sr`, so signal 1 alone finds nothing.
//   3. Running process — scan the already-resident `sysinfo` handle for the
//      anti-cheat's user-mode helper/launcher exe (⇒ a protected game is live).
//   4. Kernel driver file — `%SystemRoot%\System32\drivers\<name>.sys` present
//      (catches drivers like mhyprot that install system-wide). Note this probe
//      does NOT see game-bundled drivers that live in the game folder —
//      Ricochet's `randgrid.sys` sits in `…\Call of Duty HQ\` — those are caught
//      by signal 2 and, while a title is up, signal 3.
// Any one signal marks the AC *installed*; a running process marks it *active*.
// The gate blocks on *installed* (conservative): a demand-start kernel driver
// can come up the instant the game launches, after our irreversible-ish lever
// already ran.

use serde::Serialize;
use serde_json::Value;

use super::compat::{self as restore, ValueProbe};

// ── Catalog ──────────────────────────────────────────────────
/// One anti-cheat product and every native fingerprint we probe for it.
/// Identifiers are lower-cased at match time, so the catalog can stay readable.
struct AntiCheatDef {
    /// Human display name (and the games it ships with, for the UI).
    name: &'static str,
    vendor: &'static str,
    games: &'static str,
    /// Service/driver registry keys: HKLM\…\Services\<svc>\Start.
    services: &'static [&'static str],
    /// Distinctive tokens matched as a SUBSTRING against every installed
    /// service key name. Use for vendors who suffix or version their service
    /// key (Ricochet registers `atvi-randgrid_sr`, not `randgrid`) — an exact
    /// name there detects nothing. Tokens must be unique enough not to collide
    /// with an unrelated service; keep them lower-case.
    service_contains: &'static [&'static str],
    /// User-mode helper/launcher executables (sysinfo process names).
    processes: &'static [&'static str],
    /// Kernel driver file names in System32\drivers (without the path).
    drivers: &'static [&'static str],
    /// Kernel-mode anti-cheat ⇒ highest-risk class; always gates the levers.
    kernel: bool,
}

// The roster is intentionally broad: the major kernel anti-cheats plus the
// long tail (mobile/Asian titles, legacy) — anything whose presence should make
// GridLock refuse the risky levers. Game-bundled drivers (Ricochet, Hyperion)
// are caught by the service key their load registers and by the game process,
// even though the `.sys` never lands in System32.
const CATALOG: &[AntiCheatDef] = &[
    AntiCheatDef {
        name: "Easy Anti-Cheat (EAC)",
        vendor: "Epic Online Services",
        games: "Apex Legends, Fortnite, Elden Ring, Rust, Dead by Daylight, …",
        services: &["EasyAntiCheat", "EasyAntiCheat_EOS"],
        service_contains: &[],
        processes: &["easyanticheat.exe", "easyanticheat_eos.exe", "eaclauncher.exe"],
        drivers: &["easyanticheat.sys", "easyanticheat_eos.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "BattlEye",
        vendor: "BattlEye Innovations",
        games: "PUBG, Rainbow Six Siege, DayZ, Escape from Tarkov, Destiny 2, …",
        services: &["BEService", "BEDaisy"],
        service_contains: &[],
        processes: &["beservice.exe", "bedaisy.exe", "belauncher.exe", "beclient.exe"],
        drivers: &["bedaisy.sys", "beservice.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "Riot Vanguard",
        vendor: "Riot Games",
        games: "VALORANT, League of Legends",
        services: &["vgc", "vgk"],
        service_contains: &[],
        processes: &["vgc.exe", "vgtray.exe"],
        drivers: &["vgk.sys"],
        kernel: true,
    },
    AntiCheatDef {
        // Activision's kernel-level AC for Call of Duty. Two things make it
        // unlike the others, and both defeat a naive probe:
        //   1. The driver is `randgrid.sys` and it lives *inside the game
        //      install* (…\Call of Duty HQ\randgrid.sys), NOT System32\drivers
        //      — so the drivers probe below never sees it.
        //   2. Its service key is named `atvi-randgrid_sr`, not `randgrid`, so
        //      an exact-name lookup misses it too.
        // The key IS persistent though (Start=Manual, stopped until a game
        // launches), so the `randgrid` substring match finds Ricochet even with
        // no Call of Duty title running — which is the whole point.
        name: "Ricochet Anti-Cheat",
        vendor: "Activision",
        games: "Call of Duty: MW/MWII/MWIII, Vanguard, Black Ops Cold War/6/7, Warzone",
        services: &[],
        service_contains: &["randgrid", "cod.broker"],
        processes: &[
            "cod.exe", // Call of Duty HQ launcher — MWII/MWIII/BO6/BO7/Warzone
            "modernwarfare.exe",
            "blackopscoldwar.exe",
            "vanguard.exe",
            "enrollaik.exe",
        ],
        drivers: &["randgrid.sys"],
        kernel: true,
    },
    AntiCheatDef {
        // Newer commercial kernel AC (e.g. Spectre Divide and others). Best-known
        // fingerprints; harmless if a name shifts — it simply won't match.
        name: "Javelin Anti-Cheat",
        vendor: "Mod Squad / Spectre",
        games: "Spectre Divide, others",
        services: &["javelin", "javelinac"],
        service_contains: &[],
        processes: &["javelin.exe", "javelinac.exe"],
        drivers: &["javelin.sys", "javelinac.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "FACEIT Anti-Cheat",
        vendor: "FACEIT",
        games: "CS2 / CS:GO (FACEIT matchmaking)",
        services: &["FACEIT", "FACE"],
        service_contains: &[],
        processes: &["faceitclient.exe", "faceit.exe", "faceitservice.exe"],
        drivers: &["faceit.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "ESEA Anti-Cheat",
        vendor: "ESEA",
        games: "CS2 / CS:GO (ESEA league)",
        services: &["ESEADriver2"],
        service_contains: &[],
        processes: &["eseaclient.exe", "esea.exe"],
        drivers: &["eseadriver2.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "miHoYo Protect (mhyprot)",
        vendor: "miHoYo / HoYoverse",
        games: "Genshin Impact, Honkai: Star Rail, Honkai Impact 3rd",
        services: &["mhyprot2", "mhyprot3", "mhyprotect"],
        service_contains: &[],
        processes: &["genshinimpact.exe", "starrail.exe", "honkaiimpact3.exe"],
        drivers: &["mhyprot2.sys", "mhyprot3.sys", "mhyprot.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "Anti-Cheat Expert (ACE)",
        vendor: "Tencent / Wellbia",
        games: "Delta Force, Naraka: Bladepoint, PUBG Mobile, CrossFire",
        services: &["ACE-BASE", "ACE-GAME", "AntiCheatExpert"],
        service_contains: &[],
        processes: &["sguard.exe", "sguard64.exe", "ace-tray.exe", "scanprocess.exe"],
        drivers: &["ace-base.sys", "ace-game.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "XIGNCODE3",
        vendor: "Wellbia",
        games: "TERA, Black Desert (legacy), Phantasy Star Online 2, …",
        services: &["xhunter1"],
        service_contains: &[],
        processes: &["xigncode.exe", "xhunter1.exe"],
        drivers: &["xhunter1.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "nProtect GameGuard",
        vendor: "INCA Internet",
        games: "MapleStory, Lost Ark (KR), various MMOs",
        services: &["npggsvc", "gamemon", "npprotect"],
        service_contains: &[],
        processes: &["gamemon.des", "gamemon64.des", "npggnt.des", "gameguard.des"],
        drivers: &["npggnt.sys", "gamemon.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "PunkBuster",
        vendor: "Even Balance",
        games: "Battlefield (legacy), older Call of Duty, Rainbow Six (legacy)",
        services: &["PnkBstrA", "PnkBstrB"],
        service_contains: &[],
        processes: &["pnkbstra.exe", "pnkbstrb.exe"],
        drivers: &["pnkbstrk.sys"],
        kernel: false,
    },
    AntiCheatDef {
        name: "TenProtect (TP)",
        vendor: "Tencent",
        games: "Tencent titles (CrossFire, QQ games)",
        services: &["TenProtect", "QQProtect", "TenioDL"],
        service_contains: &[],
        processes: &["tensafe.exe", "tphelper.exe", "tpdump.exe"],
        drivers: &["tesafe.sys", "tesync.sys"],
        kernel: true,
    },
    AntiCheatDef {
        // Roblox's usermode-hardened kernel AC (Byfron, now Roblox Hyperion).
        // Embedded in the player — caught by the running player process.
        name: "Hyperion / Byfron",
        vendor: "Roblox (Byfron)",
        games: "Roblox",
        services: &[],
        service_contains: &[],
        processes: &["robloxplayerbeta.exe"],
        drivers: &[],
        kernel: true,
    },
    AntiCheatDef {
        name: "EQU8",
        vendor: "EQU8",
        games: "The Finals, Splitgate, various indie shooters",
        services: &["equ8", "equ8_helper"],
        service_contains: &[],
        processes: &["equ8.exe"],
        drivers: &["equ8_helper.sys", "equ8.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "Denuvo Anti-Cheat",
        vendor: "Irdeto / Denuvo",
        games: "Doom Eternal (legacy), various AAA titles",
        services: &["denuvo", "AntiCheat"],
        service_contains: &[],
        processes: &["denuvo-anti-cheat.exe"],
        drivers: &["denuvo-anti-cheat-runtime.sys"],
        kernel: true,
    },
    AntiCheatDef {
        name: "Vanguard MapleStory (BlackCipher)",
        vendor: "Nexon",
        games: "MapleStory, other Nexon titles",
        services: &["blackcall", "blackcipher"],
        service_contains: &[],
        processes: &["blackcall.aes", "blackcipher.aes"],
        drivers: &[],
        kernel: false,
    },
];

// ── Per-product result ───────────────────────────────────────
/// A detected anti-cheat with exactly *why* it was flagged, so the UI can show
/// the evidence and never cry wolf on a guess.
#[derive(Serialize, Clone, Debug)]
pub struct AntiCheatHit {
    pub name: &'static str,
    pub vendor: &'static str,
    pub games: &'static str,
    /// Kernel-mode AC ⇒ the high-risk class that gates the levers.
    pub kernel: bool,
    /// Service/driver key present (or driver .sys on disk) — installed, maybe idle.
    pub installed: bool,
    /// A helper/launcher process is running right now — a protected game is live.
    pub running: bool,
    /// Human-readable evidence, e.g. "service:vgk", "process:vgc.exe", "driver:vgk.sys".
    pub via: Vec<String>,
}

// ── Native probes ────────────────────────────────────────────
// Every fallible probe is TRI-STATE: a Present signal flags the AC, a
// *definitive* Absent clears it, and an Error (registry access denied, driver
// dir unreadable) is surfaced — never silently read as "clean". `probe()`
// aggregates the errors and the gate fails CLOSED on any of them.
const SERVICES_KEY: &str = "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\";

/// A service/driver is *installed* iff its `…\Services\<svc>\Start` value exists.
/// Tri-state (via the restore manifest's native `RegGetValueW` path, no spawn)
/// so a failed read can never masquerade as "not installed".
fn service_state(svc: &str) -> ValueProbe {
    let key = format!("{SERVICES_KEY}{svc}");
    restore::reg_value_probe(&key, "Start")
}

/// `%SystemRoot%\System32\drivers\<name>` on disk. `try_exists` separates a real
/// Absent from an IO/permission Error (the latter ⇒ fail closed). Catches
/// game-bundled kernel drivers that register no persistent service.
fn driver_state(file: &str) -> ValueProbe {
    let root = super::compat::windows_dir();
    let path = std::path::Path::new(&root).join("System32").join("drivers").join(file);
    match path.try_exists() {
        Ok(true) => ValueProbe::Present,
        Ok(false) => ValueProbe::Absent,
        Err(_) => ValueProbe::Error,
    }
}

/// Lower-cased set of currently-running process names. Recovers a *poisoned*
/// sysinfo lock (`into_inner`) instead of bailing to an empty set: a panic in
/// some unrelated thread must never blind the process probe — the ONLY signal
/// for embedded ACs like Hyperion/Byfron and Ricochet. The following
/// `refresh_processes` rebuilds the table, so recovered state is still correct.
fn running_process_names() -> Option<std::collections::HashSet<String>> {
    let mut guard = match super::compat::SYS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let sys = guard.as_mut()?;
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    Some(sys.processes().values().map(|p| p.name().to_string_lossy().to_ascii_lowercase()).collect())
}

// ── Detection ────────────────────────────────────────────────
/// Outcome of a full scan: the hits plus whether any probe *failed* (could not
/// resolve present/absent). `probe_failed` is the fail-closed signal — when true
/// the machine could not be certified anti-cheat-free, so the gate blocks just
/// as if an anti-cheat had been found.
struct DetectOutcome {
    hits: Vec<AntiCheatHit>,
    probe_failed: bool,
    probe_errors: Vec<String>,
}

/// Scan for every catalogued anti-cheat. One hit per product that is at least
/// *installed* (with evidence + running flag), plus any probe errors so callers
/// can fail closed on an inconclusive scan. A *definitive* Absent clears a
/// signal; only a real Error sets `probe_failed`.
/// Every installed service's key name, lower-cased. The registry keeps the
/// case the installer used (`EasyAntiCheat`, `atvi-randgrid_sr`), and the
/// catalog's `service_contains` tokens are lower-case, so the names have to
/// be folded before they are compared. (Found by the first test run on a real
/// Windows machine: without this a differently-cased service was missed.)
fn service_names() -> Option<Vec<String>> {
    restore::reg_subkey_names(SERVICES_KEY.trim_end_matches('\\')).map(|v| v.into_iter().map(|n| n.to_ascii_lowercase()).collect())
}

fn probe() -> DetectOutcome {
    // No process list = an inconclusive probe (fail closed), never "none running".
    let procs_read = running_process_names();
    let procs_failed = procs_read.is_none();
    let procs = procs_read.unwrap_or_default();
    let mut hits = Vec::new();
    let mut probe_failed = procs_failed;
    let mut probe_errors: Vec<String> = Vec::new();
    if procs_failed {
        probe_errors.push("process list (unavailable)".to_string());
    }

    // One enumeration of the whole service list, shared by every product's
    // `service_contains` tokens. None ⇒ the key could not be read at all, which
    // is a probe failure (fail closed) rather than "no services installed".
    let all_services = service_names();
    if all_services.is_none() {
        probe_failed = true;
        probe_errors.push("services key (enumeration error)".to_string());
    }

    for def in CATALOG {
        let mut via: Vec<String> = Vec::new();
        let mut installed = false;
        let mut running = false;

        if let Some(names) = all_services.as_ref() {
            for token in def.service_contains {
                if let Some(hit) = names.iter().find(|n| n.contains(token)) {
                    installed = true;
                    via.push(format!("service:{hit}"));
                }
            }
        }

        for svc in def.services {
            match service_state(svc) {
                ValueProbe::Present => {
                    installed = true;
                    via.push(format!("service:{svc}"));
                }
                ValueProbe::Absent => {}
                ValueProbe::Error => {
                    probe_failed = true;
                    probe_errors.push(format!("service:{svc} (registry read error)"));
                }
            }
        }
        for drv in def.drivers {
            match driver_state(drv) {
                ValueProbe::Present => {
                    installed = true;
                    via.push(format!("driver:{drv}"));
                }
                ValueProbe::Absent => {}
                ValueProbe::Error => {
                    probe_failed = true;
                    probe_errors.push(format!("driver:{drv} (file probe error)"));
                }
            }
        }
        for proc in def.processes {
            if procs.contains(*proc) {
                running = true;
                installed = true; // running ⇒ certainly present
                via.push(format!("process:{proc}"));
            }
        }

        if installed {
            hits.push(AntiCheatHit {
                name: def.name,
                vendor: def.vendor,
                games: def.games,
                kernel: def.kernel,
                installed: true,
                running,
                via,
            });
        }
    }

    DetectOutcome { hits, probe_failed, probe_errors }
}

/// Gate guard for an AC-sensitive lever command. Call at the top of any
/// apply path for MSI/interrupt affinity, core parking, process suspension,
/// global timer resolution, or a BCD edit:
///
/// ```ignore
/// if let Some(blocked) = anticheat::gate("Interrupt affinity") {
///     return blocked; // {ok:false, blocked_anticheat:[…]}
/// }
/// ```
///
/// Returns `None` only when the scan is conclusive AND clean (no anti-cheat and
/// no probe error); otherwise a ready-to-return refusal payload — naming the
/// detected products, or explaining the fail-closed block on an inconclusive scan.
pub fn gate(lever: &str) -> Option<Value> {
    let outcome = probe();
    if outcome.hits.is_empty() && !outcome.probe_failed {
        return None;
    }
    let names: Vec<&str> = outcome.hits.iter().map(|h| h.name).collect();
    let error = if outcome.hits.is_empty() {
        format!(
            "'{lever}' is blocked — GridLock could not verify this machine is free of \
             kernel anti-cheat ({} probe error(s)). It fails closed: kernel-risk tweaks \
             (interrupt affinity, core parking, process suspension, timer resolution, \
             BCD) are withheld until detection can run cleanly.",
            outcome.probe_errors.len()
        )
    } else {
        format!(
            "'{lever}' is blocked — {} detected. GridLock never applies kernel-risk \
             tweaks (interrupt affinity, core parking, process suspension, timer \
             resolution, BCD) while an anti-cheat is present, to avoid a ban.",
            names.join(", ")
        )
    };
    Some(serde_json::json!({
        "ok": false,
        "blocked_anticheat": names,
        "probe_failed": outcome.probe_failed,
        "error": error,
    }))
}

// ── Status (shared FE shape) ─────────────────────────────────
/// The single FE-facing status object every consumer renders from:
/// `{ blocked, probe_failed, probe_errors, blocked_anticheat, anticheats }`.
/// `blocked` folds in a failed (inconclusive) probe, so the OPTIMIZE UI, the
/// MSI/affinity panel and the Troubleshooter all grey out the risky levers and
/// word the warning identically. Callers add their own `ok`/`devices` keys.
pub fn status_value() -> Value {
    let outcome = probe();
    serde_json::json!({
        "blocked": !outcome.hits.is_empty() || outcome.probe_failed,
        "probe_failed": outcome.probe_failed,
        "probe_errors": outcome.probe_errors,
        "blocked_anticheat": outcome.hits.iter().map(|h| h.name).collect::<Vec<_>>(),
        "anticheats": outcome.hits,
    })
}

// ── Command ──────────────────────────────────────────────────
/// FE-facing detection. Thin wrapper over `status_value` that tags `ok:true` for
/// the Troubleshooter compatibility report and the OPTIMIZE lever gating.
pub fn anticheat_detect() -> Value {
    let mut v = status_value();
    v["ok"] = serde_json::json!(true);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_never_panics_and_is_internally_consistent() {
        // On CI / a clean dev box no AC is present; the contract that must hold
        // everywhere: every hit is installed and carries at least one piece of
        // evidence, and a running hit is necessarily installed.
        let outcome = probe();
        for h in &outcome.hits {
            assert!(h.installed, "{} flagged without installed=true", h.name);
            assert!(!h.via.is_empty(), "{} flagged with no evidence", h.name);
            if h.running {
                assert!(h.installed, "{} running but not installed", h.name);
            }
        }
    }

    #[test]
    fn gate_blocks_iff_present_or_unverified() {
        // The gate blocks exactly when an AC is present OR the scan was
        // inconclusive (fail closed) — never on a conclusively clean machine.
        let outcome = probe();
        let blocked = !outcome.hits.is_empty() || outcome.probe_failed;
        let g = gate("Interrupt affinity");
        assert_eq!(g.is_some(), blocked, "gate must block iff present or unverified");
        if let Some(payload) = g {
            assert_eq!(payload["ok"], serde_json::json!(false));
            assert!(payload["blocked_anticheat"].is_array());
        }
    }

    #[test]
    fn definitive_negatives_are_absent_not_error() {
        // The fail-closed contract has a flip side: a CLEAN machine must NOT be
        // permanently blocked. A service/driver that cannot exist has to resolve
        // to a definitive Absent (clears the signal), never Error (which would
        // fail the gate closed forever). Exercises the real native tri-state.
        assert_eq!(service_state("GridLockNoSuchService_zzz_0xDEADBEEF"), ValueProbe::Absent);
        assert_eq!(driver_state("gridlock_no_such_driver_zzz.sys"), ValueProbe::Absent);
    }

    #[test]
    fn gate_payload_carries_probe_failed_flag() {
        // Whether blocked by a hit or by a failed probe, the refusal payload
        // always exposes `probe_failed` so the UI can word the warning correctly.
        if let Some(payload) = gate("Interrupt affinity") {
            assert!(payload["probe_failed"].is_boolean());
            assert_eq!(payload["ok"], serde_json::json!(false));
        }
    }

    #[test]
    fn ricochet_is_catalogued_with_reachable_signals() {
        // Ricochet ships its driver inside the game folder AND registers its
        // service as `atvi-randgrid_sr`, so neither the System32 driver probe
        // nor an exact `randgrid` key lookup can see it. Only the substring
        // match does. Regression guard for exactly that miss.
        let r = CATALOG.iter().find(|d| d.name.contains("Ricochet")).expect("Ricochet must be in the catalog");
        assert!(r.kernel, "Ricochet is kernel-mode");
        assert!(
            r.service_contains.contains(&"randgrid"),
            "Ricochet needs the randgrid substring token — its service key is \
             atvi-randgrid_sr, so an exact-name lookup detects nothing"
        );
        assert!(r.processes.contains(&"cod.exe"), "missing Call of Duty HQ process");
    }

    #[test]
    fn substring_tokens_match_a_suffixed_service_name() {
        // The behaviour the token relies on: a vendor-suffixed key still hits.
        let installed = ["atvi-randgrid_sr", "cod.broker.service", "spooler"];
        for token in ["randgrid", "cod.broker"] {
            assert!(installed.iter().any(|n| n.contains(token)), "token {token} must match the real installed name");
        }
        // …and does not fire on an unrelated machine.
        assert!(!["spooler", "wuauserv"].iter().any(|n| n.contains("randgrid")));
    }

    #[test]
    fn service_enumeration_is_readable() {
        // The new signal is useless if the enumeration itself fails — that would
        // silently fail the gate closed forever. Every Windows box has services.
        let names = service_names().expect("services key must enumerate");
        // Wine ships about 30 services; a real Windows has hundreds.
        assert!(names.len() > 20, "implausibly few services: {}", names.len());
        assert!(names.iter().all(|n| n == &n.to_ascii_lowercase()), "names must be lower-cased for substring matching");
        // The raw registry names are mixed-case on a real Windows, which is
        // why they are folded: a token must match whatever case was installed.
        let raw = restore::reg_subkey_names(SERVICES_KEY.trim_end_matches('\\')).expect("raw names");
        assert_eq!(raw.len(), names.len());
        for (r, n) in raw.iter().zip(&names) {
            assert!(r.eq_ignore_ascii_case(n));
        }
    }

    #[test]
    fn catalog_is_well_formed() {
        // Identifiers are matched lower-cased, so process/driver names must be
        // authored lower-case or they can never match. Services are read into a
        // path verbatim (registry is case-insensitive) so they're exempt.
        for def in CATALOG {
            assert!(!def.name.is_empty());
            let has_signal = !def.services.is_empty() || !def.processes.is_empty() || !def.drivers.is_empty();
            assert!(has_signal, "{} has no detection signal", def.name);
            for p in def.processes {
                assert_eq!(*p, p.to_ascii_lowercase().as_str(), "process must be lower-case: {p}");
            }
            for d in def.drivers {
                assert_eq!(*d, d.to_ascii_lowercase().as_str(), "driver must be lower-case: {d}");
            }
        }
    }
}
