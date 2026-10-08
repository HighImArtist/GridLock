// ════════════════════════════════════════════════════════════
// AMD Ryzen / Radeon deep dive (AMD Optimizer panel backend)
// ════════════════════════════════════════════════════════════
// Detection, health checks and a few reversible repairs, all from user mode:
//   • Dual-CCD X3D guard: identify 7900X3D/7950X3D/9900X3D/9950X3D (+ the
//     7945HX3D/9955HX3D laptop parts) from the CPU name, and check what AMD's
//     3D V-Cache Performance Optimizer needs: device ACPI\AMDI0101, its service,
//     Windows Balanced (core parking allowed), Game Mode on, Xbox Game Bar present.
//   • amd3dvcache\Preferences: the undocumented-but-stable DefaultType / per-app
//     "prefer the V-Cache CCD" interface, written through regcore + restore capture.
//   • Power-plan health: boost mode 0 (Precision Boost off), C-states disabled,
//     a stale "AMD Ryzen" plan — each repaired with the original captured first.
//   • Advise-only readouts: the Zen 3–5 branch-prediction update (24H2 /
//     KB5041587), EXPO/XMP likely off, Resizable BAR (PnP resources), Memory
//     Integrity (shown, never changed), chipset driver version, BCD timer overrides.
//
// Never here: kernel drivers / WinRing0 / SMU or MSR access, ADLX bindings,
// undocumented Radeon UMD/KMD registry tweaks, VBS/HVCI changes, or *setting* a
// BCD timer override (removal only, original captured, BitLocker checked first).
#![cfg(target_os = "windows")]

use serde_json::{json, Value};
use std::os::windows::process::CommandExt;

use crate::restore::{RegValue, RestoreTarget};

// ── Pure: CPU identification ─────────────────────────────────

/// How a Ryzen part's 3D V-Cache is laid out — decides whether the V-Cache
/// optimizer (and so Windows core parking) matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X3dKind {
    /// Not an X3D part.
    None,
    /// One CCD (5800X3D, 7800X3D, 9800X3D…): nothing to steer.
    SingleCcd,
    /// Two CCDs, V-Cache on one: AMD's optimizer parks the other CCD in games.
    DualCcd,
    /// Two CCDs, V-Cache on both (9950X3D2): no CCD to prefer.
    DualCache,
}

impl X3dKind {
    pub fn as_str(self) -> &'static str {
        match self {
            X3dKind::None => "none",
            X3dKind::SingleCcd => "single_ccd",
            X3dKind::DualCcd => "dual_ccd",
            X3dKind::DualCache => "dual_cache",
        }
    }
}

fn is_amd_cpu(up: &str) -> bool {
    up.contains("AMD") || up.contains("RYZEN")
}

/// (4-digit model number, uppercase suffix) for each "1234ABC" token in a CPU
/// brand string, e.g. "7950X3D" → (7950, "X3D").
fn model_tokens(up: &str) -> impl Iterator<Item = (u32, &str)> {
    up.split(|c: char| !c.is_ascii_alphanumeric()).filter_map(|tok| {
        let n = tok.chars().take_while(|c| c.is_ascii_digit()).count();
        if n != 4 {
            return None;
        }
        Some((tok[..4].parse().ok()?, &tok[4..]))
    })
}

/// Classify the CPU brand string (`Win32_Processor.Name` / CPUID brand).
pub fn x3d_kind(cpu: &str) -> X3dKind {
    let up = cpu.to_ascii_uppercase();
    if !is_amd_cpu(&up) {
        return X3dKind::None;
    }
    for (model, suffix) in model_tokens(&up) {
        if !suffix.contains("X3D") {
            continue;
        }
        if suffix.ends_with("X3D2") {
            return X3dKind::DualCache;
        }
        // 7945HX3D / 9955HX3D are 16-core laptop parts with V-Cache on one CCD.
        return if matches!(model, 7900 | 7950 | 9900 | 9950 | 7945 | 9955) {
            X3dKind::DualCcd
        } else {
            X3dKind::SingleCcd
        };
    }
    X3dKind::None
}

/// Zen generation from the model number (1 = Zen/Zen+, 2, 3 (incl. Zen 3+), 4, 5).
/// None when the name isn't a recognisable Ryzen/Threadripper part — callers
/// show "unknown" rather than guess.
pub fn zen_gen(cpu: &str) -> Option<u8> {
    let up = cpu.to_ascii_uppercase();
    if !is_amd_cpu(&up) || up.contains("EPYC") {
        return None;
    }
    if up.contains("RYZEN AI") {
        return Some(5); // Ryzen AI 300 / AI Max (Strix Point / Strix Halo)
    }
    let (model, suffix) = model_tokens(&up).next()?;
    let d = model.to_string().into_bytes(); // 4 ASCII digits
    Some(match d[0] {
        b'1' | b'2' => 1,
        b'3' | b'4' => 2, // 3x00G / 3x50U are Zen+, still pre-Zen 3
        // Mobile 5300U/5500U/5700U are Zen 2 ("Lucienne"); the rest of 5000 is Zen 3.
        b'5' => {
            if suffix.starts_with('U') && matches!(model, 5300 | 5500 | 5700) {
                2
            } else {
                3
            }
        }
        b'6' => 3,
        // 7000 mobile encodes the core in the third digit (7x20 Zen 2, 7x30/7x35
        // Zen 3); desktop 7x00/7x50 and 7x40/7x45 are Zen 4.
        b'7' => match d[2] {
            b'2' => 2,
            b'3' => 3,
            _ => 4,
        },
        b'8' => 4,
        b'9' => 5,
        _ => return None,
    })
}

/// Windows 11 24H2 / KB5041587 branch-prediction + scheduler fix for Zen 3–5.
/// "present" | "missing" (Win 11 without it) | "win10" (not offered there).
pub fn branch_fix_status(build: u32, ubr: u32) -> &'static str {
    if build >= 26100 {
        "present"
    } else if build == 22621 || build == 22631 {
        if ubr >= 4037 { "present" } else { "missing" }
    } else if build >= 22000 {
        "missing" // 21H2: needs a feature update
    } else {
        "win10"
    }
}

/// Dotted numeric version compare ("5.01.03.005"). None if either side has a
/// non-numeric part.
pub fn version_ge(a: &str, b: &str) -> Option<bool> {
    let parse = |s: &str| -> Option<Vec<u64>> {
        s.trim().split('.').map(|p| p.trim().parse::<u64>().ok()).collect()
    };
    let (mut x, mut y) = (parse(a)?, parse(b)?);
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    Some(x >= y)
}

/// Minimum AMD chipset package that ships the V-Cache optimizer for dual-CCD X3D.
const X3D_MIN_CHIPSET: &str = "5.01.03.005";

// ── Pure: memory (EXPO/XMP) ─────────────────────────────────
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemModule {
    pub smbios_type: u32, // 26 = DDR4, 34 = DDR5
    pub speed: u32,       // rated (SPD/JEDEC) MT/s
    pub configured: u32,  // running MT/s
}

/// "likely_off" (running at a JEDEC base speed) | "on" (configured above the
/// rated JEDEC speed ⇒ an EXPO/XMP profile is active) | "ok" | "unknown".
pub fn expo_verdict(mods: &[MemModule]) -> &'static str {
    let live: Vec<&MemModule> = mods.iter().filter(|m| m.configured >= 1000).collect();
    let Some(slowest) = live.iter().min_by_key(|m| m.configured) else {
        return "unknown";
    };
    if live.iter().all(|m| m.speed > 0 && m.configured > m.speed) {
        return "on";
    }
    match slowest.smbios_type {
        34 if slowest.configured <= 5600 => "likely_off",
        26 if slowest.configured <= 2666 => "likely_off",
        34 | 26 => "ok",
        _ => "unknown",
    }
}

