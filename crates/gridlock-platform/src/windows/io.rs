//! `SystemIo` for Windows: registry values (HKCU / HKLM, native 64-bit
//! view), the active power scheme, and NVIDIA power limits through NVML.
//! Every write passes the same policy as the simulator ([`winsim::check`]).

use super::wide;
use crate::winsim::{self, SimWinIo};
use ::windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR,
};
use ::windows::Win32::System::Power::{
    ACCESS_SCHEME, PowerDeleteScheme, PowerDuplicateScheme, PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex,
    PowerReadDCValueIndex, PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use ::windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
    RRF_SUBKEY_WOW6464KEY, RegCloseKey, RegDeleteKeyExW, RegDeleteKeyValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegSetKeyValueW,
};
use ::windows::core::{GUID, PCWSTR};
use gridlock_core::{Refusal, SystemIo, Target, Value};
use std::path::Path;

pub struct WinIo {
    sim: Option<SimWinIo>,
}

fn hive(key: &str) -> Result<(HKEY, &str), String> {
    let (h, rest) = key.split_once('\\').ok_or_else(|| format!("{key}: no hive"))?;
    let h = match h.to_ascii_uppercase().trim_end_matches(':') {
        "HKCU" | "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKLM" | "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        other => return Err(format!("hive {other} is not supported")),
    };
    Ok((h, rest))
}

fn win_err(e: WIN32_ERROR) -> String {
    ::windows::core::Error::from(e.to_hresult()).message()
}

/// Read one value without any policy check (posture checks read keys
/// GridLock may never write, e.g. LSA protection). `Ok(None)` = not set.
pub fn reg_read(key: &str, name: &str) -> Result<Option<Value>, String> {
    let (h, sub) = hive(key)?;
    let (wsub, wname) = (wide(sub), wide(name));
    let flags = RRF_RT_ANY | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    let mut ty = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: size query; both strings are NUL-terminated and outlive the call.
    let e = unsafe { RegGetValueW(h, PCWSTR(wsub.as_ptr()), PCWSTR(wname.as_ptr()), flags, Some(&mut ty), None, Some(&mut size)) };
    if e == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if e != ERROR_SUCCESS && e != ERROR_MORE_DATA {
        return Err(format!("{key}\\{name}: {}", win_err(e)));
    }
    let mut buf = vec![0u8; size as usize + 2];
    let mut size = buf.len() as u32;
    // SAFETY: `buf` holds `size` bytes and outlives the call.
    let e = unsafe {
        RegGetValueW(h, PCWSTR(wsub.as_ptr()), PCWSTR(wname.as_ptr()), flags, Some(&mut ty), Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if e == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if e != ERROR_SUCCESS {
        return Err(format!("{key}\\{name}: {}", win_err(e)));
    }
    buf.truncate(size as usize);
    Ok(Some(match ty {
        REG_DWORD if buf.len() == 4 => Value::U32(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]])),
        REG_SZ => {
            let units: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            Value::Text(String::from_utf16_lossy(&units[..end]))
        }
        other => Value::Raw { ty: other.0, bytes: buf },
    }))
}

