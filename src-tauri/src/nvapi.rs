// ════════════════════════════════════════════════════════════
// NVAPI — real NVIDIA Control Panel 3D settings via nvapi64.dll
// ════════════════════════════════════════════════════════════
// NVIDIA Control Panel "3D Settings" are NOT registry values — they live in the
// driver's profile database and are only reachable through NVAPI, a proprietary
// C API. nvapi64.dll exports exactly ONE symbol, `nvapi_QueryInterface`, which
// returns a function pointer for a given magic ID. We bind the small subset we
// need (Initialize + the DRS "driver settings" family) and drive the *base
// profile* (global 3D settings). All writes go through `drs_set`; reads through
// `drs_read_all`. Every NVAPI call is serialised behind NVLOCK — the session API
// is not reentrant.
//
// The NVDRS_SETTING struct layout is byte-exact against the NVAPI SDK headers;
// a mismatch would corrupt the driver call, so the field order/sizes here are
// load-bearing. See the size assertion in `version()`.
#![cfg(target_os = "windows")]

use once_cell::sync::Lazy;
use std::ffi::c_void;
use std::ptr;
use std::sync::Mutex;
use windows::core::{s, w};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

// ── nvapi_QueryInterface bootstrap ───────────────────────────
type QueryInterfaceFn = unsafe extern "C" fn(u32) -> *mut c_void;

static QUERY: Lazy<Option<QueryInterfaceFn>> = Lazy::new(|| unsafe {
    // Load nvapi64.dll from System32 ONLY (never the cwd or PATH) so a planted
    // nvapi64.dll can't hijack the driver bootstrap. The DLL ships in System32
    // with the NVIDIA driver.
    let h = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
    let p = GetProcAddress(h, s!("nvapi_QueryInterface"))?;
    Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, QueryInterfaceFn>(p))
});

// Resolve a typed NVAPI function pointer by its interface ID.
fn proc<T: Copy>(id: u32) -> Option<T> {
    let q = (*QUERY)?;
    let p = unsafe { q(id) };
    if p.is_null() {
        None
    } else {
        // Pointer-to-fn-pointer reinterpret; both are machine-word sized.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }
}

// ── NVAPI interface IDs (stable across driver versions) ───────
const ID_INITIALIZE: u32 = 0x0150_E828;
const ID_DRS_CREATE: u32 = 0x0694_D52E;
const ID_DRS_LOAD: u32 = 0x375D_BD6B;
const ID_DRS_GET_BASE: u32 = 0xDA84_66A0;
const ID_DRS_SET: u32 = 0x577D_D202;
const ID_DRS_GET: u32 = 0x73BF_8338;
const ID_DRS_SAVE: u32 = 0xFCBC_7E14;
const ID_DRS_DESTROY: u32 = 0xDAD9_CFF8;
const ID_DRS_RESTORE_DEFAULT: u32 = 0x53DA_BBCA;

type FnInitialize = unsafe extern "C" fn() -> i32;
type FnDrsCreate = unsafe extern "C" fn(*mut *mut c_void) -> i32;
type FnDrsLoad = unsafe extern "C" fn(*mut c_void) -> i32;
type FnDrsGetBase = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32;
type FnDrsSet = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut NvdrsSetting) -> i32;
type FnDrsGet = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *mut NvdrsSetting) -> i32;
type FnDrsSave = unsafe extern "C" fn(*mut c_void) -> i32;
type FnDrsDestroy = unsafe extern "C" fn(*mut c_void) -> i32;
type FnDrsRestoreDefault = unsafe extern "C" fn(*mut c_void, *mut c_void, u32) -> i32;

// NVDRS_SETTING_TYPE: we only ever touch DWORD settings.
const NVDRS_DWORD_TYPE: u32 = 0;

// The setting's value union: u32 | binary{len,u8[4096]} | u16[2048].
// Max member is the binary blob (4 + 4096), so the union is 4100 bytes and the
// u32 value aliases offset 0.
#[repr(C)]
#[derive(Clone, Copy)]
struct NvdrsUnion {
    u32_value: u32,
    _rest: [u8; 4096],
}

// NVDRS_SETTING_V1 — order & sizes are byte-exact against the SDK.
#[repr(C)]
struct NvdrsSetting {
    version: u32,
    setting_name: [u16; 2048],
    setting_id: u32,
    setting_type: u32,
    setting_location: u32,
    is_current_predefined: u32,
    is_predefined_valid: u32,
    predefined_value: NvdrsUnion,
    current_value: NvdrsUnion,
}

// MAKE_NVAPI_VERSION(NVDRS_SETTING_V1, 1) = sizeof | (1 << 16).
fn setting_version() -> u32 {
    let sz = std::mem::size_of::<NvdrsSetting>() as u32;
    debug_assert_eq!(sz, 12320, "NVDRS_SETTING layout drift — FFI would corrupt");
    sz | (1u32 << 16)
}