fn parse_mem_modules(v: &Value) -> Vec<MemModule> {
    let arr: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![v],
        _ => vec![],
    };
    let num = |o: &Value, k: &str| o.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    arr.into_iter()
        .map(|o| MemModule { smbios_type: num(o, "t"), speed: num(o, "s"), configured: num(o, "c") })
        .collect()
}

// ── Pure: BCD timer overrides ────────────────────────────────
/// The only BCD elements this module reads or removes. Never set by GridLock.
pub const BCD_TIMER_ELEMENTS: [&str; 3] = ["useplatformclock", "useplatformtick", "disabledynamictick"];

/// Pull the timer-override elements out of `bcdedit /enum {current}` output.
/// Element names are not localised; the values may be ("Yes"/"Ja"…).
pub fn parse_bcd_timer(out: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for line in out.lines() {
        let mut it = line.split_whitespace();
        let Some(k) = it.next() else { continue };
        let k = k.to_ascii_lowercase();
        if BCD_TIMER_ELEMENTS.contains(&k.as_str()) {
            found.push((k, it.collect::<Vec<_>>().join(" ")));
        }
    }
    found
}

/// Map a captured bcdedit boolean back to an argument bcdedit accepts.
fn bcd_bool_arg(v: &str) -> Option<&'static str> {
    match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" | "1" => Some("yes"),
        "no" | "false" | "off" | "0" => Some("no"),
        _ => None,
    }
}

// ── Pure: PnP memory descriptors (Resizable BAR) ─────────────
/// Length of a MEM_DES / MEM_LARGE_DES (both packed: count u32, type u32,
/// base u64 @8, end u64 @16 — end inclusive).
pub fn mem_des_len(b: &[u8]) -> Option<u64> {
    if b.len() < 24 {
        return None;
    }
    let base = u64::from_le_bytes(b[8..16].try_into().ok()?);
    let end = u64::from_le_bytes(b[16..24].try_into().ok()?);
    (end >= base).then(|| end - base + 1)
}

const MIB: u64 = 1024 * 1024;

/// A BAR above 256 MiB means Resizable BAR / Smart Access Memory is active.
pub fn rebar_verdict(largest_bar: Option<u64>) -> &'static str {
    match largest_bar {
        Some(n) if n > 256 * MIB => "on",
        Some(_) => "off",
        None => "unknown",
    }
}

// ── Pure: per-game V-Cache preference names ──────────────────
/// Strict exe-name check for the per-app preference: a bare file name only
/// (no path, no wildcard, no quotes), ending in .exe, ≤ 64 chars.
pub fn valid_exe_name(s: &str) -> bool {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    (5..=64).contains(&s.len())
        && lower.ends_with(".exe")
        && lower != ".exe"
        && !s.starts_with('.')
        && !s.contains("..")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '+'))
}

/// Prefix of the Preferences\App subkeys GridLock creates. Only these can be
/// removed from GridLock — entries made by AMD tools or by hand are listed but
/// left alone.
const APP_PREFIX: &str = "GridLock_";

/// Subkey name for an exe: "GridLock_" + the lower-cased stem with anything
/// that isn't [a-z0-9_-] turned into '_'.
pub fn app_key_name(exe: &str) -> String {
    let stem = exe.trim();
    let stem = &stem[..stem.len().saturating_sub(4)];
    let clean: String = stem
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!("{APP_PREFIX}{clean}")
}

fn valid_app_key_name(name: &str) -> bool {
    name.len() > APP_PREFIX.len()
        && name.len() <= 80
        && name.starts_with(APP_PREFIX)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ── Pure: power scheme classification ────────────────────────
pub fn scheme_class(guid: &str, name: &str) -> &'static str {
    let g = guid.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    if g == crate::powercore::SCHEME_BALANCED {
        "balanced"
    } else if g == crate::powercore::SCHEME_ULTIMATE
        || g == crate::powercore::SCHEME_GRIDLOCK_ULTIMATE
        || n.contains("ultimate")
    {
        "ultimate"
    } else if n.contains("ryzen") {
        "ryzen" // legacy "AMD Ryzen Balanced/High Performance" plan
    } else if g == crate::powercore::SCHEME_HIGH_PERF || n.contains("high performance") {
        "high"
    } else {
        "other"
    }
}

// ═════════════════ Native probes ═════════════════

const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const CPMINCORES: &str = "0cc5b647-c1df-4637-891a-dec35c318583";
const PERFBOOSTMODE: &str = "be337238-0d82-4146-a960-4f3749d470c7";
const IDLEDISABLE: &str = "5d76a2ca-e8c0-402f-a133-2158492d58ad";

const VCACHE_SVC_KEY: &str = "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\amd3dvcache";
const VCACHE_PREFS: &str = "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\amd3dvcache\\Preferences";
const VCACHE_APPS: &str = "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\amd3dvcache\\Preferences\\App";
const GAMEBAR_KEY: &str = "HKCU:\\Software\\Microsoft\\GameBar";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dword(key: &str, name: &str) -> Option<u32> {
    match crate::restore::reg_read_raw(key, name) {
        Some(RegValue::Dword(v)) => Some(v),
        _ => None,
    }
}

fn string(key: &str, name: &str) -> Option<String> {
    match crate::restore::reg_read_raw(key, name) {
        Some(RegValue::Sz(s)) => Some(s),
        _ => None,
    }
}

fn key_exists(key: &str) -> bool {
    crate::restore::reg_subkey_names(key).is_some()
}

/// SCM state of a service: "running" | "stopped" | "starting" | "stopping" |
/// "paused" | "not_installed" | "unknown".
fn service_state(name: &str) -> &'static str {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SERVICE_STATUS,
    };
    if !key_exists(&format!("HKLM:\\SYSTEM\\CurrentControlSet\\Services\\{name}")) {
        return "not_installed";
    }
    const SC_MANAGER_CONNECT: u32 = 0x0001;
    const SERVICE_QUERY_STATUS: u32 = 0x0004;
    let n = wide(name);
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
            return "unknown";
        };
        let state = match OpenServiceW(scm, PCWSTR(n.as_ptr()), SERVICE_QUERY_STATUS) {
            Ok(svc) => {
                let mut st = SERVICE_STATUS::default();
                let s = if QueryServiceStatus(svc, &mut st).is_ok() {
                    match st.dwCurrentState.0 {
                        1 => "stopped",
                        2 => "starting",
                        3 => "stopping",
                        4 => "running",
                        5 | 6 | 7 => "paused",
                        _ => "unknown",
                    }
                } else {
                    "unknown"
                };
                let _ = CloseServiceHandle(svc);
                s
            }
            Err(_) => "unknown",
        };
        let _ = CloseServiceHandle(scm);
        state
    }
}

fn start_service(name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{CloseServiceHandle, OpenSCManagerW, OpenServiceW, StartServiceW};
    const SC_MANAGER_CONNECT: u32 = 0x0001;
    const SERVICE_START: u32 = 0x0010;
    const SERVICE_QUERY_STATUS: u32 = 0x0004;
    let n = wide(name);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("Service manager unavailable: {e}"))?;
        let res = match OpenServiceW(scm, PCWSTR(n.as_ptr()), SERVICE_START | SERVICE_QUERY_STATUS) {
            Ok(svc) => {
                let r = StartServiceW(svc, None).map_err(|e| format!("Couldn't start {name}: {e}"));
                let _ = CloseServiceHandle(svc);
                r
            }
            Err(e) => Err(format!("Couldn't open {name}: {e}")),
        };
        let _ = CloseServiceHandle(scm);
        res
    }
}

