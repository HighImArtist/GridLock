//! Display & Monitors: resolution and refresh, primary monitor, topology
//! (Win+P presets), HDR and software color. Windows uses the legacy Win32
//! code (`windows/display.rs`); Linux drives the desktop's own tool:
//! `kscreen-doctor` on KDE Plasma (Wayland or X11), `wlr-randr` on wlroots
//! compositors, `xrandr` on other X11 sessions.
//!
//! Safety, as in the legacy app: only modes the system itself enumerated are
//! accepted, outputs are named from the live list, arguments go to the tool
//! as separate argv entries, and every layout change (mode, primary,
//! topology) reverts by itself after `CONFIRM_SECS` unless the user keeps it,
//! so a mode the monitor can't show fixes itself.

use crate::Platform;
use gridlock_core::protocol::Response;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub const CONFIRM_SECS: u64 = 15;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Mode {
    pub w: u32,
    pub h: u32,
    pub hz: u32,
    /// Tool-specific mode name (kscreen mode id, xrandr mode name).
    #[serde(skip)]
    pub id: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Display {
    pub device: String,
    pub name: String,
    pub enabled: bool,
    pub primary: bool,
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub x: i32,
    pub y: i32,
    pub modes: Vec<Mode>,
    pub hdr_supported: bool,
    pub hdr_enabled: bool,
    /// Backlight-style brightness 0–100 where the desktop offers it (KDE).
    pub brightness: Option<u32>,
    #[serde(skip)]
    pub current_id: String,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Win32,
    Kscreen,
    Wlr,
    Xrandr,
    Simulated,
    None,
}

/// What this backend can change (the UI hides the rest with the reason).
#[derive(Serialize, Clone, Copy, Debug)]
pub struct Caps {
    pub mode: bool,
    pub primary: bool,
    pub topology: bool,
    pub clone: bool,
    pub hdr: bool,
    pub brightness: bool,
    pub contrast: bool,
    pub gamma: bool,
}

pub fn caps(b: Backend) -> Caps {
    let all = Caps { mode: true, primary: true, topology: true, clone: true, hdr: true, brightness: true, contrast: true, gamma: true };
    match b {
        Backend::Win32 | Backend::Simulated => all,
        Backend::Kscreen => Caps { clone: false, contrast: false, gamma: false, ..all },
        Backend::Xrandr => Caps { hdr: false, contrast: false, ..all },
        Backend::Wlr => {
            Caps { mode: true, primary: false, topology: false, clone: false, hdr: false, brightness: false, contrast: false, gamma: false }
        }
        Backend::None => Caps {
            mode: false,
            primary: false,
            topology: false,
            clone: false,
            hdr: false,
            brightness: false,
            contrast: false,
            gamma: false,
        },
    }
}

// ── Pending change with automatic revert ────────────────────

struct Pending {
    token: u64,
    device: String,
    /// Commands that put the previous layout back.
    restore: Vec<Vec<String>>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static TOKEN: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Remember how to undo, and undo by itself after CONFIRM_SECS.
fn arm_revert(device: &str, restore: Vec<Vec<String>>) -> u64 {
    let token = TOKEN.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(prev) = lock(&PENDING).replace(Pending { token, device: device.to_string(), restore }) {
        // A still-pending change goes back first.
        run_all(&prev.restore);
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(CONFIRM_SECS));
        let p = lock(&PENDING).take_if(|p| p.token == token);
        if let Some(p) = p {
            run_all(&p.restore);
        }
    });
    token
}