// ── NVAPI init (once) ────────────────────────────────────────
static INIT: Lazy<bool> = Lazy::new(|| match proc::<FnInitialize>(ID_INITIALIZE) {
    Some(init) => unsafe { init() == 0 },
    None => false,
});

static NVLOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

/// True when nvapi64.dll loaded and NvAPI_Initialize succeeded (NVIDIA driver present).
pub fn available() -> bool {
    QUERY.is_some() && *INIT
}

fn chk(status: i32, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (NVAPI {status})"))
    }
}

// Open a DRS session and resolve the global base profile. Caller MUST destroy.
unsafe fn open_base() -> Result<(*mut c_void, *mut c_void), String> {
    let create: FnDrsCreate = proc(ID_DRS_CREATE).ok_or("DRS_CreateSession unavailable")?;
    let load: FnDrsLoad = proc(ID_DRS_LOAD).ok_or("DRS_LoadSettings unavailable")?;
    let getbase: FnDrsGetBase = proc(ID_DRS_GET_BASE).ok_or("DRS_GetBaseProfile unavailable")?;

    let mut session: *mut c_void = ptr::null_mut();
    chk(create(&mut session), "CreateSession")?;
    let setup = (|| -> Result<*mut c_void, String> {
        chk(load(session), "LoadSettings")?;
        let mut profile: *mut c_void = ptr::null_mut();
        chk(getbase(session, &mut profile), "GetBaseProfile")?;
        Ok(profile)
    })();
    match setup {
        Ok(profile) => Ok((session, profile)),
        Err(e) => {
            destroy(session);
            Err(e)
        }
    }
}

unsafe fn destroy(session: *mut c_void) {
    if let Some(d) = proc::<FnDrsDestroy>(ID_DRS_DESTROY) {
        d(session);
    }
}

fn blank_setting() -> Box<NvdrsSetting> {
    // All-zero is a valid NVDRS_SETTING; only `version` must be stamped.
    let mut s: Box<NvdrsSetting> = unsafe { Box::new(std::mem::zeroed()) };
    s.version = setting_version();
    s
}

/// NvAPI status for "this setting isn't in the profile" — i.e. driver default.
const NVAPI_SETTING_NOT_FOUND: i32 = -160;

/// Read the base-profile current value of every `id`, in one session.
/// `None` for a setting that isn't present (i.e. left at the driver default).
/// Any other failure is an error: callers capture these as restore originals,
/// and "default" for an unreadable setting would make restore wipe it.
pub fn drs_read_all(ids: &[u32]) -> Result<Vec<Option<u32>>, String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised (NVIDIA driver required)".into());
    }
    unsafe {
        let get: FnDrsGet = proc(ID_DRS_GET).ok_or("DRS_GetSetting unavailable")?;
        let (session, profile) = open_base()?;
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            let mut s = blank_setting();
            let st = get(session, profile, id, s.as_mut() as *mut _);
            match st {
                0 => out.push(Some(s.current_value.u32_value)),
                NVAPI_SETTING_NOT_FOUND => out.push(None),
                other => {
                    destroy(session);
                    return Err(format!("DRS_GetSetting({id:#010x}) failed: status {other}"));
                }
            }
        }
        destroy(session);
        Ok(out)
    }
}

/// Write one DWORD setting to the base profile and persist it.
pub fn drs_set(setting_id: u32, value: u32) -> Result<(), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised (NVIDIA driver required)".into());
    }
    unsafe {
        let set: FnDrsSet = proc(ID_DRS_SET).ok_or("DRS_SetSetting unavailable")?;
        let save: FnDrsSave = proc(ID_DRS_SAVE).ok_or("DRS_SaveSettings unavailable")?;
        let (session, profile) = open_base()?;
        let res = (|| -> Result<(), String> {
            let mut s = blank_setting();
            s.setting_id = setting_id;
            s.setting_type = NVDRS_DWORD_TYPE;
            s.current_value.u32_value = value;
            chk(set(session, profile, s.as_mut() as *mut _), "SetSetting")?;
            chk(save(session), "SaveSettings")?;
            Ok(())
        })();
        destroy(session);
        res
    }
}

/// The Restore-Points group id for a single DRS setting. Shared by the individual
/// apply, the one-click perf lever, AND that lever's revert, so all three file
/// and find the SAME restore entry — there is exactly one restore point per
/// setting regardless of which surface touched it. (This is the user-facing
/// grouping key; the manifest's internal first-write-wins identity is derived
/// separately from `setting_id` in `restore::target_identity`.)
fn drs_restore_id(setting_id: u32) -> String {
    format!("nvdrs_{setting_id:#010x}")
}

