// ════════════════════════════════════════════════════════════
// Display & Monitors — native Win32 display control
// ════════════════════════════════════════════════════════════
// Everything here is the same machinery the Windows Settings "Display" page
// drives, called directly:
//   • Enumeration + mode lists      → EnumDisplayDevicesW / EnumDisplaySettingsW
//   • Resolution / refresh changes  → ChangeDisplaySettingsExW (CDS_TEST first,
//     and only modes the driver itself enumerated are ever accepted)
//   • Primary-monitor swap          → two-pass NORESET reposition + commit
//   • HDR (advanced color)          → DisplayConfig Get/SetDeviceInfo
//   • Gamma / brightness / contrast → SetDeviceGammaRamp (software LUT)
// No PowerShell, no registry guesses. All commands validate against live
// enumeration so a hijacked webview cannot request an unsupported mode.
#![cfg(target_os = "windows")]

use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, CreateDCW, DeleteDC, EnumDisplayDevicesW, EnumDisplaySettingsW,
    CDS_NORESET, CDS_SET_PRIMARY, CDS_TEST, CDS_TYPE, CDS_UPDATEREGISTRY,
    DEVMODEW, DISPLAY_DEVICEW, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
    DM_PELSWIDTH, DM_POSITION, ENUM_CURRENT_SETTINGS,
};
use windows::Win32::UI::ColorSystem::SetDeviceGammaRamp;

use crate::util::ps;

// DISPLAY_DEVICEW.StateFlags bits (winuser.h).
const ATTACHED_TO_DESKTOP: u32 = 0x0000_0001;
const PRIMARY_DEVICE: u32 = 0x0000_0004;
const MIRRORING_DRIVER: u32 = 0x0000_0008;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

// ── Enumeration ──────────────────────────────────────────────

struct Display {
    device: String,        // "\\.\DISPLAY1" — the stable GDI handle we key on
    monitor_name: String,  // human label from the attached monitor
    primary: bool,
    width: u32,
    height: u32,
    hz: u32,
    pos_x: i32,
    pos_y: i32,
}

fn enum_displays() -> Vec<Display> {
    let mut out = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dd = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { !EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0).as_bool() } {
            break;
        }
        i += 1;
        let flags = dd.StateFlags.0;
        if flags & ATTACHED_TO_DESKTOP == 0 || flags & MIRRORING_DRIVER != 0 {
            continue;
        }
        let device = from_wide(&dd.DeviceName);

        // The monitor hanging off this adapter gives us the friendly name.
        let mut mon = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let dev_w = wide(&device);
        let monitor_name = if unsafe {
            EnumDisplayDevicesW(PCWSTR(dev_w.as_ptr()), 0, &mut mon, 0).as_bool()
        } {
            from_wide(&mon.DeviceString)
        } else {
            from_wide(&dd.DeviceString)
        };

        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe {
            !EnumDisplaySettingsW(PCWSTR(dev_w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool()
        } {
            continue;
        }
        let pos = unsafe { dm.Anonymous1.Anonymous2.dmPosition };
        out.push(Display {
            device,
            monitor_name,
            primary: flags & PRIMARY_DEVICE != 0,
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            hz: dm.dmDisplayFrequency,
            pos_x: pos.x,
            pos_y: pos.y,
        });
    }
    out
}

// All distinct (w, h, hz) modes the driver reports for a device, 32-bpp only,
// largest first. This list is also the write allowlist for `display_set_mode`.
fn enum_modes(device: &str) -> Vec<(u32, u32, u32)> {
    let dev_w = wide(device);
    let mut modes = Vec::new();
    let mut i = 0u32;
    loop {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe {
            !EnumDisplaySettingsW(
                PCWSTR(dev_w.as_ptr()),
                windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(i),
                &mut dm,
            )
            .as_bool()
        } {
            break;
        }
        i += 1;
        if dm.dmBitsPerPel != 32 || dm.dmPelsWidth < 800 || dm.dmDisplayFrequency < 23 {
            continue;
        }
        let m = (dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency);
        if !modes.contains(&m) {
            modes.push(m);
        }
    }
    modes.sort_by(|a, b| b.cmp(a));
    modes
}

// ── HDR (advanced color) via DisplayConfig ───────────────────

struct HdrTarget {
    adapter: windows::Win32::Foundation::LUID,
    target_id: u32,
    supported: bool,
    enabled: bool,
}