/// Instance ids of present devices under the ACPI enumerator.
fn acpi_device_present(hwid_prefix: &str) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceInstanceIdW, DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA,
    };
    let enumerator = wide("ACPI");
    let want = hwid_prefix.to_ascii_uppercase();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(None, PCWSTR(enumerator.as_ptr()), None, DIGCF_ALLCLASSES | DIGCF_PRESENT) else {
            return false;
        };
        let mut found = false;
        let mut i = 0u32;
        loop {
            let mut dd: SP_DEVINFO_DATA = std::mem::zeroed();
            dd.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut dd).is_err() {
                break;
            }
            i += 1;
            let mut idb = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(set, &dd, Some(&mut idb), None).is_err() {
                continue;
            }
            let n = idb.iter().position(|&c| c == 0).unwrap_or(idb.len());
            if String::from_utf16_lossy(&idb[..n]).to_ascii_uppercase().starts_with(&want) {
                found = true;
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        found
    }
}

/// Largest memory range (bytes) allocated to a PnP device — what Device Manager
/// shows under Resources. Vendor-neutral, no driver or ADLX needed.
fn largest_bar(instance: &str) -> Option<u64> {
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Free_Log_Conf_Handle, CM_Free_Res_Des_Handle, CM_Get_First_Log_Conf, CM_Get_Next_Res_Des,
        CM_Get_Res_Des_Data, CM_Get_Res_Des_Data_Size, CM_Locate_DevNodeW, ALLOC_LOG_CONF,
        CM_LOCATE_DEVNODE_NORMAL, ResType_Mem, ResType_MemLarge,
    };
    let id = wide(instance);
    let mut best: Option<u64> = None;
    unsafe {
        let mut devinst = 0u32;
        if CM_Locate_DevNodeW(&mut devinst, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL).0 != 0 {
            return None;
        }
        let mut lc = 0usize;
        if CM_Get_First_Log_Conf(Some(&mut lc), devinst, ALLOC_LOG_CONF).0 != 0 {
            return None;
        }
        for rtype in [ResType_Mem, ResType_MemLarge] {
            let mut cur = lc;
            loop {
                let mut next = 0usize;
                if CM_Get_Next_Res_Des(&mut next, cur, rtype, None, 0).0 != 0 {
                    break;
                }
                if cur != lc {
                    let _ = CM_Free_Res_Des_Handle(cur);
                }
                cur = next;
                let mut size = 0u32;
                if CM_Get_Res_Des_Data_Size(&mut size, cur, 0).0 != 0 || size < 24 {
                    continue;
                }
                let mut buf = vec![0u8; size as usize];
                if CM_Get_Res_Des_Data(cur, buf.as_mut_ptr() as *mut _, size, 0).0 != 0 {
                    continue;
                }
                if let Some(len) = mem_des_len(&buf) {
                    best = Some(best.map_or(len, |b| b.max(len)));
                }
            }
            if cur != lc {
                let _ = CM_Free_Res_Des_Handle(cur);
            }
        }
        let _ = CM_Free_Log_Conf_Handle(lc);
    }
    best
}

/// Friendly name of a power scheme (PowerReadFriendlyName, UTF-16).
fn scheme_name(guid: &str) -> String {
    use windows::Win32::System::Power::PowerReadFriendlyName;
    let Some(g) = crate::powercore::parse_guid(guid) else { return String::new() };
    unsafe {
        let mut size = 0u32;
        let _ = PowerReadFriendlyName(None, Some(&g), None, None, None, &mut size);
        if size == 0 || size > 4096 {
            return String::new();
        }
        let mut buf = vec![0u8; size as usize];
        if PowerReadFriendlyName(None, Some(&g), None, None, Some(buf.as_mut_ptr()), &mut size).0 != 0 {
            return String::new();
        }
        let units: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }
}

/// Windows' own default for a processor setting on this scheme's personality
/// (falls back to the Balanced personality). None if neither resolves.
fn default_index(scheme: &str, setting: &str) -> Option<u32> {
    use windows::Win32::System::Power::PowerReadACDefaultIndex;
    let sub = crate::powercore::parse_guid(SUB_PROCESSOR)?;
    let set = crate::powercore::parse_guid(setting)?;
    for personality in [scheme, crate::powercore::SCHEME_BALANCED] {
        let Some(p) = crate::powercore::parse_guid(personality) else { continue };
        let mut v = 0u32;
        if unsafe { PowerReadACDefaultIndex(None, &p, Some(&sub), &set, &mut v) } == 0 {
            return Some(v);
        }
    }
    None
}

fn os_build() -> (u32, u32) {
    const CV: &str = "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = string(CV, "CurrentBuildNumber").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let ubr = dword(CV, "UBR").unwrap_or(0);
    (build, ubr)
}

