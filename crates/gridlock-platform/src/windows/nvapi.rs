//! NVIDIA Control Panel 3D settings through NVAPI (legacy `nvapi.rs`, DRS
//! part): nvapi64.dll exports one symbol, `nvapi_QueryInterface`; GridLock
//! binds Initialize and the DRS family and drives the global base profile.
//! Every call is serialised behind one lock (the session API isn't
//! reentrant). The NVDRS_SETTING layout is byte-exact against the SDK.
//! Fan control moved to NVML (`gridlock_gpu::oc`); the restore manifest is
//! replaced by the engine's snapshots of `Target::NvDrs`.
#![allow(unsafe_op_in_unsafe_fn, clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::ptr;
use std::sync::LazyLock as Lazy;
use std::sync::Mutex;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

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
    if status == 0 { Ok(()) } else { Err(format!("{what} failed (NVAPI {status})")) }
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
    let _g = NVLOCK.lock().unwrap_or_else(|p| p.into_inner());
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
    let _g = NVLOCK.lock().unwrap_or_else(|p| p.into_inner());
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

/// Remove a setting from the base profile, restoring NVIDIA's default.
pub fn drs_restore_default(setting_id: u32) -> Result<(), String> {
    let _g = NVLOCK.lock().unwrap_or_else(|p| p.into_inner());
    if !*INIT {
        return Err("NVAPI not initialised (NVIDIA driver required)".into());
    }
    unsafe {
        let restore: FnDrsRestoreDefault = proc(ID_DRS_RESTORE_DEFAULT).ok_or("DRS_RestoreProfileDefaultSetting unavailable")?;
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