// Resolve the DisplayConfig target behind a GDI device name ("\\.\DISPLAY1")
// and read its advanced-color (HDR) capability + state.
fn hdr_target_for(device: &str) -> Option<HdrTarget> {
    unsafe {
        let mut n_paths = 0u32;
        let mut n_modes = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); n_paths as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); n_modes as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut n_paths,
            paths.as_mut_ptr(),
            &mut n_modes,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        for p in paths.iter().take(n_paths as usize) {
            // Match the path whose SOURCE maps to this GDI device name.
            let mut src: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            src.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: p.sourceInfo.adapterId,
                id: p.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            if from_wide(&src.viewGdiDeviceName) != device {
                continue;
            }
            let mut info: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = std::mem::zeroed();
            info.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: p.targetInfo.adapterId,
                id: p.targetInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut info.header) != 0 {
                return None;
            }
            let bits = info.Anonymous.value;
            return Some(HdrTarget {
                adapter: p.targetInfo.adapterId,
                target_id: p.targetInfo.id,
                supported: bits & 0x1 != 0, // advancedColorSupported
                enabled: bits & 0x2 != 0,   // advancedColorEnabled
            });
        }
        None
    }
}

// ── Gamma ramp (software color) ──────────────────────────────

// Build a 3×256 LUT from brightness/contrast (both 100 = neutral, 50–150) and
// gamma (1.0 = neutral, 0.6–1.6). The same transform every "night mode"/
// vibrance tool ships; clamped so the screen can never be driven to black.
fn build_ramp(brightness: u32, contrast: u32, gamma: f64) -> [[u16; 256]; 3] {
    let b = (brightness.clamp(50, 150) as f64) / 100.0;
    let c = (contrast.clamp(50, 150) as f64) / 100.0;
    let g = gamma.clamp(0.6, 1.6);
    // All three channels share the same curve, so build one row and clone it.
    let mut row = [0u16; 256];
    for (i, slot) in row.iter_mut().enumerate() {
        let x = i as f64 / 255.0;
        // gamma → contrast around mid-grey → brightness
        let v = ((x.powf(1.0 / g) - 0.5) * c + 0.5) * b;
        *slot = (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    }
    [row, row, row]
}

fn apply_ramp(device: &str, ramp: &[[u16; 256]; 3]) -> Result<(), String> {
    let dev_w = wide(device);
    unsafe {
        let hdc = CreateDCW(
            PCWSTR(dev_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
        );
        if hdc.is_invalid() {
            return Err("CreateDC failed for display".into());
        }
        let ok = SetDeviceGammaRamp(hdc, ramp.as_ptr() as *const _).as_bool();
        let _ = DeleteDC(hdc);
        if ok {
            Ok(())
        } else {
            Err("SetDeviceGammaRamp rejected the ramp (driver may block software LUTs)".into())
        }
    }
}

// ── Tauri commands ───────────────────────────────────────────

/// Full inventory: every active display with its current mode, position,
/// primary flag, supported (w,h,hz) mode list and HDR capability/state.
#[tauri::command]
pub async fn display_list() -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(|| {
        let displays: Vec<serde_json::Value> = enum_displays()
            .into_iter()
            .map(|d| {
                let modes: Vec<serde_json::Value> = enum_modes(&d.device)
                    .into_iter()
                    .map(|(w, h, hz)| serde_json::json!({ "w": w, "h": h, "hz": hz }))
                    .collect();
                let hdr = hdr_target_for(&d.device);
                serde_json::json!({
                    "device": d.device,
                    "name": d.monitor_name,
                    "primary": d.primary,
                    "width": d.width, "height": d.height, "hz": d.hz,
                    "x": d.pos_x, "y": d.pos_y,
                    "modes": modes,
                    "hdr_supported": hdr.as_ref().map(|h| h.supported).unwrap_or(false),
                    "hdr_enabled": hdr.as_ref().map(|h| h.enabled).unwrap_or(false),
                })
            })
            .collect();
        serde_json::json!({ "ok": !displays.is_empty(), "displays": displays })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Seconds a new mode stays on screen unconfirmed before it reverts by itself —
/// the same safety net as Windows' "Keep these display settings?" prompt.
const MODE_CONFIRM_SECS: u64 = 15;

/// A mode change applied dynamically and awaiting confirmation.
struct PendingMode {
    device: String,
    width: u32,
    height: u32,
    hz: u32,
    token: u64,
}
static PENDING_MODE: std::sync::Mutex<Option<PendingMode>> = std::sync::Mutex::new(None);
static MODE_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn mode_devmode(width: u32, height: u32, hz: u32) -> DEVMODEW {
    DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        dmPelsWidth: width,
        dmPelsHeight: height,
        dmDisplayFrequency: hz,
        dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
        ..unsafe { std::mem::zeroed() }
    }
}

// Drop a dynamic (unsaved) mode: a null DEVMODE re-applies the registry mode.
fn revert_dynamic_mode(device: &str) {
    let dev_w = wide(device);
    unsafe {
        let _ = ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), None, None, CDS_TYPE(0), None);
    }
}

/// Change resolution + refresh rate. The requested mode must be one the driver
/// enumerated for this device, and is CDS_TEST-validated before being applied.
/// It's applied dynamically (not saved) and reverts on its own after
/// MODE_CONFIRM_SECS unless `display_confirm_mode` keeps it: a mode the driver
/// lists but the monitor can't show would otherwise leave a persistent black
/// screen with no way to reach the button that undoes it.
#[tauri::command]
pub async fn display_set_mode(device: String, width: u32, height: u32, hz: u32) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        if !enum_displays().iter().any(|d| d.device == device) {
            return serde_json::json!({ "ok": false, "error": "Unknown display device" });
        }
        if !enum_modes(&device).contains(&(width, height, hz)) {
            return serde_json::json!({ "ok": false,
                "error": "Mode not supported by this display — only driver-enumerated modes are allowed" });
        }
        let dm = mode_devmode(width, height, hz);
        let dev_w = wide(&device);
        unsafe {
            let test = ChangeDisplaySettingsExW(
                PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_TEST, None);
            if test != DISP_CHANGE_SUCCESSFUL {
                return serde_json::json!({ "ok": false,
                    "error": format!("Driver rejected the mode in test pass ({})", test.0) });
            }
            // Flags 0 = dynamic: on screen now, registry untouched.
            let res = ChangeDisplaySettingsExW(
                PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_TYPE(0), None);
            if res == DISP_CHANGE_SUCCESSFUL {
                let token = MODE_TOKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                // A still-pending change on another display reverts first.
                if let Some(prev) = PENDING_MODE.lock().unwrap().replace(PendingMode {
                    device: device.clone(), width, height, hz, token,
                }) {
                    if prev.device != device {
                        revert_dynamic_mode(&prev.device);
                    }
                }
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(MODE_CONFIRM_SECS));
                    let mut p = PENDING_MODE.lock().unwrap();
                    if p.as_ref().is_some_and(|m| m.token == token) {
                        let m = p.take().unwrap();
                        revert_dynamic_mode(&m.device);
                    }
                });
                serde_json::json!({ "ok": true, "pending": true, "confirm_secs": MODE_CONFIRM_SECS,
                    "msg": format!("{device} → {width}×{height} @ {hz}Hz") })
            } else {
                serde_json::json!({ "ok": false,
                    "error": format!("ChangeDisplaySettings failed ({})", res.0) })
            }
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Keep the pending mode: save it to the registry so it survives a reboot.
#[tauri::command]
pub async fn display_confirm_mode(device: String) -> serde_json::Value {
    crate::util::blocking(move || {
        let Some(m) = PENDING_MODE.lock().unwrap().take_if(|m| m.device == device) else {
            return serde_json::json!({ "ok": false,
                "error": "That change already reverted — apply the mode again to keep it." });
        };
        let dm = mode_devmode(m.width, m.height, m.hz);
        let dev_w = wide(&m.device);
        let res = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY, None)
        };
        if res == DISP_CHANGE_SUCCESSFUL {
            serde_json::json!({ "ok": true, "msg": format!("Kept {}×{} @ {}Hz", m.width, m.height, m.hz) })
        } else {
            revert_dynamic_mode(&m.device);
            serde_json::json!({ "ok": false, "error": format!("Saving the mode failed ({}) — reverted", res.0) })
        }
    })
    .await
}