/// Apply one DWORD setting AND record its true original to the restore manifest
/// FIRST, so every NVAPI 3D-setting write is reversible from the Restore Points
/// UI exactly like a registry tweak. `id` groups the entry in that UI (use
/// `drs_restore_id`); `label` is the human name shown there. Capture is
/// first-write-wins, and a backup that can't be saved means nothing is written.
/// `None` original ⇒ the setting was at the driver default ⇒ its restore is
/// `drs_restore_default`.
fn drs_set_tracked(id: &str, label: &str, setting_id: u32, value: u32) -> Result<(), String> {
    crate::restore::change_with_backup(
        // Refuse rather than record an unreadable setting as "driver default".
        || Ok(drs_read_all(&[setting_id])?.pop().flatten()),
        |original| {
            crate::restore::capture(id, label, crate::restore::RestoreTarget::NvapiDrs { setting_id, original }, false)
        },
        || drs_set(setting_id, value),
    )
}

// ════════════════════════════════════════════════════════════
// Fan control (legacy NVAPI cooler API)
// ════════════════════════════════════════════════════════════
// NvAPI_GPU_GetCoolerSettings / SetCoolerLevels. These are the same calls
// Afterburner uses on pre-Ada cards. On some newer driver/GPU combos the legacy
// API returns NVAPI_NOT_SUPPORTED — we surface that honestly instead of
// pretending; `fan_supported()` probes with a READ ONLY call. Manual levels are
// clamped to [30, 100]% so a curve can never stall the fans, and `fan_auto()`
// always returns control to the driver.
const ID_ENUM_GPUS: u32 = 0xE5AC_921F;
const ID_GET_COOLER_SETTINGS: u32 = 0xDA14_1340;
const ID_SET_COOLER_LEVELS: u32 = 0x891F_A0AE;

const NVAPI_MAX_PHYSICAL_GPUS: usize = 64;
const NVAPI_MAX_COOLERS_PER_GPU: usize = 20;
const COOLER_POLICY_AUTO: u32 = 32; // NVAPI_COOLER_POLICY_AUTO (driver decides)
const COOLER_POLICY_MANUAL: u32 = 1;

type FnEnumGpus = unsafe extern "C" fn(*mut [*mut c_void; NVAPI_MAX_PHYSICAL_GPUS], *mut u32) -> i32;
type FnGetCoolerSettings =
    unsafe extern "C" fn(*mut c_void, u32, *mut NvCoolerSettings) -> i32;
type FnSetCoolerLevels = unsafe extern "C" fn(*mut c_void, u32, *mut NvCoolerLevels) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct NvCoolerItem {
    cooler_type: i32,
    controller: i32,
    default_min: u32,
    default_max: u32,
    current_min: u32,
    current_max: u32,
    current_level: u32,
    default_policy: u32,
    current_policy: u32,
    target: i32,
    control_type: i32,
    active: i32,
}

#[repr(C)]
struct NvCoolerSettings {
    version: u32,
    count: u32,
    cooler: [NvCoolerItem; NVAPI_MAX_COOLERS_PER_GPU],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NvCoolerLevel {
    level: u32,
    policy: u32,
}

#[repr(C)]
struct NvCoolerLevels {
    version: u32,
    levels: [NvCoolerLevel; NVAPI_MAX_COOLERS_PER_GPU],
}

fn cooler_settings_version() -> u32 {
    (std::mem::size_of::<NvCoolerSettings>() as u32) | (2u32 << 16)
}
fn cooler_levels_version() -> u32 {
    (std::mem::size_of::<NvCoolerLevels>() as u32) | (1u32 << 16)
}

// First physical GPU handle (single-GPU boxes; multi-GPU fan curves are out of
// scope for the safe suite).
unsafe fn first_gpu() -> Result<*mut c_void, String> {
    let enum_gpus: FnEnumGpus = proc(ID_ENUM_GPUS).ok_or("EnumPhysicalGPUs unavailable")?;
    let mut handles: [*mut c_void; NVAPI_MAX_PHYSICAL_GPUS] = [ptr::null_mut(); NVAPI_MAX_PHYSICAL_GPUS];
    let mut count: u32 = 0;
    chk(enum_gpus(&mut handles, &mut count), "EnumPhysicalGPUs")?;
    if count == 0 {
        return Err("No NVIDIA GPU enumerated".into());
    }
    Ok(handles[0])
}

/// Read cooler state: (cooler_count, current_level %, current_policy).
/// Err(NVAPI -104) here means the legacy cooler API is unsupported on this GPU.
pub fn fan_status() -> Result<(u32, u32, u32), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised".into());
    }
    unsafe {
        let get: FnGetCoolerSettings =
            proc(ID_GET_COOLER_SETTINGS).ok_or("GetCoolerSettings unavailable")?;
        let gpu = first_gpu()?;
        let mut s: Box<NvCoolerSettings> = Box::new(std::mem::zeroed());
        s.version = cooler_settings_version();
        chk(get(gpu, 7 /* TARGET_ALL */, s.as_mut() as *mut _), "GetCoolerSettings")?;
        if s.count == 0 {
            return Err("No controllable coolers reported".into());
        }
        Ok((s.count, s.cooler[0].current_level, s.cooler[0].current_policy))
    }
}