fn run_all(cmds: &[Vec<String>]) {
    for c in cmds {
        if let Some((exe, args)) = c.split_first() {
            let _ = linux_tool(exe, &args.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}

fn pending_response(device: &str, msg: String) -> Response {
    Response::ok(msg, json!({ "pending_display": true, "device": device, "confirm_secs": CONFIRM_SECS }))
}

// ── Public API ───────────────────────────────────────────────

pub fn backend(p: &Platform) -> Backend {
    if p.is_simulated() {
        return Backend::Simulated;
    }
    #[cfg(windows)]
    return Backend::Win32;
    #[cfg(not(windows))]
    {
        let has = |t: &str| std::path::Path::new(t).exists();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_ascii_uppercase().contains("KDE"));
        if kde && has(KSCREEN) {
            Backend::Kscreen
        } else if wayland && has(WLR) {
            Backend::Wlr
        } else if std::env::var_os("DISPLAY").is_some() && !wayland && has(XRANDR) {
            Backend::Xrandr
        } else {
            Backend::None
        }
    }
}

pub fn displays(p: &Platform) -> Result<Vec<Display>, String> {
    match backend(p) {
        Backend::Simulated => Ok(simulated()),
        Backend::Kscreen => parse_kscreen(&linux_tool(KSCREEN, &["-j"])?),
        Backend::Wlr => parse_wlr(&linux_tool(WLR, &["--json"])?),
        Backend::Xrandr => Ok(parse_xrandr(&linux_tool(XRANDR, &["--query"])?)),
        Backend::Win32 => Err("use the Win32 list".into()),
        Backend::None => Err("No supported display tool found (kscreen-doctor, wlr-randr or xrandr)".into()),
    }
}

pub fn list(p: &Platform) -> Value {
    let b = backend(p);
    #[cfg(windows)]
    if b == Backend::Win32 {
        let mut v = crate::windows::compat::block_on(crate::windows::display::display_list());
        v["backend"] = json!(b);
        v["caps"] = json!(caps(b));
        return v;
    }
    match displays(p) {
        Ok(d) => json!({ "ok": !d.is_empty(), "displays": d, "backend": b, "caps": caps(b), "confirm_secs": CONFIRM_SECS }),
        Err(e) => json!({ "ok": false, "error": e, "backend": b, "caps": caps(b) }),
    }
}

#[cfg(windows)]
fn legacy(v: Value) -> Response {
    legacy_on(v, "")
}

#[cfg(windows)]
fn legacy_on(v: Value, device: &str) -> Response {
    if v["ok"].as_bool().unwrap_or(false) {
        let msg = v["msg"].as_str().unwrap_or("Applied").to_string();
        if v["pending"].as_bool().unwrap_or(false) {
            return Response::ok(msg, json!({ "pending_display": true, "device": device, "confirm_secs": v["confirm_secs"] }));
        }
        Response::ok(msg, Value::Null)
    } else {
        Response::err(v["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("Display command failed").to_string())
    }
}

fn find(p: &Platform, device: &str) -> Result<(Backend, Vec<Display>, Display), Response> {
    let b = backend(p);
    let all = displays(p).map_err(Response::err)?;
    let d = all.iter().find(|d| d.device == device).cloned().ok_or_else(|| Response::err("Unknown display"))?;
    Ok((b, all, d))
}

/// Resolution and refresh rate; only a mode the system listed for it.
pub fn set_mode(p: &Platform, device: &str, w: u32, h: u32, hz: u32) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy_on(crate::windows::compat::block_on(crate::windows::display::display_set_mode(device.into(), w, h, hz)), device);
    }
    let (b, _, d) = match find(p, device) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let Some(m) = d.modes.iter().find(|m| (m.w, m.h, m.hz) == (w, h, hz)) else {
        return Response::err("Mode not supported by this display — only modes the system lists are allowed");
    };
    let msg = format!("{} → {w}×{h} @ {hz} Hz", d.device);
    if b == Backend::Simulated {
        return pending_response(device, format!("{msg} (simulated)"));
    }
    let old = d.modes.iter().find(|m| m.id == d.current_id).cloned();
    let (apply, restore) = match b {
        Backend::Kscreen => (
            vec![KSCREEN.to_string(), format!("output.{}.mode.{}", d.device, m.id)],
            vec![KSCREEN.to_string(), format!("output.{}.mode.{}", d.device, d.current_id)],
        ),
        Backend::Wlr => {
            let Some(o) = &old else { return Response::err("Current mode unknown; not changing it") };
            (
                vec![WLR.into(), "--output".into(), d.device.clone(), "--mode".into(), m.id.clone()],
                vec![WLR.into(), "--output".into(), d.device.clone(), "--mode".into(), o.id.clone()],
            )
        }
        Backend::Xrandr => {
            let Some(o) = &old else { return Response::err("Current mode unknown; not changing it") };
            (
                vec![XRANDR.into(), "--output".into(), d.device.clone(), "--mode".into(), m.id.clone(), "--rate".into(), m.hz.to_string()],
                vec![XRANDR.into(), "--output".into(), d.device.clone(), "--mode".into(), o.id.clone(), "--rate".into(), o.hz.to_string()],
            )
        }
        _ => return Response::err("Changing modes isn't supported here"),
    };
    apply_pending(&d.device, apply, vec![restore], msg)
}

fn apply_pending(device: &str, apply: Vec<String>, restore: Vec<Vec<String>>, msg: String) -> Response {
    let (exe, args) = apply.split_first().expect("command");
    match linux_tool(exe, &args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(_) => {
            arm_revert(device, restore);
            pending_response(device, msg)
        }
        Err(e) => {
            run_all(&restore);
            Response::err(format!("The display tool refused the change: {e}"))
        }
    }
}

/// Keep the pending change.
pub fn confirm(p: &Platform, device: &str) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_confirm_mode(device.into())));
    }
    let _ = p;
    match lock(&PENDING).take_if(|x| x.device == device) {
        Some(_) => Response::ok("Kept the new display settings", Value::Null),
        None if backend(p) == Backend::Simulated => Response::ok("Kept the new display settings (simulated)", Value::Null),
        None => Response::err("That change already reverted — apply it again to keep it"),
    }
}