/// "AMD Chipset Software" DisplayVersion from the Uninstall keys (64- and 32-bit views).
fn chipset_version() -> Option<String> {
    for root in [
        "HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        "HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
    ] {
        for sub in crate::restore::reg_subkey_names(root).unwrap_or_default() {
            let key = format!("{root}\\{sub}");
            let Some(name) = string(&key, "DisplayName") else { continue };
            if name.to_ascii_lowercase().contains("amd chipset software") {
                if let Some(v) = string(&key, "DisplayVersion") {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn radeon_software_exe() -> Option<std::path::PathBuf> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    ["RadeonSoftware.exe", "RadeonSettings.exe"]
        .iter()
        .map(|exe| std::path::Path::new(&pf).join("AMD\\CNext\\CNext").join(exe))
        .find(|p| p.is_file())
}

fn game_mode_on() -> bool {
    // Absent = Windows default = on.
    dword(GAMEBAR_KEY, "AutoGameModeEnabled").map_or(true, |v| v != 0)
}

/// Xbox Game Bar package version for the current user ("" = not installed,
/// None = couldn't tell).
fn game_bar_version() -> Option<String> {
    let (out, _, ok) = crate::util::ps(
        "$p = Get-AppxPackage -Name Microsoft.XboxGamingOverlay -ErrorAction SilentlyContinue | Select-Object -First 1; \
         if ($p) { 'v=' + $p.Version } else { 'v=' }",
    );
    if !ok {
        return None;
    }
    out.lines().find_map(|l| l.trim().strip_prefix("v=").map(|v| v.trim().to_string()))
}

struct PowerState {
    scheme: String,
    name: String,
    class: &'static str,
    cpmincores: Option<u32>,
    cpmincores_default: Option<u32>,
    boost_ac: Option<u32>,
    boost_dc: Option<u32>,
    idle_ac: Option<u32>,
    idle_dc: Option<u32>,
}

fn power_state() -> Option<PowerState> {
    use crate::power::read_index_in;
    let scheme = crate::power::get_active_scheme()?;
    let name = scheme_name(&scheme);
    Some(PowerState {
        class: scheme_class(&scheme, &name),
        cpmincores: read_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, true),
        cpmincores_default: default_index(&scheme, CPMINCORES),
        boost_ac: read_index_in(&scheme, SUB_PROCESSOR, PERFBOOSTMODE, true),
        boost_dc: read_index_in(&scheme, SUB_PROCESSOR, PERFBOOSTMODE, false),
        idle_ac: read_index_in(&scheme, SUB_PROCESSOR, IDLEDISABLE, true),
        idle_dc: read_index_in(&scheme, SUB_PROCESSOR, IDLEDISABLE, false),
        name,
        scheme,
    })
}

/// Parking counts as blocked when the floor is 100% and Windows' own default
/// for this plan is lower (if the default is itself 100, it's stock).
fn parking_blocked(p: &PowerState) -> bool {
    matches!(p.cpmincores, Some(v) if v >= 100) && p.cpmincores_default.map_or(true, |d| d < 100)
}

fn power_json(p: &Option<PowerState>, x3d: X3dKind, zen: Option<u8>) -> Value {
    let Some(p) = p else {
        return json!({ "ok": false, "error": "No active power scheme could be read" });
    };
    let mut issues: Vec<Value> = Vec::new();
    if p.boost_ac == Some(0) || p.boost_dc == Some(0) {
        issues.push(json!({ "id": "boost", "severity": "bad",
            "title": "Processor boost is turned off in this power plan",
            "detail": "Boost mode 0 stops Precision Boost entirely, so the CPU never runs above base clock. Some tweak tools set it by mistake." }));
    }
    if p.idle_ac == Some(1) || p.idle_dc == Some(1) {
        issues.push(json!({ "id": "idle", "severity": "bad",
            "title": "Processor idle (C-states) is disabled",
            "detail": "Precision Boost relies on idle cores sleeping to give the busy ones more clock. With idle disabled, single-core boost drops and idle temperature rises sharply." }));
    }
    if p.class == "ryzen" && zen.map_or(true, |z| z >= 2) {
        issues.push(json!({ "id": "balanced", "severity": "warn",
            "title": format!("Legacy \"{}\" plan is active", p.name),
            "detail": "AMD stopped shipping the Ryzen power plans with Zen 2 chipset drivers; their guidance is the Windows Balanced plan." }));
    }
    if x3d == X3dKind::DualCcd {
        if matches!(p.class, "high" | "ultimate") {
            issues.push(json!({ "id": "balanced", "severity": "bad",
                "title": "High/Ultimate Performance plan on a dual-CCD X3D CPU",
                "detail": "These plans stop Windows parking the frequency CCD, so AMD's V-Cache optimizer can't keep games on the cache CCD. AMD recommends Balanced." }));
        }
        if parking_blocked(p) {
            issues.push(json!({ "id": "parking", "severity": "bad",
                "title": "Core parking is disabled",
                "detail": "AMD's V-Cache optimizer works by parking the frequency CCD while a game runs. With parking off it can't, which costs performance in cache-sensitive games." }));
        }
    }
    json!({
        "ok": true,
        "scheme_guid": p.scheme,
        "scheme_name": p.name,
        "scheme_class": p.class,
        "cpmincores": p.cpmincores,
        "cpmincores_default": p.cpmincores_default,
        "boost_mode": p.boost_ac,
        "idle_disabled": p.idle_ac.map(|v| v == 1),
        "issues": issues,
    })
}

fn vcache_apps() -> Vec<Value> {
    let mut out = Vec::new();
    let Some(subs) = crate::restore::reg_subkey_names(VCACHE_APPS) else { return out };
    for sub in subs {
        let key = format!("{VCACHE_APPS}\\{sub}");
        out.push(json!({
            "key_name": sub,
            "ends_with": string(&key, "EndsWith"),
            "type": dword(&key, "Type"),
            "gridlock": sub.starts_with(&APP_PREFIX.to_ascii_lowercase()),
        }));
    }
    out
}

// ═════════════════ Commands ═════════════════

/// CPU tab snapshot: identification, X3D optimizer health, power-plan health.
#[tauri::command]
pub async fn amd_cpu_status() -> Value {
    crate::util::blocking(amd_cpu_status_sync).await
}

fn amd_cpu_status_sync() -> Value {
    let cpu = crate::power::cpu_name();
    let x3d = x3d_kind(&cpu);
    let zen = zen_gen(&cpu);
    let power = power_state();
    let elevated = crate::regcore::is_elevated();
    let chipset = chipset_version();

    let vcache = if x3d == X3dKind::DualCcd {
        let device = acpi_device_present("ACPI\\AMDI0101");
        let svc = service_state("amd3dvcacheSvc");
        let drv = service_state("amd3dvcache");
        let gamebar = game_bar_version();
        let gamemode = game_mode_on();
        let prefs_present = key_exists(VCACHE_SVC_KEY);
        let default_type = dword(VCACHE_PREFS, "DefaultType");
        let chipset_ok = chipset.as_deref().and_then(|v| version_ge(v, X3D_MIN_CHIPSET));
        let balanced = power.as_ref().map(|p| p.class == "balanced");
        let parking_ok = power.as_ref().map(|p| !parking_blocked(p));
        let checks = vec![
            json!({ "id": "device", "label": "V-Cache Performance Optimizer device (ACPI\\AMDI0101)",
                    "ok": device, "value": if device { "present" } else { "not found" },
                    "fix": if device { Value::Null } else { json!("Install the latest AMD chipset driver, then reboot.") } }),
            json!({ "id": "service", "label": "amd3dvcacheSvc service", "ok": svc == "running", "value": svc,
                    "fix": match svc { "running" => Value::Null, "not_installed" => json!("Install the latest AMD chipset driver."), _ => json!("Start the service (needs administrator).") } }),
            json!({ "id": "plan", "label": "Windows Balanced power plan", "ok": balanced,
                    "value": power.as_ref().map(|p| p.name.clone()),
                    "fix": if balanced == Some(true) { Value::Null } else { json!("Switch to Balanced.") } }),
            json!({ "id": "parking", "label": "Core parking allowed", "ok": parking_ok,
                    "value": power.as_ref().and_then(|p| p.cpmincores).map(|v| format!("{v}% minimum unparked")),
                    "fix": if parking_ok == Some(false) { json!("Put the parking floor back to the Windows default.") } else { Value::Null } }),
            json!({ "id": "gamemode", "label": "Game Mode on", "ok": gamemode, "value": if gamemode { "on" } else { "off" },
                    "fix": if gamemode { Value::Null } else { json!("Turn Game Mode back on.") } }),
            json!({ "id": "gamebar", "label": "Xbox Game Bar installed", "ok": gamebar.as_deref().map(|v| !v.is_empty()),
                    "value": gamebar.as_deref().map(|v| if v.is_empty() { "not installed".to_string() } else { format!("v{v}") }),
                    "fix": if gamebar.as_deref().map_or(false, |v| !v.is_empty()) { Value::Null } else { json!("Install Xbox Game Bar from the Microsoft Store — it is how Windows tells the optimizer a game is running.") } }),
            json!({ "id": "chipset", "label": format!("AMD chipset driver ≥ {X3D_MIN_CHIPSET}"), "ok": chipset_ok,
                    "value": chipset.clone().unwrap_or_else(|| "not found".into()),
                    "fix": if chipset_ok == Some(true) { Value::Null } else { json!("Install the current AMD chipset driver from amd.com.") } }),
        ];
        json!({
            "device_present": device,
            "service": svc,
            "driver": drv,
            "game_mode": gamemode,
            "game_bar_version": gamebar,
            "prefs_available": prefs_present,
            "default_type": default_type,
            "apps": vcache_apps(),
            "checks": checks,
        })
    } else {
        Value::Null
    };

    json!({
        "ok": true,
        "cpu_name": cpu,
        "x3d": x3d.as_str(),
        "zen": zen,
        "elevated": elevated,
        "chipset_version": chipset,
        "power": power_json(&power, x3d, zen),
        "vcache": vcache,
    })
}

fn capture_power(id: &str, label: &str, scheme: &str, setting: &str) -> Result<(), String> {
    let (Some(ac), Some(dc)) = (
        crate::power::read_index_in(scheme, SUB_PROCESSOR, setting, true),
        crate::power::read_index_in(scheme, SUB_PROCESSOR, setting, false),
    ) else {
        return Err("Couldn't read the current setting to back it up — nothing changed.".into());
    };
    crate::restore::capture(
        id,
        label,
        RestoreTarget::PowerValueIndex {
            scheme_guid: Some(scheme.to_string()),
            sub_guid: SUB_PROCESSOR.into(),
            setting_guid: setting.into(),
            original_ac: ac,
            original_dc: dc,
        },
        false,
    )
    .map_err(|e| crate::restore::not_saved(&e))
}

const REPAIR_ID: &str = "amd_power_repair";
const REPAIR_LABEL: &str = "AMD power-plan repair";

fn repair_one(id: &str) -> Result<String, String> {
    let p = power_state().ok_or("No active power scheme")?;
    let scheme = p.scheme.clone();
    match id {
        "boost" => {
            capture_power(REPAIR_ID, REPAIR_LABEL, &scheme, PERFBOOSTMODE)?;
            // Windows' default for this plan (Aggressive on the stock plans);
            // never 0, which is the fault being repaired.
            let v = default_index(&scheme, PERFBOOSTMODE).filter(|&d| d != 0).unwrap_or(1);
            for (ac, cur) in [(true, p.boost_ac), (false, p.boost_dc)] {
                if cur == Some(0) {
                    crate::power::write_index_in(&scheme, SUB_PROCESSOR, PERFBOOSTMODE, ac, v)?;
                }
            }
            Ok(format!("Processor boost restored (mode {v})"))
        }
        "idle" => {
            capture_power(REPAIR_ID, REPAIR_LABEL, &scheme, IDLEDISABLE)?;
            for (ac, cur) in [(true, p.idle_ac), (false, p.idle_dc)] {
                if cur == Some(1) {
                    crate::power::write_index_in(&scheme, SUB_PROCESSOR, IDLEDISABLE, ac, 0)?;
                }
            }
            Ok("Processor idle states re-enabled".into())
        }
        "parking" => {
            if !parking_blocked(&p) {
                return Ok("Core parking already allowed".into());
            }
            capture_power(REPAIR_ID, REPAIR_LABEL, &scheme, CPMINCORES)?;
            let v = p.cpmincores_default.filter(|&d| d < 100).unwrap_or(0);
            crate::power::write_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, true, v)?;
            let _ = crate::power::write_index_in(&scheme, SUB_PROCESSOR, CPMINCORES, false, v);
            Ok(format!("Core parking floor back to {v}%"))
        }
        "balanced" => {
            if p.class == "balanced" {
                return Ok("Balanced is already active".into());
            }
            crate::restore::capture(
                REPAIR_ID,
                REPAIR_LABEL,
                RestoreTarget::PowerActiveScheme { original_guid: scheme },
                false,
            )
            .map_err(|e| crate::restore::not_saved(&e))?;
            crate::power::set_active_scheme(crate::powercore::SCHEME_BALANCED)?;
            Ok("Switched to the Windows Balanced plan".into())
        }
        _ => Err("Unknown repair".into()),
    }
}

/// One power-plan repair by id ("boost" | "idle" | "parking" | "balanced").
/// The original value/scheme is captured to Restore Points first.
#[tauri::command]
pub async fn amd_power_repair(id: String) -> Value {
    crate::util::blocking(move || match repair_one(&id) {
        Ok(msg) => json!({ "ok": true, "msg": msg }),
        Err(e) => json!({ "ok": false, "error": e }),
    })
    .await
}

fn set_game_mode_on() -> Result<(), String> {
    crate::regcore::check(GAMEBAR_KEY, "AutoGameModeEnabled").map_err(|d| d.message().to_string())?;
    // Same restore id as the Game Mode switch on the other panels: ids are per
    // registry value, so one undo covers it wherever it was changed.
    write_captured("gamemode", "Windows Game Mode", &[(GAMEBAR_KEY, "AutoGameModeEnabled", "1", "dword")])
}

/// AMD's recommended setup for dual-CCD X3D in one go: Balanced plan, parking
/// allowed, Game Mode on, optimizer service started. Every change is captured
/// first; steps that are already fine are skipped. Game Bar can't be installed
/// from here — the result says so and the UI links the Store page.
#[tauri::command]
pub async fn amd_x3d_apply_recommended() -> Value {
    crate::util::blocking(|| {
        if x3d_kind(&crate::power::cpu_name()) != X3dKind::DualCcd {
            return json!({ "ok": false, "error": "This setup only applies to dual-CCD X3D processors." });
        }
        let mut steps: Vec<Value> = Vec::new();
        let mut failed = 0;
        for id in ["balanced", "parking"] {
            match repair_one(id) {
                Ok(m) => steps.push(json!({ "step": id, "ok": true, "msg": m })),
                Err(e) => { failed += 1; steps.push(json!({ "step": id, "ok": false, "msg": e })) }
            }
        }
        if !game_mode_on() {
            match set_game_mode_on() {
                Ok(()) => steps.push(json!({ "step": "gamemode", "ok": true, "msg": "Game Mode turned on" })),
                Err(e) => { failed += 1; steps.push(json!({ "step": "gamemode", "ok": false, "msg": e })) }
            }
        }
        if service_state("amd3dvcacheSvc") == "stopped" {
            if crate::regcore::is_elevated() {
                match start_service("amd3dvcacheSvc") {
                    Ok(()) => steps.push(json!({ "step": "service", "ok": true, "msg": "V-Cache optimizer service started" })),
                    Err(e) => { failed += 1; steps.push(json!({ "step": "service", "ok": false, "msg": e })) }
                }
            } else {
                failed += 1;
                steps.push(json!({ "step": "service", "ok": false, "needs_admin": true,
                    "msg": "Starting the V-Cache service needs administrator — restart GridLock as administrator." }));
            }
        }
        let gamebar_missing = game_bar_version().map_or(false, |v| v.is_empty());
        json!({ "ok": failed == 0, "steps": steps, "game_bar_missing": gamebar_missing,
                "error": if failed == 0 { String::new() } else { format!("{failed} step(s) failed") } })
    })
    .await
}

/// Start the stopped V-Cache optimizer service (admin). Starting a stopped
/// service AMD installed set to start is the documented fix when it fails to
/// load after an install; nothing else about the service is changed.
#[tauri::command]
pub async fn amd_vcache_start_service() -> Value {
    crate::util::blocking(|| {
        if !crate::regcore::is_elevated() {
            return json!({ "ok": false, "needs_admin": true, "error": "Starting a service needs administrator — restart GridLock as administrator." });
        }
        match service_state("amd3dvcacheSvc") {
            "running" => json!({ "ok": true, "msg": "Already running" }),
            "not_installed" => json!({ "ok": false, "error": "The V-Cache optimizer service isn't installed — install the AMD chipset driver." }),
            _ => match start_service("amd3dvcacheSvc") {
                Ok(()) => {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    json!({ "ok": true, "msg": format!("Service is {}", service_state("amd3dvcacheSvc")) })
                }
                Err(e) => json!({ "ok": false, "error": e }),
            },
        }
    })
    .await
}

/// Gate for every Preferences write: dual-CCD X3D, the driver's service key
/// exists (never create a phantom service key), and regcore admits the write.
fn vcache_write_gate(key: &str, name: &str) -> Result<(), Value> {
    if x3d_kind(&crate::power::cpu_name()) != X3dKind::DualCcd {
        return Err(json!({ "ok": false, "error": "Only dual-CCD X3D processors have a V-Cache CCD preference." }));
    }
    if !key_exists(VCACHE_SVC_KEY) {
        return Err(json!({ "ok": false, "error": "AMD's V-Cache driver isn't installed (no amd3dvcache service) — install the AMD chipset driver first." }));
    }
    crate::regcore::check(key, name).map_err(|d| {
        json!({ "ok": false, "error": d.message(), "needs_admin": d == crate::regcore::Denied::NeedsAdmin })
    })
}

/// Write `(key, name, value, kind)` values under one restore id: every original
/// is read and saved to Restore Points first, and if any of that fails nothing
/// is written at all (no half-applied entry).
fn write_captured(id: &str, label: &str, writes: &[(&str, &str, &str, &str)]) -> Result<(), String> {
    crate::restore::change_with_backup(
        || {
            writes
                .iter()
                .map(|&(key, name, _, _)| Ok((key, name, crate::restore::reg_read_original(key, name)?)))
                .collect::<Result<Vec<_>, String>>()
        },
        |originals| {
            for (key, name, original) in originals {
                let target = RestoreTarget::Registry { key: key.into(), name: name.into(), original };
                crate::restore::capture(id, label, target, false)?;
            }
            Ok(())
        },
        || {
            for &(key, name, value, kind) in writes {
                crate::regcore::write_value(key, name, value, kind)?;
            }
            Ok(())
        },
    )
}

/// DefaultType: 0 = prefer the frequency CCD (AMD default), 1 = prefer the
/// cache CCD for everything. Undocumented AMD interface; captured for restore.
#[tauri::command]
pub async fn amd_vcache_set_default(prefer_cache: bool) -> Value {
    crate::util::blocking(move || {
        if let Err(e) = vcache_write_gate(VCACHE_PREFS, "DefaultType") {
            return e;
        }
        let v = if prefer_cache { "1" } else { "0" };
        match write_captured("amd_vcache_default", "V-Cache default CCD preference", &[(VCACHE_PREFS, "DefaultType", v, "dword")]) {
            Ok(()) => json!({ "ok": true, "default_type": dword(VCACHE_PREFS, "DefaultType") }),
            Err(e) => json!({ "ok": false, "error": e }),
        }
    })
    .await
}

/// Add a per-game "prefer the V-Cache CCD" entry: Preferences\App\GridLock_<stem>
/// with EndsWith = exe name, Type = 1. Both values captured (absent ⇒ restore deletes).
#[tauri::command]
pub async fn amd_vcache_app_add(exe: String) -> Value {
    crate::util::blocking(move || {
        let exe = exe.trim().to_string();
        if !valid_exe_name(&exe) {
            return json!({ "ok": false, "error": "Enter just the game's file name, like game.exe (letters, digits, spaces, . _ - ( ) + only)." });
        }
        let key_name = app_key_name(&exe);
        if !valid_app_key_name(&key_name) {
            return json!({ "ok": false, "error": "That file name can't be used." });
        }
        let key = format!("{VCACHE_APPS}\\{key_name}");
        if let Err(e) = vcache_write_gate(&key, "EndsWith") {
            return e;
        }
        let id = format!("amd_vcache_app_{}", key_name.to_ascii_lowercase());
        let label = format!("V-Cache preference: {exe}");
        // Both values are backed up before either is written.
        if let Err(e) = write_captured(&id, &label, &[(&key, "EndsWith", &exe, "string"), (&key, "Type", "1", "dword")]) {
            return json!({ "ok": false, "error": e });
        }
        json!({ "ok": true, "key_name": key_name, "apps": vcache_apps() })
    })
    .await
}

/// Remove a GridLock-created per-game entry (values, then the empty subkey).
/// Entries not prefixed GridLock_ belong to AMD tools or the user and are refused.
#[tauri::command]
pub async fn amd_vcache_app_remove(key_name: String) -> Value {
    crate::util::blocking(move || {
        let key_name = key_name.trim().to_string();
        // reg_subkey_names lower-cases, so accept any casing of our prefix.
        let canon = if key_name.to_ascii_lowercase().starts_with(&APP_PREFIX.to_ascii_lowercase()) {
            format!("{APP_PREFIX}{}", &key_name[APP_PREFIX.len()..])
        } else {
            key_name.clone()
        };
        if !valid_app_key_name(&canon) {
            return json!({ "ok": false, "error": "Only entries GridLock added can be removed here." });
        }
        let key = format!("{VCACHE_APPS}\\{canon}");
        if let Err(e) = vcache_write_gate(&key, "EndsWith") {
            return e;
        }
        // Undo through the restore manifest first: it puts back whatever was
        // there before (normally nothing ⇒ the values are deleted) and drops the
        // entry. Without a manifest entry (captured on another machine/session
        // that was cleared), delete the two values directly.
        let restored = crate::restore::restore_one_sync(format!("amd_vcache_app_{}", canon.to_ascii_lowercase()));
        if restored.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            for name in ["EndsWith", "Type"] {
                if let Err(e) = crate::regcore::delete_value(&key, name) {
                    return json!({ "ok": false, "error": e });
                }
            }
        }
        // Drop the subkey if it is now empty. RegDeleteKeyW refuses a key that
        // has subkeys, and we only call it once both values are gone.
        if crate::restore::reg_read_raw(&key, "EndsWith").is_none() && crate::restore::reg_read_raw(&key, "Type").is_none() {
            if let Ok((root, w)) = crate::regcore::native_key(&key) {
                unsafe {
                    let _ = windows::Win32::System::Registry::RegDeleteKeyW(root, windows::core::PCWSTR(w.as_ptr()));
                }
            }
        }
        json!({ "ok": true, "apps": vcache_apps() })
    })
    .await
}

/// Checks tab: Windows branch-prediction update, EXPO/XMP, Memory Integrity,
/// chipset driver, BCD timer overrides. Read-only.
#[tauri::command]
pub async fn amd_checks() -> Value {
    crate::util::blocking(|| {
        let cpu = crate::power::cpu_name();
        let zen = zen_gen(&cpu);
        let (build, ubr) = os_build();
        let elevated = crate::regcore::is_elevated();

        let (out, _, ok) = crate::util::ps(
            "$ErrorActionPreference='SilentlyContinue'; \
             $m = @(Get-CimInstance Win32_PhysicalMemory | ForEach-Object { [pscustomobject]@{ t=[int]$_.SMBIOSMemoryType; s=[int]$_.Speed; c=[int]$_.ConfiguredClockSpeed } }); \
             $dg = Get-CimInstance -Namespace root\\Microsoft\\Windows\\DeviceGuard -ClassName Win32_DeviceGuard; \
             $hv = if ($dg) { if (@($dg.SecurityServicesRunning) -contains 2) { 'running' } elseif (@($dg.SecurityServicesConfigured) -contains 2) { 'configured' } else { 'off' } } else { 'unknown' }; \
             [pscustomobject]@{ mem = $m; hvci = $hv } | ConvertTo-Json -Compress -Depth 4",
        );
        let parsed: Value = if ok { serde_json::from_str(out.trim()).unwrap_or(Value::Null) } else { Value::Null };
        let mods = parse_mem_modules(parsed.get("mem").unwrap_or(&Value::Null));
        let hvci = parsed.get("hvci").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();

        let bcd = if elevated {
            match bcdedit(&["/enum", "{current}"]) {
                Ok(text) => {
                    let found: Vec<Value> = parse_bcd_timer(&text)
                        .into_iter()
                        .map(|(e, v)| json!({ "element": e, "value": v }))
                        .collect();
                    json!({ "readable": true, "elements": found })
                }
                Err(e) => json!({ "readable": false, "error": e }),
            }
        } else {
            json!({ "readable": false, "needs_admin": true })
        };

        json!({
            "ok": true,
            "cpu_name": cpu,
            "zen": zen,
            "os_build": build,
            "os_ubr": ubr,
            "branch_fix": if zen.map_or(false, |z| z >= 3) { branch_fix_status(build, ubr) } else { "not_applicable" },
            "memory": {
                "modules": mods.iter().map(|m| json!({ "type": m.smbios_type, "rated": m.speed, "configured": m.configured })).collect::<Vec<_>>(),
                "verdict": expo_verdict(&mods),
            },
            "hvci": hvci,
            "chipset_version": chipset_version(),
            "bcd": bcd,
            "elevated": elevated,
        })
    })
    .await
}

/// Graphics tab: Resizable BAR per discrete GPU (PnP resources) and whether
/// AMD Software (Adrenalin) is installed. Read-only.
#[tauri::command]
pub async fn amd_gpu_status() -> Value {
    crate::util::blocking(|| {
        let caps = crate::capability::host_capabilities();
        let gpus: Vec<Value> = caps
            .get("gpus")
            .and_then(|g| g.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|g| g.get("is_dgpu").and_then(|v| v.as_bool()).unwrap_or(false))
            .map(|g| {
                let inst = g.get("instance").and_then(|v| v.as_str()).unwrap_or("");
                let bar = largest_bar(inst);
                json!({
                    "name": g.get("name"),
                    "vendor": g.get("vendor"),
                    "largest_bar_mib": bar.map(|b| b / MIB),
                    "rebar": rebar_verdict(bar),
                })
            })
            .collect();
        json!({ "ok": true, "gpus": gpus, "radeon_software": radeon_software_exe().is_some() })
    })
    .await
}

/// Open a fixed destination: AMD Software, the Xbox Game Bar Store page, or the
/// Windows Game Mode settings page. The frontend only sends an id.
#[tauri::command]
pub async fn amd_open(target: String) -> Value {
    crate::util::blocking(move || {
        let uri = match target.as_str() {
            "radeon" => {
                return match radeon_software_exe() {
                    Some(p) => match std::process::Command::new(p).creation_flags(crate::util::NO_WINDOW).spawn() {
                        Ok(_) => json!({ "ok": true }),
                        Err(e) => json!({ "ok": false, "error": e.to_string() }),
                    },
                    None => json!({ "ok": false, "error": "AMD Software: Adrenalin Edition isn't installed." }),
                };
            }
            "gamebar_store" => "ms-windows-store://pdp/?ProductId=9NZKPSTSNW4P",
            "gamemode_settings" => "ms-settings:gaming-gamemode",
            _ => return json!({ "ok": false, "error": "Unknown destination" }),
        };
        let (_, err, ok) = crate::util::ps(&format!("Start-Process '{uri}'"));
        json!({ "ok": ok, "error": err })
    })
    .await
}

// ── BCD timer overrides (removal only) ───────────────────────
fn bcdedit(args: &[&str]) -> Result<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let exe = format!("{root}\\System32\\bcdedit.exe");
    let out = std::process::Command::new(exe)
        .args(args)
        .creation_flags(crate::util::NO_WINDOW)
        .output()
        .map_err(|e| format!("bcdedit failed to start: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { text.trim().to_string() } else { err })
    }
}

/// BitLocker protection on the system drive: "off" | "on" | "none" (feature
/// absent) | "unknown". A BCD change can trigger BitLocker recovery, so removal
/// is refused unless this is "off" or "none".
fn bitlocker_status() -> &'static str {
    let (out, _, _) = crate::util::ps(
        "try { $v = Get-CimInstance -Namespace root\\cimv2\\Security\\MicrosoftVolumeEncryption -ClassName Win32_EncryptableVolume -ErrorAction Stop | Where-Object { $_.DriveLetter -eq $env:SystemDrive } | Select-Object -First 1; \
               if ($v) { 'bl=' + [string]$v.ProtectionStatus } else { 'bl=none' } } \
         catch { if ($_.Exception.NativeErrorCode -eq 'InvalidNamespace') { 'bl=none' } else { 'bl=error' } }",
    );
    match out.lines().find_map(|l| l.trim().strip_prefix("bl=")).unwrap_or("") {
        "0" => "off",
        "1" => "on",
        "none" => "none",
        _ => "unknown",
    }
}