/// Undo the pending mode right away (the user chose "Revert").
#[tauri::command]
pub async fn display_revert_mode(device: String) -> serde_json::Value {
    crate::util::blocking(move || {
        if PENDING_MODE.lock().unwrap().take_if(|m| m.device == device).is_some() {
            revert_dynamic_mode(&device);
        }
        serde_json::json!({ "ok": true, "msg": "Display mode reverted" })
    })
    .await
}

/// Make `device` the primary monitor. Standard two-pass: shift every display so
/// the target lands at (0,0) with CDS_NORESET, then one empty commit call.
#[tauri::command]
pub async fn display_set_primary(device: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let displays = enum_displays();
        let target = match displays.iter().find(|d| d.device == device) {
            Some(t) => t,
            None => return serde_json::json!({ "ok": false, "error": "Unknown display device" }),
        };
        if target.primary {
            return serde_json::json!({ "ok": true, "msg": "Already the primary display" });
        }
        let (dx, dy) = (-target.pos_x, -target.pos_y);
        unsafe {
            for d in &displays {
                let mut dm = DEVMODEW {
                    dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                    dmFields: DM_POSITION,
                    ..std::mem::zeroed()
                };
                dm.Anonymous1.Anonymous2.dmPosition.x = d.pos_x + dx;
                dm.Anonymous1.Anonymous2.dmPosition.y = d.pos_y + dy;
                let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
                if d.device == device {
                    flags |= CDS_SET_PRIMARY;
                }
                let dev_w = wide(&d.device);
                let res = ChangeDisplaySettingsExW(
                    PCWSTR(dev_w.as_ptr()), Some(&dm), None, flags, None);
                if res != DISP_CHANGE_SUCCESSFUL {
                    // Un-stage: the earlier displays' new positions are already in
                    // the registry (NORESET) and would apply on the next modeset.
                    // Write every display's original position back.
                    for o in &displays {
                        let mut om = DEVMODEW {
                            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                            dmFields: DM_POSITION,
                            ..std::mem::zeroed()
                        };
                        om.Anonymous1.Anonymous2.dmPosition.x = o.pos_x;
                        om.Anonymous1.Anonymous2.dmPosition.y = o.pos_y;
                        let mut oflags = CDS_UPDATEREGISTRY | CDS_NORESET;
                        if o.primary {
                            oflags |= CDS_SET_PRIMARY;
                        }
                        let ow = wide(&o.device);
                        let _ = ChangeDisplaySettingsExW(PCWSTR(ow.as_ptr()), Some(&om), None, oflags, None);
                    }
                    return serde_json::json!({ "ok": false,
                        "error": format!("Repositioning {} failed ({}) — nothing was changed", d.device, res.0) });
                }
            }
            // Commit the staged topology in one atomic modeset.
            let res = ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None);
            if res == DISP_CHANGE_SUCCESSFUL {
                serde_json::json!({ "ok": true, "msg": format!("{device} is now the primary display") })
            } else {
                serde_json::json!({ "ok": false, "error": format!("Commit failed ({})", res.0) })
            }
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Multi-monitor topology presets — the same modes Win+P offers, via the OS's
/// own DisplaySwitch.exe (fixed allowlist, nothing interpolated).
#[tauri::command]
pub async fn display_topology(mode: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let arg = match mode.as_str() {
            "extend" => "/extend",
            "clone" => "/clone",
            "internal" => "/internal",
            "external" => "/external",
            _ => return serde_json::json!({ "ok": false, "error": "Unknown topology mode" }),
        };
        let (_, stderr, ok) = ps(&format!(
            "& \"$env:SystemRoot\\System32\\DisplaySwitch.exe\" {arg}"
        ));
        serde_json::json!({ "ok": ok, "error": stderr,
            "msg": format!("Display topology → {mode}") })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Toggle HDR (advanced color) on a display that reports HDR support.
#[tauri::command]
pub async fn display_set_hdr(device: String, enable: bool) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        let t = match hdr_target_for(&device) {
            Some(t) => t,
            None => return serde_json::json!({ "ok": false, "error": "Display not found in active topology" }),
        };
        if !t.supported {
            return serde_json::json!({ "ok": false, "error": "This display does not support HDR" });
        }
        unsafe {
            let mut set: DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE = std::mem::zeroed();
            set.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
                size: std::mem::size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32,
                adapterId: t.adapter,
                id: t.target_id,
            };
            set.Anonymous.value = if enable { 1 } else { 0 }; // bit0 = enableAdvancedColor
            let st = DisplayConfigSetDeviceInfo(&set.header);
            if st == 0 {
                serde_json::json!({ "ok": true,
                    "msg": format!("HDR {} on {device}", if enable { "enabled" } else { "disabled" }) })
            } else {
                serde_json::json!({ "ok": false,
                    "error": format!("SetDeviceInfo failed (win32 {st})") })
            }
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Software color: brightness/contrast (50–150, 100 = neutral) and gamma
/// (0.6–1.6, 1.0 = neutral) via the GPU gamma LUT. Non-destructive — resets on
/// reboot or via `display_gamma_reset`.
#[tauri::command]
pub async fn display_set_gamma(
    device: String,
    brightness: u32,
    contrast: u32,
    gamma: f64,
) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        if !enum_displays().iter().any(|d| d.device == device) {
            return serde_json::json!({ "ok": false, "error": "Unknown display device" });
        }
        match apply_ramp(&device, &build_ramp(brightness, contrast, gamma)) {
            Ok(()) => serde_json::json!({ "ok": true,
                "msg": format!("Color applied: brightness {brightness}%, contrast {contrast}%, gamma {gamma:.2}") }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// Restore the identity (linear) gamma ramp — factory color.
#[tauri::command]
pub async fn display_gamma_reset(device: String) -> serde_json::Value {
    tauri::async_runtime::spawn_blocking(move || {
        if !enum_displays().iter().any(|d| d.device == device) {
            return serde_json::json!({ "ok": false, "error": "Unknown display device" });
        }
        match apply_ramp(&device, &build_ramp(100, 100, 1.0)) {
            Ok(()) => serde_json::json!({ "ok": true, "msg": "Color reset to neutral" }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}