/// Undo the pending change now.
pub fn revert(p: &Platform, device: &str) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_revert_mode(device.into())));
    }
    let _ = p;
    if let Some(x) = lock(&PENDING).take_if(|x| x.device == device) {
        run_all(&x.restore);
    }
    Response::ok("Display settings reverted", Value::Null)
}

/// Commands that put every output back the way `all` describes.
fn restore_layout(b: Backend, all: &[Display]) -> Vec<Vec<String>> {
    match b {
        Backend::Kscreen => {
            let mut c = vec![KSCREEN.to_string()];
            for d in all {
                if d.enabled {
                    c.push(format!("output.{}.enable", d.device));
                    c.push(format!("output.{}.mode.{}", d.device, d.current_id));
                    c.push(format!("output.{}.position.{},{}", d.device, d.x, d.y));
                } else {
                    c.push(format!("output.{}.disable", d.device));
                }
            }
            if let Some(pri) = all.iter().find(|d| d.primary) {
                c.push(format!("output.{}.priority.1", pri.device));
            }
            vec![c]
        }
        Backend::Xrandr => {
            let mut c = vec![XRANDR.to_string()];
            for d in all {
                c.extend(["--output".to_string(), d.device.clone()]);
                match d.modes.iter().find(|m| m.id == d.current_id && d.enabled) {
                    Some(m) => {
                        c.extend([
                            "--mode".into(),
                            m.id.clone(),
                            "--rate".into(),
                            m.hz.to_string(),
                            "--pos".into(),
                            format!("{}x{}", d.x, d.y),
                        ]);
                        if d.primary {
                            c.push("--primary".into());
                        }
                    }
                    None => c.push("--off".into()),
                }
            }
            vec![c]
        }
        _ => Vec::new(),
    }
}

/// Make `device` the primary monitor.
pub fn set_primary(p: &Platform, device: &str) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_set_primary(device.into())));
    }
    let (b, all, d) = match find(p, device) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if b == Backend::Simulated {
        return pending_response(device, format!("{device} is now the primary monitor (simulated)"));
    }
    let apply = match b {
        Backend::Kscreen => vec![KSCREEN.to_string(), format!("output.{}.priority.1", d.device)],
        Backend::Xrandr => vec![XRANDR.to_string(), "--output".into(), d.device.clone(), "--primary".into()],
        _ => return Response::err("This desktop doesn't let other programs pick the primary monitor"),
    };
    apply_pending(&d.device, apply, restore_layout(b, &all), format!("{device} is now the primary monitor"))
}