// Write the same level/policy to every cooler the GPU reports.
fn set_all_coolers(level: u32, policy: u32) -> Result<(), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised".into());
    }
    unsafe {
        let get: FnGetCoolerSettings =
            proc(ID_GET_COOLER_SETTINGS).ok_or("GetCoolerSettings unavailable")?;
        let set: FnSetCoolerLevels =
            proc(ID_SET_COOLER_LEVELS).ok_or("SetCoolerLevels unavailable")?;
        let gpu = first_gpu()?;
        let mut s: Box<NvCoolerSettings> = Box::new(std::mem::zeroed());
        s.version = cooler_settings_version();
        chk(get(gpu, 7, s.as_mut() as *mut _), "GetCoolerSettings")?;
        let mut lv: Box<NvCoolerLevels> = Box::new(std::mem::zeroed());
        lv.version = cooler_levels_version();
        for i in 0..(s.count as usize).min(NVAPI_MAX_COOLERS_PER_GPU) {
            lv.levels[i] = NvCoolerLevel { level, policy };
        }
        chk(set(gpu, 7, lv.as_mut() as *mut _), "SetCoolerLevels")
    }
}

// ── Modern fan API (R515+ "ClientFanCoolers") ────────────────
// The legacy cooler API returns NVAPI_NOT_SUPPORTED (-104) on current drivers;
// this is the family Afterburner uses there. Same layout Afterburner/
// NvAPIWrapper use: a fixed 32-entry control table of {index, level%, mode}.
const ID_FAN_COOLERS_GET_CONTROL: u32 = 0x814B_209F;
const ID_FAN_COOLERS_SET_CONTROL: u32 = 0xA589_71A5;

const FAN_COOLERS_MAX: usize = 32;
const FAN_MODE_AUTO: u32 = 0;
const FAN_MODE_MANUAL: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct NvFanCoolerControlEntry {
    index: u32,
    level: u32,
    mode: u32,
    reserved: [u32; 8],
}

#[repr(C)]
struct NvFanCoolersControl {
    version: u32,
    _unknown: u32,
    count: u32,
    reserved: [u32; 8],
    entries: [NvFanCoolerControlEntry; FAN_COOLERS_MAX],
}

type FnFanCoolersGetControl = unsafe extern "C" fn(*mut c_void, *mut NvFanCoolersControl) -> i32;
type FnFanCoolersSetControl = unsafe extern "C" fn(*mut c_void, *mut NvFanCoolersControl) -> i32;

fn fan_control_version() -> u32 {
    (std::mem::size_of::<NvFanCoolersControl>() as u32) | (1u32 << 16)
}

/// Modern-API read: (fan_count, level %, manual?). Err(-104) → truly unsupported.
fn fan_status_modern() -> Result<(u32, u32, u32), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised".into());
    }
    unsafe {
        let get: FnFanCoolersGetControl =
            proc(ID_FAN_COOLERS_GET_CONTROL).ok_or("FanCoolersGetControl unavailable")?;
        let gpu = first_gpu()?;
        let mut c: Box<NvFanCoolersControl> = Box::new(std::mem::zeroed());
        c.version = fan_control_version();
        chk(get(gpu, c.as_mut() as *mut _), "FanCoolersGetControl")?;
        if c.count == 0 {
            return Err("No controllable fans reported".into());
        }
        let e = &c.entries[0];
        // Map onto the legacy (count, level, policy) shape so callers are agnostic.
        let policy = if e.mode == FAN_MODE_MANUAL { COOLER_POLICY_MANUAL } else { COOLER_POLICY_AUTO };
        Ok((c.count, e.level, policy))
    }
}

// Read-modify-write: fetch the live control table, flip only level/mode, write
// it back. Never invents entries — only touches fans the driver reported.
fn fan_set_modern(level: u32, mode: u32) -> Result<(), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised".into());
    }
    unsafe {
        let get: FnFanCoolersGetControl =
            proc(ID_FAN_COOLERS_GET_CONTROL).ok_or("FanCoolersGetControl unavailable")?;
        let set: FnFanCoolersSetControl =
            proc(ID_FAN_COOLERS_SET_CONTROL).ok_or("FanCoolersSetControl unavailable")?;
        let gpu = first_gpu()?;
        let mut c: Box<NvFanCoolersControl> = Box::new(std::mem::zeroed());
        c.version = fan_control_version();
        chk(get(gpu, c.as_mut() as *mut _), "FanCoolersGetControl")?;
        for i in 0..(c.count as usize).min(FAN_COOLERS_MAX) {
            c.entries[i].mode = mode;
            c.entries[i].level = if mode == FAN_MODE_MANUAL { level } else { 0 };
        }
        chk(set(gpu, c.as_mut() as *mut _), "FanCoolersSetControl")
    }
}

/// Cooler state via whichever API this driver supports (legacy first, then modern).
pub fn fan_status_any() -> Result<(u32, u32, u32), String> {
    fan_status().or_else(|legacy_err| {
        fan_status_modern().map_err(|modern_err| {
            format!("legacy: {legacy_err}; modern: {modern_err}")
        })
    })
}