/// Remove one BCD timer override from {current}. Admin only; refused while
/// BitLocker protection is on. The original value is captured so Restore
/// Points can put back exactly what the user had.
#[tauri::command]
pub async fn amd_bcd_remove(element: String) -> Value {
    crate::util::blocking(move || {
        let el = element.trim().to_ascii_lowercase();
        let Some(el) = BCD_TIMER_ELEMENTS.iter().find(|e| **e == el) else {
            return json!({ "ok": false, "error": "Not a timer override GridLock removes" });
        };
        if !crate::regcore::is_elevated() {
            return json!({ "ok": false, "needs_admin": true, "error": "Editing boot settings needs administrator — restart GridLock as administrator." });
        }
        match bitlocker_status() {
            "off" | "none" => {}
            "on" => return json!({ "ok": false, "error": "BitLocker is protecting the system drive. A boot-setting change can trigger a BitLocker recovery prompt, so GridLock won't do it. Suspend BitLocker first (Control Panel → BitLocker → Suspend protection), then try again." }),
            _ => return json!({ "ok": false, "error": "Couldn't confirm BitLocker is off on the system drive, so the boot settings were left alone." }),
        }
        let current = match bcdedit(&["/enum", "{current}"]) {
            Ok(t) => t,
            Err(e) => return json!({ "ok": false, "error": e }),
        };
        let Some((_, value)) = parse_bcd_timer(&current).into_iter().find(|(k, _)| k == el) else {
            return json!({ "ok": true, "msg": format!("{el} isn't set — nothing to remove") });
        };
        if let Err(e) = crate::restore::capture(
            "amd_bcd_timer",
            "Boot timer override",
            RestoreTarget::BcdElement { element: el.to_string(), original: Some(value) },
            true,
        ) {
            return json!({ "ok": false, "error": format!("Couldn't save a restore point, so nothing was changed: {e}") });
        }
        match bcdedit(&["/deletevalue", "{current}", el]) {
            Ok(_) => json!({ "ok": true, "reboot": true, "msg": format!("Removed {el} — restart Windows to apply") }),
            Err(e) => json!({ "ok": false, "error": e }),
        }
    })
    .await
}