/// Win+P presets: extend, clone, first screen only, second screen only.
pub fn topology(p: &Platform, mode: &str) -> Response {
    if !matches!(mode, "extend" | "clone" | "internal" | "external") {
        return Response::err("Unknown topology mode");
    }
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_topology(mode.into())));
    }
    let b = backend(p);
    if b == Backend::Simulated {
        return pending_response("*", format!("Display topology → {mode} (simulated)"));
    }
    let all = match displays(p) {
        Ok(a) => a,
        Err(e) => return Response::err(e),
    };
    if all.len() < 2 {
        return Response::err("Only one monitor is connected");
    }
    let (first, second) = (&all[0], &all[1]);
    let best = |d: &Display| d.modes.iter().find(|m| m.id == d.current_id).or(d.modes.first()).cloned();
    let apply: Vec<String> = match (b, mode) {
        (Backend::Kscreen, "extend") => {
            let mut c = vec![KSCREEN.to_string()];
            let mut x = 0i64;
            for d in &all {
                c.push(format!("output.{}.enable", d.device));
                c.push(format!("output.{}.position.{x},0", d.device));
                x += best(d).map(|m| m.w as i64).unwrap_or(1920);
            }
            c
        }
        (Backend::Kscreen, "internal") => {
            vec![KSCREEN.into(), format!("output.{}.enable", first.device), format!("output.{}.disable", second.device)]
        }
        (Backend::Kscreen, "external") => {
            vec![KSCREEN.into(), format!("output.{}.enable", second.device), format!("output.{}.disable", first.device)]
        }
        (Backend::Xrandr, "extend") => vec![
            XRANDR.into(),
            "--output".into(),
            first.device.clone(),
            "--auto".into(),
            "--output".into(),
            second.device.clone(),
            "--auto".into(),
            "--right-of".into(),
            first.device.clone(),
        ],
        (Backend::Xrandr, "clone") => vec![
            XRANDR.into(),
            "--output".into(),
            first.device.clone(),
            "--auto".into(),
            "--output".into(),
            second.device.clone(),
            "--auto".into(),
            "--same-as".into(),
            first.device.clone(),
        ],
        (Backend::Xrandr, "internal") => vec![
            XRANDR.into(),
            "--output".into(),
            first.device.clone(),
            "--auto".into(),
            "--output".into(),
            second.device.clone(),
            "--off".into(),
        ],
        (Backend::Xrandr, "external") => vec![
            XRANDR.into(),
            "--output".into(),
            second.device.clone(),
            "--auto".into(),
            "--output".into(),
            first.device.clone(),
            "--off".into(),
        ],
        _ => return Response::err("This layout isn't available on this desktop — use its display settings"),
    };
    apply_pending("*", apply, restore_layout(b, &all), format!("Display topology → {mode}"))
}

/// HDR on a display that reports support for it.
pub fn set_hdr(p: &Platform, device: &str, on: bool) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_set_hdr(device.into(), on)));
    }
    let (b, _, d) = match find(p, device) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if !d.hdr_supported {
        return Response::err("This display does not support HDR");
    }
    let state = if on { "enable" } else { "disable" };
    match b {
        Backend::Simulated => Response::ok(format!("HDR {state}d on {device} (simulated)"), Value::Null),
        Backend::Kscreen => match linux_tool(KSCREEN, &[&format!("output.{}.hdr.{state}", d.device)]) {
            Ok(_) => Response::ok(format!("HDR {state}d on {device}"), Value::Null),
            Err(e) => Response::err(e),
        },
        _ => Response::err("HDR can't be switched from here on this desktop"),
    }
}