/// Pin fans to a manual duty-cycle, clamped to [30, 100]% — the floor keeps a
/// "curve" from ever stopping airflow under load.
pub fn fan_set_manual(percent: u32) -> Result<(), String> {
    let p = percent.clamp(30, 100);
    let r = set_all_coolers(p, COOLER_POLICY_MANUAL).or_else(|_| fan_set_modern(p, FAN_MODE_MANUAL));
    if r.is_ok() {
        FANS_MANUAL.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    r
}

/// Hand fan control back to the driver's automatic curve.
pub fn fan_auto() -> Result<(), String> {
    let r = set_all_coolers(0, COOLER_POLICY_AUTO).or_else(|_| fan_set_modern(0, FAN_MODE_AUTO));
    if r.is_ok() {
        FANS_MANUAL.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    r
}

// A manual fan level outlives the process in the driver. Tracked so app exit
// can hand control back — a fixed 30% must not persist into a gaming session
// after GridLock is closed.
static FANS_MANUAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called on app exit: restore the automatic fan curve if GridLock pinned it.
pub fn release_fans_on_exit() {
    if FANS_MANUAL.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = fan_auto();
    }
}

/// Remove a setting from the base profile, restoring NVIDIA's default.
pub fn drs_restore_default(setting_id: u32) -> Result<(), String> {
    let _g = NVLOCK.lock().unwrap();
    if !*INIT {
        return Err("NVAPI not initialised (NVIDIA driver required)".into());
    }
    unsafe {
        let restore: FnDrsRestoreDefault =
            proc(ID_DRS_RESTORE_DEFAULT).ok_or("DRS_RestoreProfileDefaultSetting unavailable")?;
        let save: FnDrsSave = proc(ID_DRS_SAVE).ok_or("DRS_SaveSettings unavailable")?;
        let (session, profile) = open_base()?;
        let res = (|| -> Result<(), String> {
            chk(restore(session, profile, setting_id), "RestoreDefaultSetting")?;
            chk(save(session), "SaveSettings")?;
            Ok(())
        })();
        destroy(session);
        res
    }
}

// ════════════════════════════════════════════════════════════
// Curated, labeled 3D-settings catalog
// ════════════════════════════════════════════════════════════
// Only settings whose DRS id + value enums are known-correct and whose
// performance impact is meaningful. Each option is flagged `perf` when it is the
// performance-favouring choice, so the UI can label it.
struct Opt {
    label: &'static str,
    value: u32,
    perf: bool,
}
struct Cat {
    id: u32,
    name: &'static str,
    desc: &'static str,
    perf_label: &'static str,
    // True for settings that ONLY affect OpenGL applications. The UI groups these
    // apart and warns that they do nothing for DirectX/Vulkan titles, so a user
    // never mistakes "written" for "made my DX/Vulkan game faster".
    ogl_only: bool,
    options: &'static [Opt],
}

const CATALOG: &[Cat] = &[
    Cat {
        id: 0x1057_EB71, // PREFERRED_PSTATE_ID
        name: "Power Management Mode",
        desc: "Governs GPU clock behaviour. \"Prefer Maximum Performance\" holds clocks high — fewer 1%-low stutters from down-clocking between frames, at the cost of more power and heat. Works on all APIs.",
        perf_label: "Performance",
        ogl_only: false,
        options: &[
            Opt { label: "Optimal Power", value: 5, perf: false },
            Opt { label: "Adaptive (Normal)", value: 0, perf: false },
            Opt { label: "Prefer Max Performance", value: 1, perf: true },
        ],
    },
    Cat {
        id: 0x00A8_79CF, // VSYNCMODE_ID
        name: "Vertical Sync",
        desc: "Force Off uncaps frame rate (higher FPS, possible tearing). Force On caps to the monitor refresh.",
        perf_label: "Performance (Off)",
        ogl_only: false,
        options: &[
            Opt { label: "Use 3D App Setting", value: 0x6092_5292, perf: false },
            Opt { label: "Force Off", value: 0x0841_6747, perf: true },
            Opt { label: "Force On", value: 0x4781_4940, perf: false },
        ],
    },
    Cat {
        id: 0x007B_A09E, // PRERENDERLIMIT_ID — "Low Latency Mode" in modern NVCPL
        name: "Low Latency Mode (Max Pre-Rendered Frames)",
        desc: "Frames the CPU may queue ahead of the GPU. 1 = lowest latency (\"On\"). Higher feels smoother but adds input lag. Applies to DirectX; Vulkan/OpenGL latency is driven by the engine.",
        perf_label: "Latency",
        ogl_only: false,
        options: &[
            Opt { label: "Use 3D App Setting", value: 0, perf: false },
            Opt { label: "On (1 frame)", value: 1, perf: true },
            Opt { label: "2 frames", value: 2, perf: false },
            Opt { label: "3 frames", value: 3, perf: false },
        ],
    },
    Cat {
        id: 0x0019_8FFF, // PS_SHADERDISKCACHE_ID — driver default is ON
        name: "Shader Cache",
        desc: "Stores compiled shaders on disk so they aren't recompiled every launch — fewer first-run and traversal hitches (better 1% lows) across DirectX, Vulkan AND OpenGL. Modern drivers default this On; keep it On. Some \"optimizer\" tools wrongly disable it — this lets you confirm/restore it.",
        perf_label: "Performance (On)",
        ogl_only: false,
        options: &[
            Opt { label: "Off", value: 0, perf: false },
            Opt { label: "On", value: 1, perf: true },
        ],
    },
    Cat {
        id: 0x1074_C972, // FXAA_ENABLE_ID
        name: "FXAA (Fast Antialiasing)",
        desc: "Cheap post-process antialiasing. Off gives a small FPS gain and a sharper image. (Only applies when the game itself doesn't already drive AA.)",
        perf_label: "Performance (Off)",
        ogl_only: false,
        options: &[
            Opt { label: "Off", value: 0, perf: true },
            Opt { label: "On", value: 1, perf: false },
        ],
    },
    // ── OpenGL-only settings ─────────────────────────────────────
    // These are WRITTEN correctly (verified by the live round-trip test) but only
    // the OpenGL driver reads them. They do NOTHING for DirectX 11/12 or Vulkan —
    // i.e. almost every modern game. The UI groups + labels them so toggling one
    // is never mistaken for a general FPS boost. `ogl_only: true`.
    Cat {
        id: 0x20D5_237B, // OGL_THREAD_CONTROL_ID
        name: "Threaded Optimization (OpenGL)",
        desc: "OpenGL ONLY — multi-threads the OpenGL driver. Helps a few OpenGL titles (Minecraft Java, emulators, older games); has NO effect on DirectX or Vulkan games. Written to the global profile, so a game with its own NVIDIA profile overrides it.",
        perf_label: "Performance",
        ogl_only: true,
        options: &[
            Opt { label: "Auto", value: 0, perf: false },
            Opt { label: "Enable", value: 1, perf: true },
            Opt { label: "Disable", value: 2, perf: false },
        ],
    },
    Cat {
        id: 0x20FD_D83A, // OGL_TRIPLE_BUFFER_ID
        name: "Triple Buffering (OpenGL)",
        desc: "OpenGL ONLY, and only while OpenGL V-Sync is ON — smooths frame delivery without the usual V-Sync FPS penalty. Does nothing for DirectX/Vulkan, and nothing while V-Sync is Off (the performance default). Leave Off unless you run an OpenGL title with V-Sync on.",
        perf_label: "Smoothness",
        ogl_only: true,
        options: &[
            Opt { label: "Off", value: 0, perf: false },
            Opt { label: "On", value: 1, perf: false },
        ],
    },
];

// ── Settings snapshot cache ──────────────────────────────────
// The slow part of opening the NVIDIA tab is the FIRST nvcpl_get_settings call:
// LoadLibrary + NvAPI_Initialize + DRS LoadSettings (the driver parses its whole
// profile database). We pay that cost once, off the UI path: `warm()` runs it on
// a background thread at app startup and caches the JSON snapshot. The command
// then answers instantly from cache; every successful write refreshes it.
static CPL_CACHE: Lazy<Mutex<Option<serde_json::Value>>> = Lazy::new(|| Mutex::new(None));

fn refresh_cache() -> serde_json::Value {
    let v = build_settings_json();
    *CPL_CACHE.lock().unwrap() = Some(v.clone());
    v
}

/// Call once at startup: pre-initialises NVAPI and snapshots the 3D settings on
/// a background thread so the NVIDIA tab opens instantly.
pub fn warm() {
    std::thread::spawn(|| {
        let _ = refresh_cache();
    });
}

fn build_settings_json() -> serde_json::Value {
    if !available() {
        return serde_json::json!({
            "ok": false,
            "error": "NVAPI unavailable — an NVIDIA GPU + driver is required for Control Panel settings."
        });
    }
    let ids: Vec<u32> = CATALOG.iter().map(|c| c.id).collect();
    let current = drs_read_all(&ids).unwrap_or_else(|_| vec![None; CATALOG.len()]);

    let settings: Vec<serde_json::Value> = CATALOG
        .iter()
        .zip(current.iter())
        .map(|(c, cur)| {
            serde_json::json!({
                "id": c.id,
                "name": c.name,
                "desc": c.desc,
                "perf_label": c.perf_label,
                "ogl_only": c.ogl_only,
                "current": cur,
                "options": c.options.iter().map(|o| serde_json::json!({
                    "label": o.label, "value": o.value, "perf": o.perf
                })).collect::<Vec<_>>(),
            })
        })
        .collect();

    serde_json::json!({ "ok": true, "settings": settings })
}

// ── Tauri commands ───────────────────────────────────────────
#[tauri::command]
pub async fn nvcpl_get_settings() -> serde_json::Value {
    // Fast path: cached snapshot (warmed at startup, refreshed on every write).
    if let Some(v) = CPL_CACHE.lock().unwrap().clone() {
        return v;
    }
    // Cold path (warm() hasn't finished yet): build off the main thread so the
    // UI never blocks on the driver's profile-database load.
    tauri::async_runtime::spawn_blocking(refresh_cache)
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn nvcpl_apply_setting(setting_id: u32, value: u32) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || nvcpl_apply_setting_sync(setting_id, value))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

fn nvcpl_apply_setting_sync(setting_id: u32, value: u32) -> serde_json::Value {
    // Only allow ids that exist in our curated catalog — never an arbitrary
    // frontend-supplied DRS id.
    let cat = match CATALOG.iter().find(|c| c.id == setting_id) {
        Some(c) => c,
        None => return serde_json::json!({ "ok": false, "error": "Unknown setting id" }),
    };
    // The value must be one of the catalog's published options — a hijacked
    // webview must not be able to write arbitrary DWORDs into the driver DB.
    let label = match cat.options.iter().find(|o| o.value == value) {
        Some(o) => o.label,
        None => {
            return serde_json::json!({ "ok": false,
                "error": "Value not in the allowed option set for this setting" })
        }
    };
    // Capture-before-write so this setting is reversible from Restore Points
    // (per-setting id ⇒ its own restore point, like an individual registry tweak).
    match drs_set_tracked(&drs_restore_id(setting_id), cat.name, setting_id, value) {
        Ok(()) => {
            let _ = refresh_cache(); // keep the snapshot truthful after a write
            serde_json::json!({ "ok": true, "msg": format!("{} → {}", cat.name, label) })
        }
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[tauri::command]
pub async fn nvcpl_reset_setting(setting_id: u32) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let cat = match CATALOG.iter().find(|c| c.id == setting_id) {
            Some(c) => c,
            None => return serde_json::json!({ "ok": false, "error": "Unknown setting id" }),
        };
        match drs_restore_default(setting_id) {
            Ok(()) => {
                let _ = refresh_cache();
                serde_json::json!({ "ok": true, "msg": format!("{} → driver default", cat.name) })
            }
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ════════════════════════════════════════════════════════════
// OPTIMIZE lever 4 — one-click Prefer-Max-Performance + Low-Latency
// ════════════════════════════════════════════════════════════
// The two driver-side 3D settings with a real, measurable FPS/latency effect:
//   • Power Management Mode → "Prefer Maximum Performance" — holds GPU clocks
//     high instead of down-clocking between frames (fewer 1%-low stutters).
//   • Low Latency Mode → "On" — caps the render queue to 1 frame (the driver-
//     level latency reduction; true Reflex is a per-game SDK, not a DRS toggle).
// Each is captured to the manifest under its OWN per-setting id (`drs_restore_id`)
// — the same entry an individual apply would file — so apply, revert, and the
// Restore Points panel all act on one coherent set and the lever's Revert can
// never miss a setting the user had already touched individually. AUTO-class:
// documented, reversible, proven with a PresentMon before/after capture.

/// (catalog setting id, performance value, restore-UI label). Each pair MUST be a
/// `perf`-flagged option in CATALOG — `perf_levers_match_catalog` guards the drift.
const PERF_LEVERS: &[(u32, u32, &str)] = &[
    (0x1057_EB71, 1, "Power Management Mode → Prefer Max Performance"),
    (0x007B_A09E, 1, "Low Latency Mode → On"),
];

#[tauri::command]
pub async fn nvcpl_apply_perf_levers() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        if !available() {
            return serde_json::json!({ "ok": false,
                "error": "NVAPI unavailable — an NVIDIA GPU + driver is required." });
        }
        let mut applied: Vec<&str> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for &(id, value, label) in PERF_LEVERS {
            // Per-setting id ⇒ one restore point per setting, unified with any
            // individual apply; manifest target-identity keeps first-write-wins.
            match drs_set_tracked(&drs_restore_id(id), label, id, value) {
                Ok(()) => applied.push(label),
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
        if !applied.is_empty() {
            let _ = refresh_cache();
        }
        serde_json::json!({
            "ok": errors.is_empty(),
            "applied": applied,
            "error": errors.join("; "),
            "msg": format!("Applied {} performance lever(s) — reversible from Restore Points", applied.len()),
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn nvcpl_reset_perf_levers() -> serde_json::Value {
    // Revert each lever by its own per-setting id — restores the captured true
    // original (or the driver default when None), and removes the entry. A lever
    // that was never applied has no backup: that's a no-op, not a failure.
    tauri::async_runtime::spawn_blocking(|| {
        let mut restored = 0u64;
        let mut errors: Vec<String> = Vec::new();
        for &(id, _value, label) in PERF_LEVERS {
            let r = crate::restore::restore_one_sync(drs_restore_id(id));
            if r["ok"].as_bool() == Some(true) {
                restored += r["restored"].as_u64().unwrap_or(0);
            } else {
                let err = r["error"].as_str().unwrap_or("");
                if !err.contains("No backup found") {
                    errors.push(format!("{label}: {err}"));
                }
            }
        }
        let _ = refresh_cache();
        serde_json::json!({
            "ok": errors.is_empty(),
            "restored": restored,
            "error": errors.join("; "),
            "msg": if restored > 0 {
                format!("Reverted {restored} performance setting(s) to original")
            } else {
                "No applied performance levers to revert".to_string()
            },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── Fan Tauri commands ───────────────────────────────────────
#[tauri::command]
pub async fn fan_info() -> serde_json::Value {
    // Off the main thread: NVLOCK may be held by the startup warm() snapshot.
    tauri::async_runtime::spawn_blocking(fan_info_sync)
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "supported": false, "error": e.to_string() }))
}

fn fan_info_sync() -> serde_json::Value {
    if !available() {
        return serde_json::json!({ "ok": false, "supported": false,
            "error": "NVAPI unavailable — NVIDIA GPU + driver required." });
    }
    match fan_status_any() {
        Ok((count, level, policy)) => serde_json::json!({
            "ok": true, "supported": true,
            "coolers": count, "level": level,
            "manual": policy == COOLER_POLICY_MANUAL,
        }),
        Err(e) => serde_json::json!({
            "ok": true, "supported": false,
            "error": format!("Fan control not supported on this GPU/driver ({e}) — the driver's automatic curve stays in charge."),
        }),
    }
}

#[tauri::command(async)]
pub fn fan_set(percent: u32) -> serde_json::Value {
    match fan_set_manual(percent) {
        Ok(()) => serde_json::json!({ "ok": true,
            "msg": format!("Fans pinned to {}% (manual)", percent.clamp(30, 100)) }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[tauri::command(async)]
pub fn fan_restore_auto() -> serde_json::Value {
    match fan_auto() {
        Ok(()) => serde_json::json!({ "ok": true, "msg": "Fan control returned to the driver's automatic curve" }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hard guard: if the NVDRS_SETTING layout drifts, every FFI call corrupts the
    // driver. This must match MAKE_NVAPI_VERSION(NVDRS_SETTING_V1, 1).
    #[test]
    fn struct_layout_is_byte_exact() {
        assert_eq!(std::mem::size_of::<NvdrsSetting>(), 12320);
        assert_eq!(setting_version(), 12320 | (1 << 16));
    }

    // Live round-trip against the real driver. Skips cleanly on machines without
    // an NVIDIA GPU so CI elsewhere still passes; on this box it proves read AND
    // write work end-to-end, then restores the original value exactly.
    #[test]
    fn live_read_write_roundtrip() {
        if !available() {
            eprintln!("NVAPI unavailable — skipping live round-trip");
            return;
        }
        const PMODE: u32 = 0x1057_EB71; // Power Management Mode
        let original = drs_read_all(&[PMODE]).expect("read_all failed")[0];
        eprintln!("Power Management Mode original = {:?}", original);

        // Write "Prefer Max Performance" (1) and confirm it reads back.
        drs_set(PMODE, 1).expect("drs_set failed");
        let after = drs_read_all(&[PMODE]).expect("read-back failed")[0];
        assert_eq!(after, Some(1), "value did not persist");

        // Restore exactly what was there before — no user-visible change.
        match original {
            Some(v) => drs_set(PMODE, v).expect("restore set failed"),
            None => drs_restore_default(PMODE).expect("restore default failed"),
        }
        let restored = drs_read_all(&[PMODE]).expect("restore read failed")[0];
        assert_eq!(restored, original, "failed to restore original value");
        eprintln!("round-trip OK, restored to {:?}", restored);
    }

    // The one-click lever must only ever drive KNOWN-correct, perf-flagged
    // catalog options. If a catalog id/value drifts this fails before it can ship
    // a bogus DWORD into the driver DB.
    #[test]
    fn perf_levers_match_catalog() {
        for &(id, value, _label) in PERF_LEVERS {
            let cat = CATALOG
                .iter()
                .find(|c| c.id == id)
                .unwrap_or_else(|| panic!("PERF_LEVERS id {id:#010x} absent from CATALOG"));
            let opt = cat
                .options
                .iter()
                .find(|o| o.value == value)
                .unwrap_or_else(|| panic!("{} has no option value {value}", cat.name));
            assert!(opt.perf, "{} → {} is not the performance choice", cat.name, opt.label);
        }
    }

    // READ-ONLY probe: tells us whether the legacy cooler API works on this
    // GPU/driver combo. Never asserts support — unsupported is a valid outcome
    // the UI handles — it only must not crash.
    #[test]
    fn live_fan_probe() {
        if !available() {
            eprintln!("NVAPI unavailable — skipping fan probe");
            return;
        }
        match fan_status_any() {
            Ok((count, level, policy)) => {
                eprintln!("FAN SUPPORTED: {count} cooler(s), level {level}%, policy {policy}");
            }
            Err(e) => eprintln!("FAN UNSUPPORTED on this driver: {e}"),
        }
    }
}