/// Restore-manifest revert for a captured BCD timer element (only the three
/// elements above). Puts back the user's own original; absent ⇒ delete.
pub fn bcd_restore(element: &str, original: Option<&str>) -> Result<(), String> {
    let el = element.to_ascii_lowercase();
    if !BCD_TIMER_ELEMENTS.contains(&el.as_str()) {
        return Err(format!("refused: {element} is not a BCD element GridLock manages"));
    }
    match original {
        None => bcdedit(&["/deletevalue", "{current}", &el]).map(|_| ()),
        Some(v) => {
            let arg = bcd_bool_arg(v).ok_or_else(|| format!("couldn't interpret the saved value \"{v}\" — set it back with bcdedit manually"))?;
            bcdedit(&["/set", "{current}", &el, arg]).map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x3d_detection_from_brand_strings() {
        use X3dKind::*;
        for (s, want) in [
            ("AMD Ryzen 9 7950X3D 16-Core Processor", DualCcd),
            ("AMD Ryzen 9 7900X3D 12-Core Processor", DualCcd),
            ("AMD Ryzen 9 9950X3D 16-Core Processor", DualCcd),
            ("AMD Ryzen 9 9900X3D 12-Core Processor", DualCcd),
            ("AMD Ryzen 9 7945HX3D with Radeon Graphics", DualCcd),
            ("AMD Ryzen 9 9955HX3D 16-Core Processor", DualCcd),
            ("AMD Ryzen 9 9950X3D2 16-Core Processor", DualCache),
            ("AMD Ryzen 7 7800X3D 8-Core Processor", SingleCcd),
            ("AMD Ryzen 7 9800X3D 8-Core Processor", SingleCcd),
            ("AMD Ryzen 7 5800X3D 8-Core Processor", SingleCcd),
            ("AMD Ryzen 7 5700X3D 8-Core Processor", SingleCcd),
            ("AMD Ryzen 9 7950X 16-Core Processor", None),
            ("AMD Ryzen 9 9950X 16-Core Processor", None),
            ("Intel(R) Core(TM) i9-14900K", None),
            ("", None),
        ] {
            assert_eq!(x3d_kind(s), want, "{s}");
        }
    }

    #[test]
    fn zen_generation_from_model_numbers() {
        for (s, want) in [
            ("AMD Ryzen 7 1700X Eight-Core Processor", Some(1)),
            ("AMD Ryzen 5 2600 Six-Core Processor", Some(1)),
            ("AMD Ryzen 9 3900X 12-Core Processor", Some(2)),
            ("AMD Ryzen 7 5700U with Radeon Graphics", Some(2)),
            ("AMD Ryzen 7 5800U with Radeon Graphics", Some(3)),
            ("AMD Ryzen 7 5800X3D 8-Core Processor", Some(3)),
            ("AMD Ryzen 7 6800H with Radeon Graphics", Some(3)),
            ("AMD Ryzen 5 7520U with Radeon Graphics", Some(2)),
            ("AMD Ryzen 5 7535HS with Radeon Graphics", Some(3)),
            ("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics", Some(4)),
            ("AMD Ryzen 9 7950X3D 16-Core Processor", Some(4)),
            ("AMD Ryzen 7 8700G w/ Radeon 780M Graphics", Some(4)),
            ("AMD Ryzen 9 9950X 16-Core Processor", Some(5)),
            ("AMD Ryzen AI 9 HX 370 w/ Radeon 890M", Some(5)),
            ("AMD Ryzen Threadripper 7980X 64-Cores", Some(4)),
            ("AMD Ryzen Threadripper 3970X 32-Core Processor", Some(2)),
            ("AMD EPYC 9654 96-Core Processor", None),
            ("Intel(R) Core(TM) i7-9700K", None),
        ] {
            assert_eq!(zen_gen(s), want, "{s}");
        }
    }

    #[test]
    fn branch_fix_by_build() {
        assert_eq!(branch_fix_status(26100, 1), "present");
        assert_eq!(branch_fix_status(26200, 0), "present");
        assert_eq!(branch_fix_status(22631, 4037), "present");
        assert_eq!(branch_fix_status(22621, 4036), "missing");
        assert_eq!(branch_fix_status(22631, 3880), "missing");
        assert_eq!(branch_fix_status(22000, 9999), "missing");
        assert_eq!(branch_fix_status(19045, 5000), "win10");
    }

    #[test]
    fn version_compare() {
        assert_eq!(version_ge("7.01.08.129", X3D_MIN_CHIPSET), Some(true));
        assert_eq!(version_ge("5.01.03.005", X3D_MIN_CHIPSET), Some(true));
        assert_eq!(version_ge("5.01.03.4", X3D_MIN_CHIPSET), Some(false));
        assert_eq!(version_ge("4.11.15.342", X3D_MIN_CHIPSET), Some(false));
        assert_eq!(version_ge("6.0", "5.99.99.99"), Some(true));
        assert_eq!(version_ge("beta", X3D_MIN_CHIPSET), None);
    }

    #[test]
    fn expo_detection() {
        let m = |t, s, c| MemModule { smbios_type: t, speed: s, configured: c };
        assert_eq!(expo_verdict(&[m(34, 4800, 4800), m(34, 4800, 4800)]), "likely_off");
        assert_eq!(expo_verdict(&[m(34, 4800, 6000), m(34, 4800, 6000)]), "on");
        assert_eq!(expo_verdict(&[m(34, 6000, 6000)]), "ok");
        assert_eq!(expo_verdict(&[m(26, 2133, 2133)]), "likely_off");
        assert_eq!(expo_verdict(&[m(26, 3200, 3200)]), "ok");
        assert_eq!(expo_verdict(&[m(26, 2133, 3600)]), "on");
        assert_eq!(expo_verdict(&[]), "unknown");
        assert_eq!(expo_verdict(&[m(34, 4800, 0)]), "unknown");
        assert_eq!(expo_verdict(&[m(24, 1600, 1600)]), "unknown");
    }

    #[test]
    fn mem_json_shapes() {
        let arr: Value = serde_json::from_str(r#"[{"t":34,"s":4800,"c":6000},{"t":34,"s":4800,"c":6000}]"#).unwrap();
        assert_eq!(parse_mem_modules(&arr).len(), 2);
        let one: Value = serde_json::from_str(r#"{"t":26,"s":2133,"c":3200}"#).unwrap();
        assert_eq!(parse_mem_modules(&one), vec![MemModule { smbios_type: 26, speed: 2133, configured: 3200 }]);
        assert!(parse_mem_modules(&Value::Null).is_empty());
    }

    #[test]
    fn bcd_parser_finds_only_timer_elements() {
        let out = "Windows Boot Loader\n-------------------\nidentifier              {current}\n\
                   device                  partition=C:\nuseplatformclock        Yes\n\
                   disabledynamictick      Yes\nnx                      OptIn\n";
        let got = parse_bcd_timer(out);
        assert_eq!(got, vec![("useplatformclock".into(), "Yes".into()), ("disabledynamictick".into(), "Yes".into())]);
        assert!(parse_bcd_timer("identifier {current}\n").is_empty());
        assert_eq!(bcd_bool_arg("Yes"), Some("yes"));
        assert_eq!(bcd_bool_arg("No"), Some("no"));
        assert_eq!(bcd_bool_arg("Ja"), None);
    }

    #[test]
    fn mem_descriptor_length() {
        let mut b = vec![0u8; 40];
        b[8..16].copy_from_slice(&0x7C_0000_0000u64.to_le_bytes());
        b[16..24].copy_from_slice(&(0x7C_0000_0000u64 + 16 * 1024 * MIB - 1).to_le_bytes());
        assert_eq!(mem_des_len(&b), Some(16 * 1024 * MIB));
        assert_eq!(rebar_verdict(mem_des_len(&b)), "on");
        assert_eq!(rebar_verdict(Some(256 * MIB)), "off");
        assert_eq!(rebar_verdict(None), "unknown");
        assert_eq!(mem_des_len(&b[..20]), None);
    }

    #[test]
    fn exe_names_are_strict() {
        for ok in ["cs2.exe", "FortniteClient-Win64-Shipping.exe", "Cyberpunk2077.exe", "game (dx12).exe", "eldenring.EXE"] {
            assert!(valid_exe_name(ok), "{ok}");
        }
        for bad in ["", ".exe", "game", "C:\\Games\\game.exe", "..\\x.exe", "a/b.exe", "*.exe", "game.exe;calc", "gam\"e.exe", "jeu\u{e9}.exe", &"a".repeat(70)] {
            assert!(!valid_exe_name(bad), "{bad}");
        }
        assert_eq!(app_key_name("Cyberpunk2077.exe"), "GridLock_cyberpunk2077");
        assert_eq!(app_key_name("game (dx12).exe"), "GridLock_game__dx12_");
        assert!(valid_app_key_name(&app_key_name("game (dx12).exe")));
        assert!(!valid_app_key_name("SomeoneElse"));
        assert!(!valid_app_key_name("GridLock_..\\x"));
    }

    #[test]
    fn scheme_classification() {
        assert_eq!(scheme_class(crate::powercore::SCHEME_BALANCED, "Balanced"), "balanced");
        assert_eq!(scheme_class(crate::powercore::SCHEME_HIGH_PERF, "High performance"), "high");
        assert_eq!(scheme_class(crate::powercore::SCHEME_GRIDLOCK_ULTIMATE, "Ultimate Performance"), "ultimate");
        assert_eq!(scheme_class("1111", "AMD Ryzen Balanced"), "ryzen");
        assert_eq!(scheme_class("2222", "My plan"), "other");
    }

    // The V-Cache preference keys sit inside the registry allowlist and are not
    // caught by the protected-key deny-list (incl. the per-app "Type" value,
    // which the generic \Services\ start/type rule would otherwise block).
    #[test]
    fn vcache_keys_within_registry_boundary() {
        let app = format!("{VCACHE_APPS}\\GridLock_cs2");
        for (k, n) in [(VCACHE_PREFS, "DefaultType"), (app.as_str(), "EndsWith"), (app.as_str(), "Type")] {
            assert!(crate::regcore::is_allowed(k), "{k}");
            assert!(!crate::watchdog::is_protected_reg_write(k, n), "{k}\\{n}");
        }
        // …but the driver's own service config stays protected.
        assert!(crate::watchdog::is_protected_reg_write(VCACHE_SVC_KEY, "Type"));
        assert!(crate::watchdog::is_protected_reg_write(VCACHE_SVC_KEY, "Start"));
        assert!(crate::watchdog::is_protected_reg_write(&format!("{VCACHE_PREFS}\\Type"), "Start"));
    }
}