/// Software color: brightness and contrast 50–150 (100 = neutral), gamma
/// 0.6–1.6 (1.0 = neutral). Non-destructive: a reset or reboot restores it.
pub fn set_color(p: &Platform, device: &str, brightness: u32, contrast: u32, gamma: f64) -> Response {
    let (brightness, contrast, gamma) = (brightness.clamp(50, 150), contrast.clamp(50, 150), gamma.clamp(0.6, 1.6));
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_set_gamma(
            device.into(),
            brightness,
            contrast,
            gamma,
        )));
    }
    let (b, _, d) = match find(p, device) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let msg = format!("Color applied: brightness {brightness}%, contrast {contrast}%, gamma {gamma:.2}");
    match b {
        Backend::Simulated => Response::ok(format!("{msg} (simulated)"), Value::Null),
        // KDE: the compositor's own brightness (0–100); 100 % in GridLock's
        // scale maps to full brightness, 50 % to half.
        Backend::Kscreen => {
            let pct = (brightness.min(100) as f64).round() as u32;
            match linux_tool(KSCREEN, &[&format!("output.{}.brightness.{pct}", d.device)]) {
                Ok(_) => Response::ok(format!("Brightness {pct}% on {device}"), Value::Null),
                Err(e) => Response::err(e),
            }
        }
        // X11: software brightness and per-channel gamma through RandR. xrandr's
        // --gamma is the inverse exponent, so GridLock's gamma maps to 1/g.
        Backend::Xrandr => {
            let g = format!("{0:.3}:{0:.3}:{0:.3}", 1.0 / gamma);
            let br = format!("{:.2}", brightness as f64 / 100.0);
            match linux_tool(XRANDR, &["--output", &d.device, "--gamma", &g, "--brightness", &br]) {
                Ok(_) => Response::ok(msg, Value::Null),
                Err(e) => Response::err(e),
            }
        }
        _ => Response::err("Software color isn't available on this desktop"),
    }
}

pub fn color_reset(p: &Platform, device: &str) -> Response {
    #[cfg(windows)]
    if backend(p) == Backend::Win32 {
        return legacy(crate::windows::compat::block_on(crate::windows::display::display_gamma_reset(device.into())));
    }
    let (b, _, d) = match find(p, device) {
        Ok(x) => x,
        Err(r) => return r,
    };
    match b {
        Backend::Simulated => Response::ok("Neutral color restored (simulated)", Value::Null),
        Backend::Kscreen => linux_tool(KSCREEN, &[&format!("output.{}.brightness.100", d.device)])
            .map(|_| Response::ok("Brightness back to 100%", Value::Null))
            .unwrap_or_else(Response::err),
        Backend::Xrandr => linux_tool(XRANDR, &["--output", &d.device, "--gamma", "1:1:1", "--brightness", "1"])
            .map(|_| Response::ok("Neutral color restored", Value::Null))
            .unwrap_or_else(Response::err),
        _ => Response::err("Software color isn't available on this desktop"),
    }
}

// ── Linux tools and parsers ──────────────────────────────────

const KSCREEN: &str = "/usr/bin/kscreen-doctor";
const WLR: &str = "/usr/bin/wlr-randr";
const XRANDR: &str = "/usr/bin/xrandr";