/// Names of a key's subkeys (read-only, native view). `Ok(empty)` when the
/// key does not exist.
pub fn subkey_names(key: &str) -> Result<Vec<String>, String> {
    let (h, sub) = hive(key)?;
    let wsub = wide(sub);
    let mut k = HKEY::default();
    // SAFETY: NUL-terminated name; `k` is closed below.
    let e = unsafe { RegOpenKeyExW(h, PCWSTR(wsub.as_ptr()), Some(0), KEY_READ | KEY_WOW64_64KEY, &mut k) };
    if e == ERROR_FILE_NOT_FOUND {
        return Ok(Vec::new());
    }
    if e != ERROR_SUCCESS {
        return Err(format!("{key}: {}", win_err(e)));
    }
    let mut out = Vec::new();
    for i in 0u32.. {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` UTF-16 units and outlives the call.
        let e = unsafe { RegEnumKeyExW(k, i, Some(::windows::core::PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
        if e == ERROR_NO_MORE_ITEMS {
            break;
        }
        if e == ERROR_SUCCESS {
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        } else if e != ERROR_MORE_DATA {
            break;
        }
    }
    // SAFETY: `k` was opened above.
    let _ = unsafe { RegCloseKey(k) };
    Ok(out)
}

/// A class override counts as soon as its key exists, so after its default
/// value is gone the key and its parent are removed too, if nothing else is in
/// them.
fn delete_empty_keys(h: HKEY, sub: &str) {
    let parent = sub.rsplit_once('\\').map(|(p, _)| p);
    for path in [Some(sub), parent].into_iter().flatten() {
        let wpath = wide(path);
        let mut k = HKEY::default();
        // SAFETY: NUL-terminated name; `k` is closed below.
        if unsafe { RegOpenKeyExW(h, PCWSTR(wpath.as_ptr()), Some(0), KEY_READ | KEY_WOW64_64KEY, &mut k) } != ERROR_SUCCESS {
            return;
        }
        let (mut keys, mut values) = (1u32, 1u32);
        // SAFETY: `k` is open; only the two counts are asked for.
        let e = unsafe { RegQueryInfoKeyW(k, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None) };
        // SAFETY: `k` was opened above.
        let _ = unsafe { RegCloseKey(k) };
        if e != ERROR_SUCCESS || keys != 0 || values != 0 {
            return;
        }
        // SAFETY: NUL-terminated name; the key is empty.
        let _ = unsafe { RegDeleteKeyExW(h, PCWSTR(wpath.as_ptr()), KEY_WOW64_64KEY.0, Some(0)) };
    }
}

fn reg_write(key: &str, name: &str, v: Option<&Value>) -> Result<(), String> {
    let (h, sub) = hive(key)?;
    let (wsub, wname) = (wide(sub), wide(name));
    let e = match v {
        None => {
            // SAFETY: NUL-terminated strings that outlive the call.
            let e = unsafe { RegDeleteKeyValueW(h, PCWSTR(wsub.as_ptr()), PCWSTR(wname.as_ptr())) };
            if name.is_empty() && sub.to_ascii_lowercase().starts_with("software\\classes\\clsid\\") {
                delete_empty_keys(h, sub);
            }
            if e == ERROR_FILE_NOT_FOUND { ERROR_SUCCESS } else { e }
        }
        Some(v) => {
            let (ty, bytes): (u32, Vec<u8>) = match v {
                Value::U32(n) => (REG_DWORD.0, n.to_le_bytes().to_vec()),
                Value::Text(s) => (REG_SZ.0, s.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()),
                Value::Raw { ty, bytes } => (*ty, bytes.clone()),
            };
            // SAFETY: `bytes` holds exactly `len` bytes; strings are NUL-terminated.
            unsafe {
                RegSetKeyValueW(h, PCWSTR(wsub.as_ptr()), PCWSTR(wname.as_ptr()), ty, Some(bytes.as_ptr().cast()), bytes.len() as u32)
            }
        }
    };
    if e == ERROR_SUCCESS { Ok(()) } else { Err(format!("{key}\\{name}: {}", win_err(e))) }
}

pub fn guid_string(g: &GUID) -> String {
    let d = g.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

pub fn active_scheme() -> Result<String, String> {
    let mut p: *mut GUID = std::ptr::null_mut();
    // SAFETY: on success `p` is a LocalAlloc'd GUID we free below.
    let e = unsafe { PowerGetActiveScheme(None, &mut p) };
    if e != ERROR_SUCCESS || p.is_null() {
        return Err(format!("can't read the active power plan: {}", win_err(e)));
    }
    // SAFETY: `p` is valid until freed.
    let s = guid_string(unsafe { &*p });
    unsafe {
        let _ = LocalFree(Some(HLOCAL(p.cast())));
    }
    Ok(s)
}

fn set_scheme(guid: &str) -> Result<(), String> {
    use crate::winpower::{SCHEME_GRIDLOCK_ULTIMATE, SCHEME_ULTIMATE};
    let g = GUID::try_from(guid).map_err(|_| format!("invalid GUID {guid}"))?;
    let ours = GUID::try_from(SCHEME_GRIDLOCK_ULTIMATE).map_err(|_| "invalid GUID".to_string())?;
    if guid == SCHEME_GRIDLOCK_ULTIMATE && !power_schemes().iter().any(|s| s == SCHEME_GRIDLOCK_ULTIMATE) {
        // GridLock's own fixed-GUID copy of the hidden Ultimate template.
        let src = GUID::try_from(SCHEME_ULTIMATE).map_err(|_| "invalid GUID".to_string())?;
        let mut dst = ours;
        let mut dp: *mut GUID = &mut dst;
        // SAFETY: `src`, `dst` and `dp` outlive the call; a non-null `*dp` asks for that GUID.
        let e = unsafe { PowerDuplicateScheme(None, &src, &mut dp) };
        if e != ERROR_SUCCESS {
            return Err(format!("couldn't create the Ultimate Performance plan: {}", win_err(e)));
        }
    }
    // SAFETY: `g` outlives the call.
    let e = unsafe { PowerSetActiveScheme(None, Some(&g)) };
    if e != ERROR_SUCCESS {
        return Err(format!("can't switch the power plan: {}", win_err(e)));
    }
    if guid != SCHEME_GRIDLOCK_ULTIMATE {
        // Leaving Ultimate: delete only GridLock's own copy (never other plans).
        // SAFETY: `ours` outlives the call; "not found" is fine.
        let _ = unsafe { PowerDeleteScheme(None, &ours) };
    }
    Ok(())
}

fn active_guid() -> Result<GUID, String> {
    let s = active_scheme()?;
    GUID::try_from(s.as_str()).map_err(|_| format!("invalid active scheme {s}"))
}

/// One AC/DC value index of the active scheme (core parking, boost mode, max
/// processor state).
pub fn power_setting(subgroup: &str, setting: &str, ac: bool) -> Result<Option<Value>, String> {
    let scheme = active_guid()?;
    let sub = GUID::try_from(subgroup).map_err(|_| format!("invalid GUID {subgroup}"))?;
    let set = GUID::try_from(setting).map_err(|_| format!("invalid GUID {setting}"))?;
    let mut v = 0u32;
    // SAFETY: the GUIDs and `v` outlive the call.
    let e = unsafe {
        if ac {
            PowerReadACValueIndex(None, Some(&scheme), Some(&sub), Some(&set), &mut v).0
        } else {
            PowerReadDCValueIndex(None, Some(&scheme), Some(&sub), Some(&set), &mut v)
        }
    };
    match e {
        0 => Ok(Some(Value::U32(v))),
        2 => Ok(None), // ERROR_FILE_NOT_FOUND: the setting doesn't exist in this scheme
        e => Err(format!("can't read power setting {setting}: error {e}")),
    }
}

fn set_power_setting(subgroup: &str, setting: &str, ac: bool, value: u32) -> Result<(), String> {
    let scheme = active_guid()?;
    let sub = GUID::try_from(subgroup).map_err(|_| format!("invalid GUID {subgroup}"))?;
    let set = GUID::try_from(setting).map_err(|_| format!("invalid GUID {setting}"))?;
    // SAFETY: the GUIDs outlive the calls.
    let e = unsafe {
        if ac {
            PowerWriteACValueIndex(None, &scheme, Some(&sub), Some(&set), value).0
        } else {
            PowerWriteDCValueIndex(None, &scheme, Some(&sub), Some(&set), value)
        }
    };
    if e != 0 {
        return Err(format!("can't write power setting {setting}: error {e}"));
    }
    // Re-activating the scheme makes Windows apply the new index now.
    // SAFETY: `scheme` outlives the call.
    let e = unsafe { PowerSetActiveScheme(None, Some(&scheme)) };
    if e == ERROR_SUCCESS { Ok(()) } else { Err(format!("can't re-apply the power plan: {}", win_err(e))) }
}

/// GUIDs of every power scheme on this PC.
pub fn power_schemes() -> Vec<String> {
    let mut out = Vec::new();
    for i in 0..64u32 {
        let mut g = GUID::zeroed();
        let mut size = std::mem::size_of::<GUID>() as u32;
        // SAFETY: `g` is a GUID-sized buffer of `size` bytes.
        let e = unsafe { PowerEnumerate(None, None, None, ACCESS_SCHEME, i, Some((&mut g as *mut GUID).cast()), &mut size) };
        if e == ERROR_NO_MORE_ITEMS || e != ERROR_SUCCESS {
            break;
        }
        out.push(guid_string(&g));
    }
    out
}

impl WinIo {
    pub fn real() -> Self {
        WinIo { sim: None }
    }
    pub fn simulated(root: &Path) -> Self {
        WinIo { sim: Some(SimWinIo::at(root)) }
    }

    /// Registry read for the posture checks (no write policy applies).
    pub fn reg(&self, key: &str, name: &str) -> Option<Value> {
        match &self.sim {
            Some(s) => s.reg(key, name),
            None => reg_read(key, name).ok().flatten(),
        }
    }

    pub fn power_schemes(&self) -> Vec<String> {
        match &self.sim {
            Some(_) => vec![crate::wincat::SCHEME_BALANCED.into(), crate::wincat::SCHEME_HIGH_PERFORMANCE.into()],
            None => power_schemes(),
        }
    }
}

impl SystemIo for WinIo {
    fn read(&self, t: &Target) -> Result<Option<Value>, String> {
        if let Some(s) = &self.sim {
            return s.read(t);
        }
        match t {
            Target::Registry { key, name } => reg_read(key, name),
            Target::WindowsPowerScheme => active_scheme().map(|s| Some(Value::Text(s))),
            Target::NvidiaPowerLimit { uuid } => gridlock_gpu::nvidia::power_limit(uuid).map(|p| Some(Value::U32(p.current_mw))),
            Target::NvidiaClockOffset { uuid, domain } => gridlock_gpu::oc::read_offset(uuid, domain),
            Target::NvidiaFan { uuid, fan } => gridlock_gpu::oc::read_fan(uuid, *fan),
            Target::TcpAutotuning => tcp_autotuning().map(|l| Some(Value::Text(l))),
            Target::NvDrs { setting } => super::nvapi::drs_read_all(&[*setting]).map(|v| v.into_iter().next().flatten().map(Value::U32)),
            Target::WindowsPowerSetting { subgroup, setting, ac } => power_setting(subgroup, setting, *ac),
            other => Err(format!("{other} is not a Windows target")),
        }
    }

    fn write(&self, t: &Target, v: Option<&Value>) -> Result<(), String> {
        if let Some(s) = &self.sim {
            return s.write(t, v);
        }
        winsim::check(t).map_err(|e| e.to_string())?;
        winsim::check_value(t, v)?;
        match (t, v) {
            (Target::Registry { key, name }, v) => reg_write(key, name, v),
            (Target::WindowsPowerScheme, Some(Value::Text(g))) => set_scheme(g),
            (Target::NvidiaPowerLimit { uuid }, Some(Value::U32(mw))) => gridlock_gpu::nvidia::set_power_limit(uuid, *mw),
            (Target::NvidiaClockOffset { uuid, domain }, Some(Value::Text(mhz))) => gridlock_gpu::oc::write_offset(uuid, domain, mhz),
            (Target::NvidiaFan { uuid, fan }, Some(Value::Text(w))) => gridlock_gpu::oc::write_fan(uuid, *fan, w),
            (Target::TcpAutotuning, Some(Value::Text(level))) => set_tcp_autotuning(level),
            (Target::NvDrs { setting }, Some(Value::U32(v))) => super::nvapi::drs_set(*setting, *v),
            (Target::NvDrs { setting }, None) => super::nvapi::drs_restore_default(*setting),
            (Target::WindowsPowerSetting { subgroup, setting, ac }, Some(Value::U32(v))) => set_power_setting(subgroup, setting, *ac, *v),
            _ => Err(format!("can't write {t}")),
        }
    }

    fn check(&self, t: &Target) -> Result<(), Refusal> {
        winsim::check(t)
    }

    fn is_simulated(&self) -> bool {
        self.sim.is_some()
    }
}

/// `netsh int tcp show global` → the receive-window auto-tuning level.
fn tcp_autotuning() -> Result<String, String> {
    let out = super::sys_command("netsh.exe").args(["interface", "tcp", "show", "global"]).output().map_err(|e| e.to_string())?;
    crate::winsim::parse_autotuning(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "couldn't read the auto-tuning level".into())
}

/// Allowlisted level only (checked by winsim::check_value before this runs).
fn set_tcp_autotuning(level: &str) -> Result<(), String> {
    let out = super::sys_command("netsh.exe")
        .args(["interface", "tcp", "set", "global", &format!("autotuninglevel={level}")])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stdout).trim().chars().take(200).collect()) }
}