/// Run one of the three display tools (absolute path, argv only, the
/// session's environment so it reaches the compositor).
fn linux_tool(exe: &str, args: &[&str]) -> Result<String, String> {
    if ![KSCREEN, WLR, XRANDR].contains(&exe) {
        return Err("not a display tool".into());
    }
    let out = std::process::Command::new(exe).args(args).stdin(std::process::Stdio::null()).output().map_err(|e| format!("{exe}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().last().unwrap_or("failed").trim().chars().take(300).collect())
    }
}

/// Output names are what the tools print: connector names like "DP-1".
fn valid_output(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn parse_kscreen(json_text: &str) -> Result<Vec<Display>, String> {
    let v: Value = serde_json::from_str(json_text).map_err(|e| format!("kscreen-doctor: {e}"))?;
    let mut out = Vec::new();
    for o in v["outputs"].as_array().into_iter().flatten() {
        let device = o["name"].as_str().unwrap_or_default().to_string();
        if !o["connected"].as_bool().unwrap_or(false) || !valid_output(&device) {
            continue;
        }
        let modes: Vec<Mode> = o["modes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str().map(str::to_string).or_else(|| m["id"].as_u64().map(|n| n.to_string()))?;
                id.bytes().all(|b| b.is_ascii_alphanumeric()).then_some(())?;
                Some(Mode {
                    w: m["size"]["width"].as_u64()? as u32,
                    h: m["size"]["height"].as_u64()? as u32,
                    hz: m["refreshRate"].as_f64()?.round() as u32,
                    id,
                })
            })
            .collect();
        let current_id = o["currentModeId"]
            .as_str()
            .map(str::to_string)
            .or_else(|| o["currentModeId"].as_u64().map(|n| n.to_string()))
            .unwrap_or_default();
        let cur = modes.iter().find(|m| m.id == current_id);
        let enabled = o["enabled"].as_bool().unwrap_or(false);
        out.push(Display {
            name: device.clone(),
            device,
            enabled,
            primary: o["priority"].as_u64() == Some(1) || o["primary"].as_bool().unwrap_or(false),
            width: cur.map(|m| m.w).unwrap_or(0),
            height: cur.map(|m| m.h).unwrap_or(0),
            hz: cur.map(|m| m.hz).unwrap_or(0),
            x: o["pos"]["x"].as_i64().unwrap_or(0) as i32,
            y: o["pos"]["y"].as_i64().unwrap_or(0) as i32,
            hdr_supported: o.get("hdr").is_some(),
            hdr_enabled: o["hdr"].as_bool().unwrap_or(false),
            brightness: o["brightness"].as_f64().map(|b| (b * 100.0).round() as u32),
            modes: dedup_modes(modes),
            current_id,
        });
    }
    // Primary first, like the Windows list.
    out.sort_by_key(|d| !d.primary);
    Ok(out)
}

/// One entry per (w, h, hz), largest first.
fn dedup_modes(mut m: Vec<Mode>) -> Vec<Mode> {
    m.sort_by_key(|x| std::cmp::Reverse((x.w * x.h, x.hz)));
    m.dedup_by(|a, b| (a.w, a.h, a.hz) == (b.w, b.h, b.hz));
    m
}

pub fn parse_xrandr(text: &str) -> Vec<Display> {
    let mut out: Vec<Display> = Vec::new();
    for line in text.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            let mut parts = line.split_whitespace();
            let (Some(name), Some(state)) = (parts.next(), parts.next()) else { continue };
            if state != "connected" || !valid_output(name) {
                continue;
            }
            let rest: Vec<&str> = parts.collect();
            let primary = rest.first() == Some(&"primary");
            let geom = rest.iter().find(|t| t.contains('x') && t.contains('+'));
            let mut d = Display { device: name.into(), name: name.into(), primary, ..Default::default() };
            if let Some(g) = geom
                && let Some((size, pos)) = g.split_once('+')
                && let Some((w, h)) = size.split_once('x')
            {
                d.width = w.parse().unwrap_or(0);
                d.height = h.parse().unwrap_or(0);
                let mut xy = pos.split('+');
                d.x = xy.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                d.y = xy.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                d.enabled = true;
            }
            out.push(d);
        } else if let Some(d) = out.last_mut() {
            let mut parts = line.split_whitespace();
            let Some(name) = parts.next() else { continue };
            let Some((w, h)) = name.split_once('x') else { continue };
            let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.trim_end_matches('i').parse::<u32>()) else { continue };
            if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') {
                continue;
            }
            for r in parts {
                let current = r.contains('*');
                let Ok(rate) = r.trim_end_matches(['*', '+']).parse::<f64>() else { continue };
                let hz = rate.round() as u32;
                if current {
                    d.hz = hz;
                    d.current_id = name.to_string();
                }
                d.modes.push(Mode { w, h, hz, id: name.to_string() });
            }
        }
    }
    for d in &mut out {
        d.modes = dedup_modes(std::mem::take(&mut d.modes));
    }
    out
}

pub fn parse_wlr(json_text: &str) -> Result<Vec<Display>, String> {
    let v: Value = serde_json::from_str(json_text).map_err(|e| format!("wlr-randr: {e}"))?;
    let mut out = Vec::new();
    for o in v.as_array().into_iter().flatten() {
        let device = o["name"].as_str().unwrap_or_default().to_string();
        if !valid_output(&device) {
            continue;
        }
        let mut d = Display {
            name: [o["make"].as_str(), o["model"].as_str()].iter().flatten().copied().collect::<Vec<_>>().join(" "),
            device,
            enabled: o["enabled"].as_bool().unwrap_or(false),
            x: o["position"]["x"].as_i64().unwrap_or(0) as i32,
            y: o["position"]["y"].as_i64().unwrap_or(0) as i32,
            ..Default::default()
        };
        if d.name.trim().is_empty() {
            d.name = d.device.clone();
        }
        for m in o["modes"].as_array().into_iter().flatten() {
            let (Some(w), Some(h), Some(r)) = (m["width"].as_u64(), m["height"].as_u64(), m["refresh"].as_f64()) else { continue };
            let mode = Mode { w: w as u32, h: h as u32, hz: r.round() as u32, id: format!("{w}x{h}@{r:.3}Hz") };
            if m["current"].as_bool().unwrap_or(false) {
                (d.width, d.height, d.hz, d.current_id) = (mode.w, mode.h, mode.hz, mode.id.clone());
            }
            d.modes.push(mode);
        }
        d.modes = dedup_modes(d.modes);
        out.push(d);
    }
    Ok(out)
}

fn simulated() -> Vec<Display> {
    let modes = |hz: &[u32]| -> Vec<Mode> {
        let mut v = Vec::new();
        for (w, h) in [(2560, 1440), (1920, 1080), (1280, 720)] {
            for &r in hz {
                v.push(Mode { w, h, hz: r, id: format!("{w}x{h}@{r}") });
            }
        }
        v
    };
    vec![
        Display {
            device: "DP-1".into(),
            name: "Simulated 27\" 165 Hz".into(),
            enabled: true,
            primary: true,
            width: 2560,
            height: 1440,
            hz: 165,
            modes: modes(&[165, 144, 60]),
            hdr_supported: true,
            brightness: Some(100),
            current_id: "2560x1440@165".into(),
            ..Default::default()
        },
        Display {
            device: "HDMI-A-1".into(),
            name: "Simulated 24\" 60 Hz".into(),
            enabled: true,
            width: 1920,
            height: 1080,
            hz: 60,
            x: -1920,
            modes: modes(&[60]),
            current_id: "1920x1080@60".into(),
            ..Default::default()
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const KS: &str = r#"{"outputs":[
      {"connected":true,"currentModeId":"2","enabled":true,"id":1,"name":"HDMI-A-1","pos":{"x":0,"y":311},"priority":2,"brightness":0.95,
       "modes":[{"id":"1","name":"1920x1080@60","refreshRate":60,"size":{"height":1080,"width":1920}},
                {"id":"2","name":"1920x1080@60","refreshRate":59.94,"size":{"height":1080,"width":1920}},
                {"id":"10","name":"1280x720@60","refreshRate":59.943,"size":{"height":720,"width":1280}}]},
      {"connected":true,"currentModeId":"22","enabled":true,"id":2,"name":"DP-1","pos":{"x":1920,"y":0},"priority":1,"hdr":false,
       "modes":[{"id":"21","name":"1920x1080@60","refreshRate":60,"size":{"height":1080,"width":1920}},
                {"id":"22","name":"1920x1080@240","refreshRate":239.964,"size":{"height":1080,"width":1920}}]},
      {"connected":false,"name":"DP-2","modes":[]}]}"#;

    #[test]
    fn kscreen_json_parses() {
        let d = parse_kscreen(KS).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].device, "DP-1");
        assert!(d[0].primary && d[0].hdr_supported && !d[0].hdr_enabled);
        assert_eq!((d[0].width, d[0].height, d[0].hz), (1920, 1080, 240));
        assert_eq!(d[0].current_id, "22");
        assert_eq!(d[1].brightness, Some(95));
        assert_eq!(d[1].modes.len(), 2, "duplicate 1080p60 modes collapse");
        assert_eq!((d[1].x, d[1].y), (0, 311));
    }

    #[test]
    fn xrandr_query_parses() {
        let t = [
            "Screen 0: minimum 8 x 8, current 3840 x 1080, maximum 32767 x 32767",
            "HDMI-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 527mm x 296mm",
            "   1920x1080     60.00*+  50.00    59.94  ",
            "   1280x720      60.00    50.00  ",
            "DP-1 connected 1920x1080+1920+0 (normal left inverted right x axis y axis) 544mm x 303mm",
            "   1920x1080    239.96*+ 144.00    60.00  ",
            "DP-2 disconnected (normal left inverted right x axis y axis)",
        ]
        .join("\n");
        let t = t.as_str();
        let d = parse_xrandr(t);
        assert_eq!(d.len(), 2);
        assert!(d[0].primary && d[0].enabled);
        assert_eq!((d[0].hz, d[0].current_id.as_str()), (60, "1920x1080"));
        assert_eq!(d[1].hz, 240);
        assert_eq!(d[1].x, 1920);
        assert!(d[1].modes.iter().any(|m| m.hz == 144));
    }

    #[test]
    fn wlr_json_parses() {
        let t = r#"[{"name":"DP-1","make":"AOC","model":"24G2","enabled":true,"position":{"x":0,"y":0},
            "modes":[{"width":1920,"height":1080,"refresh":143.981,"preferred":true,"current":true},{"width":1920,"height":1080,"refresh":60.0}]}]"#;
        let d = parse_wlr(t).unwrap();
        assert_eq!(d[0].name, "AOC 24G2");
        assert_eq!((d[0].hz, d[0].current_id.as_str()), (144, "1920x1080@143.981Hz"));
    }

    #[test]
    fn output_names_are_checked() {
        assert!(valid_output("HDMI-A-1"));
        assert!(!valid_output("x;rm"));
        assert!(!valid_output("a b"));
        assert!(!valid_output(""));
        assert!(linux_tool("/bin/sh", &["-c", "true"]).is_err());
    }

    #[test]
    fn simulation_validates_modes_and_reports_pending() {
        let t = tempfile::tempdir().unwrap();
        let p = Platform::simulated(t.path().to_path_buf());
        assert_eq!(backend(&p), Backend::Simulated);
        let r = set_mode(&p, "DP-1", 1920, 1080, 144);
        assert!(r.ok && r.detail["pending_display"] == true, "{}", r.message);
        assert!(!set_mode(&p, "DP-1", 1920, 1080, 75).ok);
        assert!(!set_mode(&p, "DP-9", 1920, 1080, 60).ok);
        assert!(set_primary(&p, "HDMI-A-1").ok);
        assert!(!topology(&p, "bogus").ok);
        assert!(set_hdr(&p, "DP-1", true).ok);
        assert!(!set_hdr(&p, "HDMI-A-1", true).ok);
        assert!(set_color(&p, "DP-1", 300, 0, 9.0).message.contains("brightness 150%"));
        assert!(list(&p)["displays"].as_array().is_some_and(|d| d.len() == 2));
    }

    #[test]
    fn restore_commands_cover_every_output() {
        let d = parse_kscreen(KS).unwrap();
        let c = restore_layout(Backend::Kscreen, &d);
        let joined = c[0].join(" ");
        assert!(joined.contains("output.DP-1.mode.22") && joined.contains("output.HDMI-A-1.position.0,311"));
        assert!(joined.ends_with("output.DP-1.priority.1"));
    }
}
