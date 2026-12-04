//! NVIDIA Control Panel settings (legacy `nvapi.rs` catalog + the
//! NVIDIA Optimizer's Control Panel and GPU-selector tabs).
//!
//! Windows: the real 3D settings of the driver's global profile through
//! NVAPI DRS (`Target::NvDrs`), each a lever with a fixed option list, plus
//! the one-click "performance levers" tweak (power management → prefer max
//! performance, low latency mode → on). Writes go through the elevated helper
//! (the profile database is machine-wide); originals are snapshotted first.
//!
//! Linux: NVIDIA's driver reads per-application profiles from
//! `~/.nv/nvidia-application-profiles-rc`. GridLock keeps one profile there,
//! `GridLock`, matched by a rule for every process, and edits only its own
//! keys (`Target::NvAppProfile`). Those keys are read by the OpenGL driver;
//! Vulkan games (including Proton/DXVK) mostly ignore them, which the page
//! says. No root needed.
//!
//! Per-app GPU preference (Windows): `HKCU\Software\Microsoft\DirectX\
//! UserGpuPreferences`, value name = the program's full path, the same switch
//! Windows' Graphics settings page writes.

use crate::Platform;
use gridlock_core::lever::{Domain, Lever};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};

pub struct Opt {
    pub label: &'static str,
    /// The stored value as text: a DWORD in decimal (Windows) or the JSON
    /// value of an application-profile key (`true`, `false`, `4`).
    pub value: &'static str,
    pub perf: bool,
}

pub struct Setting {
    pub slug: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub perf_label: &'static str,
    /// Only the OpenGL driver reads it (does nothing for DirectX/Vulkan).
    pub ogl_only: bool,
    /// Windows: DRS setting id. Linux: unused (0).
    pub drs: u32,
    /// Linux: application-profile key. Windows: unused ("").
    pub key: &'static str,
    pub options: &'static [Opt],
}

/// Windows DRS settings (ids and value enums from the NVAPI SDK, unchanged
/// from the legacy catalog).
pub const DRS: &[Setting] = &[
    Setting {
        slug: "power-mode",
        name: "Power Management Mode",
        desc: "Governs GPU clock behaviour. \"Prefer Maximum Performance\" holds clocks high — fewer 1%-low stutters from down-clocking between frames, at the cost of more power and heat. Works on all APIs.",
        perf_label: "Performance",
        ogl_only: false,
        drs: 0x1057_EB71,
        key: "",
        options: &[
            Opt { label: "Optimal Power", value: "5", perf: false },
            Opt { label: "Adaptive (Normal)", value: "0", perf: false },
            Opt { label: "Prefer Max Performance", value: "1", perf: true },
        ],
    },
    Setting {
        slug: "vsync",
        name: "Vertical Sync",
        desc: "Force Off uncaps frame rate (higher FPS, possible tearing). Force On caps to the monitor refresh.",
        perf_label: "Performance (Off)",
        ogl_only: false,
        drs: 0x00A8_79CF,
        key: "",
        options: &[
            Opt { label: "Use 3D App Setting", value: "1620202130", perf: false },
            Opt { label: "Force Off", value: "138504007", perf: true },
            Opt { label: "Force On", value: "1199655232", perf: false },
        ],
    },
    Setting {
        slug: "low-latency",
        name: "Low Latency Mode (Max Pre-Rendered Frames)",
        desc: "Frames the CPU may queue ahead of the GPU. 1 = lowest latency (\"On\"). Higher feels smoother but adds input lag. Applies to DirectX; Vulkan/OpenGL latency is driven by the engine.",
        perf_label: "Latency",
        ogl_only: false,
        drs: 0x007B_A09E,
        key: "",
        options: &[
            Opt { label: "Use 3D App Setting", value: "0", perf: false },
            Opt { label: "On (1 frame)", value: "1", perf: true },
            Opt { label: "2 frames", value: "2", perf: false },
            Opt { label: "3 frames", value: "3", perf: false },
        ],
    },
    Setting {
        slug: "shader-cache",
        name: "Shader Cache",
        desc: "Stores compiled shaders on disk so they aren't recompiled every launch — fewer first-run and traversal hitches (better 1% lows) across DirectX, Vulkan AND OpenGL. Modern drivers default this On; keep it On. Some \"optimizer\" tools wrongly disable it — this lets you confirm/restore it.",
        perf_label: "Performance (On)",
        ogl_only: false,
        drs: 0x0019_8FFF,
        key: "",
        options: &[Opt { label: "Off", value: "0", perf: false }, Opt { label: "On", value: "1", perf: true }],
    },
    Setting {
        slug: "fxaa",
        name: "FXAA (Fast Antialiasing)",
        desc: "Cheap post-process antialiasing. Off gives a small FPS gain and a sharper image. (Only applies when the game itself doesn't already drive AA.)",
        perf_label: "Performance (Off)",
        ogl_only: false,
        drs: 0x1074_C972,
        key: "",
        options: &[Opt { label: "Off", value: "0", perf: true }, Opt { label: "On", value: "1", perf: false }],
    },
    Setting {
        slug: "threaded-opt",
        name: "Threaded Optimization (OpenGL)",
        desc: "OpenGL ONLY — multi-threads the OpenGL driver. Helps a few OpenGL titles (Minecraft Java, emulators, older games); has NO effect on DirectX or Vulkan games. Written to the global profile, so a game with its own NVIDIA profile overrides it.",
        perf_label: "Performance",
        ogl_only: true,
        drs: 0x20D5_237B,
        key: "",
        options: &[
            Opt { label: "Auto", value: "0", perf: false },
            Opt { label: "Enable", value: "1", perf: true },
            Opt { label: "Disable", value: "2", perf: false },
        ],
    },
    Setting {
        slug: "triple-buffer",
        name: "Triple Buffering (OpenGL)",
        desc: "OpenGL ONLY, and only while OpenGL V-Sync is ON — smooths frame delivery without the usual V-Sync FPS penalty. Does nothing for DirectX/Vulkan, and nothing while V-Sync is Off (the performance default). Leave Off unless you run an OpenGL title with V-Sync on.",
        perf_label: "Smoothness",
        ogl_only: true,
        drs: 0x20FD_D83A,
        key: "",
        options: &[Opt { label: "Off", value: "0", perf: false }, Opt { label: "On", value: "1", perf: false }],
    },
];

/// (DRS id, performance value) of the one-click levers; each is a `perf`
/// option of [`DRS`] (checked by a test).
pub const PERF_LEVERS: &[(u32, u32)] = &[(0x1057_EB71, 1), (0x007B_A09E, 1)];

/// Linux application-profile keys GridLock offers (from the driver's key
/// documentation, `/usr/share/nvidia/nvidia-application-profiles-*-key-documentation`).
pub const PROFILE: &[Setting] = &[
    Setting {
        slug: "vsync",
        name: "Vertical Sync",
        desc: "Sync to vblank for OpenGL apps. Off uncaps the frame rate (possible tearing); On caps it to the monitor refresh. Vulkan and Proton games set V-Sync in their own options.",
        perf_label: "Performance (Off)",
        ogl_only: true,
        drs: 0,
        key: "GLSyncToVblank",
        options: &[Opt { label: "Force Off", value: "false", perf: true }, Opt { label: "Force On", value: "true", perf: false }],
    },
    Setting {
        slug: "gsync",
        name: "G-SYNC",
        desc: "Whether OpenGL apps may use G-SYNC / variable refresh on a capable monitor. Off forces fixed refresh.",
        perf_label: "Smoothness",
        ogl_only: true,
        drs: 0,
        key: "GLGSYNCAllowed",
        options: &[Opt { label: "Allowed", value: "true", perf: true }, Opt { label: "Off", value: "false", perf: false }],
    },
    Setting {
        slug: "shader-cache",
        name: "Shader Cache",
        desc: "Stores compiled OpenGL shaders on disk so they aren't recompiled every launch — fewer first-run hitches. The driver default is On; keep it On. Some tuning guides wrongly disable it — this lets you confirm/restore it.",
        perf_label: "Performance (On)",
        ogl_only: true,
        drs: 0,
        key: "GLShaderDiskCache",
        options: &[Opt { label: "On", value: "true", perf: true }, Opt { label: "Off", value: "false", perf: false }],
    },
    Setting {
        slug: "threaded-opt",
        name: "Threaded Optimization (OpenGL)",
        desc: "Multi-threads the OpenGL driver. Helps a few OpenGL titles (Minecraft Java, emulators, older games); no effect on Vulkan or Proton games.",
        perf_label: "Performance",
        ogl_only: true,
        drs: 0,
        key: "GLThreadedOptimizations",
        options: &[Opt { label: "Enable", value: "true", perf: true }, Opt { label: "Disable", value: "false", perf: false }],
    },
    Setting {
        slug: "aniso",
        name: "Anisotropic Filtering (OpenGL)",
        desc: "Forces texture filtering for OpenGL apps. Sharper textures at an angle, at a small cost on older cards. Most games set this themselves.",
        perf_label: "Quality",
        ogl_only: true,
        drs: 0,
        key: "GLLogMaxAniso",
        options: &[
            Opt { label: "Off", value: "0", perf: true },
            Opt { label: "2x", value: "1", perf: false },
            Opt { label: "4x", value: "2", perf: false },
            Opt { label: "8x", value: "3", perf: false },
            Opt { label: "16x", value: "4", perf: false },
        ],
    },
    Setting {
        slug: "sharpen",
        name: "Image Sharpening",
        desc: "Driver-side sharpening for OpenGL apps (useful with upscaling or a soft TAA). Off is the driver default.",
        perf_label: "Quality",
        ogl_only: true,
        drs: 0,
        key: "GLSharpenEnable",
        options: &[Opt { label: "Off", value: "false", perf: true }, Opt { label: "On", value: "true", perf: false }],
    },
    Setting {
        slug: "osd",
        name: "Graphics API indicator",
        desc: "Draws a small overlay naming the graphics API in use — handy to check whether a game runs on OpenGL (these settings apply) or Vulkan (they don't).",
        perf_label: "Diagnostic",
        ogl_only: true,
        drs: 0,
        key: "GLShowGraphicsOSD",
        options: &[Opt { label: "Hide", value: "false", perf: true }, Opt { label: "Show", value: "true", perf: false }],
    },
];

/// The settings this OS offers.
pub fn settings() -> &'static [Setting] {
    if cfg!(windows) { DRS } else { PROFILE }
}

pub fn setting(slug: &str) -> Option<&'static Setting> {
    settings().iter().find(|s| s.slug == slug)
}

pub fn lever_id(s: &Setting) -> String {
    if cfg!(windows) { format!("win.nvcpl.{}", s.slug) } else { format!("linux.nvprofile.{}", s.slug) }
}

/// Is this DRS id one GridLock may write (the Windows write policy)?
pub fn drs_allowed(id: u32) -> bool {
    DRS.iter().any(|s| s.drs == id)
}

/// Linux: the profile keys GridLock may write, and whether each is a boolean.
pub fn profile_key_is_bool(key: &str) -> Option<bool> {
    PROFILE.iter().find(|s| s.key == key).map(|s| s.options.iter().all(|o| o.value == "true" || o.value == "false"))
}

fn target(s: &Setting) -> Target {
    if cfg!(windows) { Target::NvDrs { setting: s.drs } } else { Target::NvAppProfile { key: s.key.into() } }
}

fn value_text(v: &Value) -> Option<String> {
    match v {
        Value::U32(n) => Some(n.to_string()),
        Value::Text(t) => Some(t.clone()),
        _ => None,
    }
}

fn stored(arg: &str) -> Value {
    if cfg!(windows) { Value::U32(arg.parse().unwrap_or(0)) } else { Value::text(arg) }
}

/// One setting as a lever: `Choice` over the option values; `default` puts
/// the driver default back (the setting is removed from the profile).
pub struct NvSetting {
    meta: TweakMeta,
    s: &'static Setting,
}

impl Lever for NvSetting {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let cur = io.read(&target(self.s)).map_err(Refusal::Unsupported)?;
        let mut options: Vec<String> = self.s.options.iter().map(|o| o.value.to_string()).collect();
        options.push("default".into());
        Ok(Domain::Choice { options, current: cur.as_ref().and_then(value_text) })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        self.domain(io)?;
        if arg == "default" {
            return Ok(vec![(target(self.s), None)]);
        }
        if !self.s.options.iter().any(|o| o.value == arg) {
            return Err(Refusal::NotAllowed(format!("{arg} isn't an option of {}", self.s.name)));
        }
        Ok(vec![(target(self.s), Some(stored(arg)))])
    }
}

/// Windows one-click: power management → prefer max performance, low latency mode → on.
pub struct PerfLevers {
    meta: TweakMeta,
}

impl Tweak for PerfLevers {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let mut v = Vec::new();
        for (id, val) in PERF_LEVERS {
            let t = Target::NvDrs { setting: *id };
            io.read(&t).map_err(Refusal::Unsupported)?;
            v.push((t, Some(Value::U32(*val))));
        }
        Ok(v)
    }
}

fn meta(id: &str, name: &str, desc: &str, place: &str) -> TweakMeta {
    TweakMeta::new(id, name, desc)
        .category(Category::Gpu)
        .tier(Tier::Safe)
        .privilege(if cfg!(windows) { Privilege::Admin } else { Privilege::User })
        .persistence(Persistence::Persistent)
        .place("nvidia", place)
}

/// Is there an NVIDIA GPU with its proprietary driver?
pub fn present(p: &Platform, gpus: &[gridlock_gpu::GpuInfo]) -> bool {
    let nv = gpus.iter().any(|g| g.vendor == gridlock_gpu::Vendor::Nvidia);
    if p.is_simulated() {
        return nv;
    }
    #[cfg(windows)]
    {
        nv && crate::windows::nvapi::available()
    }
    #[cfg(not(windows))]
    {
        nv && std::path::Path::new("/proc/driver/nvidia/version").exists()
    }
}

/// The Control Panel tweaks and levers, when an NVIDIA driver is present.
pub fn catalog(p: &Platform, gpus: &[gridlock_gpu::GpuInfo]) -> crate::latency::detect::Catalog {
    if !present(p, gpus) {
        return (Vec::new(), Vec::new());
    }
    let levers: Vec<Box<dyn Lever>> =
        settings().iter().map(|s| Box::new(NvSetting { meta: meta(&lever_id(s), s.name, s.desc, "cpl"), s }) as Box<dyn Lever>).collect();
    let mut tweaks: Vec<Box<dyn Tweak>> = Vec::new();
    if cfg!(windows) {
        tweaks.push(Box::new(PerfLevers {
            meta: meta(
                "win.nvcpl.perf-levers",
                "Power management: prefer max performance · Low latency mode: on",
                "Holds GPU clocks high between frames (fewer 1%-low stutters) and caps the render queue to one frame. Both are captured to Restore Points first, so this reverts cleanly — prove it with a before/after FPS capture.",
                "cpl_oneclick",
            ),
        }));
    }
    (tweaks, levers)
}

// ── Linux application-profiles file ─────────────────────────

pub const PROFILE_NAME: &str = "GridLock";

/// The rc file as JSON. The driver accepts `#` comment lines; anything else
/// that isn't plain JSON is left alone (GridLock won't rewrite a file it
/// can't fully understand).
pub fn rc_parse(text: &str) -> Result<serde_json::Value, String> {
    let body: String = text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
    if body.trim().is_empty() {
        return Ok(serde_json::json!({ "rules": [], "profiles": [] }));
    }
    let v: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| "the NVIDIA application profiles file isn't plain JSON, so GridLock leaves it alone".to_string())?;
    if !v.is_object() || (!v["rules"].is_null() && !v["rules"].is_array()) || (!v["profiles"].is_null() && !v["profiles"].is_array()) {
        return Err("the NVIDIA application profiles file has an unexpected layout, so GridLock leaves it alone".into());
    }
    Ok(v)
}

fn json_text(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// GridLock's value for `key`, if set.
pub fn rc_get(doc: &serde_json::Value, key: &str) -> Option<String> {
    doc["profiles"].as_array()?.iter().find(|p| p["name"] == PROFILE_NAME)?["settings"]
        .as_array()?
        .iter()
        .find(|s| s["key"] == key)
        .and_then(|s| json_text(&s["value"]))
}

/// Set (or with `None` remove) GridLock's value for `key`. An emptied
/// profile is removed with its rule.
pub fn rc_set(doc: &mut serde_json::Value, key: &str, value: Option<&str>) {
    use serde_json::{Value as J, json};
    for k in ["rules", "profiles"] {
        if !doc[k].is_array() {
            doc[k] = json!([]);
        }
    }
    let typed = |v: &str| -> J {
        match v {
            "true" => J::Bool(true),
            "false" => J::Bool(false),
            n => n.parse::<i64>().map(J::from).unwrap_or_else(|_| J::String(n.into())),
        }
    };
    let profiles = doc["profiles"].as_array_mut().expect("array");
    let idx = profiles.iter().position(|p| p["name"] == PROFILE_NAME);
    match (value, idx) {
        (Some(v), Some(i)) => {
            if !profiles[i]["settings"].is_array() {
                profiles[i]["settings"] = json!([]);
            }
            let settings = profiles[i]["settings"].as_array_mut().expect("array");
            match settings.iter_mut().find(|s| s["key"] == key) {
                Some(s) => s["value"] = typed(v),
                None => settings.push(json!({ "key": key, "value": typed(v) })),
            }
        }
        (Some(v), None) => profiles.push(json!({ "name": PROFILE_NAME, "settings": [{ "key": key, "value": typed(v) }] })),
        (None, Some(i)) => {
            if let Some(settings) = profiles[i]["settings"].as_array_mut() {
                settings.retain(|s| s["key"] != key);
            }
            if profiles[i]["settings"].as_array().is_none_or(|s| s.is_empty()) {
                profiles.remove(i);
            }
        }
        (None, None) => {}
    }
    let has_profile = doc["profiles"].as_array().is_some_and(|p| p.iter().any(|p| p["name"] == PROFILE_NAME));
    let rules = doc["rules"].as_array_mut().expect("array");
    let ours = |r: &J| r["profile"] == PROFILE_NAME;
    if has_profile && !rules.iter().any(ours) {
        // Last, so GridLock's global values apply after the defaults.
        rules.push(json!({ "pattern": { "feature": "true", "matches": "" }, "profile": PROFILE_NAME }));
    } else if !has_profile {
        rules.retain(|r| !ours(r));
    }
}

pub fn rc_is_empty(doc: &serde_json::Value) -> bool {
    doc.as_object().is_some_and(|o| o.keys().all(|k| k == "rules" || k == "profiles"))
        && doc["rules"].as_array().is_none_or(|a| a.is_empty())
        && doc["profiles"].as_array().is_none_or(|a| a.is_empty())
}

/// Allowed values for a profile key: the listed options of that key.
pub fn profile_value_allowed(key: &str, v: &str) -> bool {
    PROFILE.iter().find(|s| s.key == key).is_some_and(|s| s.options.iter().any(|o| o.value == v))
}

// ── Per-app GPU preference (Windows) ────────────────────────

/// A full path to a program GridLock may set a GPU preference for.
pub fn valid_exe_path(path: &str) -> bool {
    let p = path.trim();
    let lower = p.to_ascii_lowercase();
    p.len() <= 260
        && lower.ends_with(".exe")
        && p.as_bytes().get(1) == Some(&b':')
        && p.as_bytes().get(2) == Some(&b'\\')
        && p.as_bytes()[0].is_ascii_alphabetic()
        && !p.contains("..")
        && !p.chars().any(|c| c.is_control() || matches!(c, '/' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// `pref`: "2" high performance, "1" power saving, "0" let Windows decide.
pub struct GpuPref {
    meta: TweakMeta,
    path: String,
    pref: &'static str,
}

impl Tweak for GpuPref {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn desired(&self, _io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        Ok(vec![(
            Target::Registry { key: crate::wincat::DX_PREFS.into(), name: self.path.clone() },
            Some(Value::Text(format!("GpuPreference={};", self.pref))),
        )])
    }
}

/// Set one program's GPU preference (a normal engine change: original
/// snapshotted under `win.gpu-pref.<hash>`, restorable from Restore Points).
pub fn set_gpu_pref(p: &Platform, path: &str, pref: &str) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    let path = path.trim().to_string();
    if !valid_exe_path(&path) {
        return Response::err("Enter the full path to an .exe (like C:\\Games\\game.exe).");
    }
    let Some(pref) = ["0", "1", "2"].into_iter().find(|x| *x == pref) else {
        return Response::err("Unknown preference.");
    };
    if !cfg!(windows) && !p.is_simulated() {
        return Response::err("Per-app GPU preference is a Windows setting.");
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_ascii_lowercase().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    let file = path.rsplit('\\').next().unwrap_or(&path).to_string();
    let label = match pref {
        "2" => "high performance",
        "1" => "power saving",
        _ => "let Windows decide",
    };
    let t = GpuPref {
        meta: TweakMeta::new(format!("win.gpu-pref.{h:016x}"), format!("GPU preference: {file} → {label}"), &path)
            .category(Category::Gpu)
            .tier(Tier::Safe)
            .privilege(Privilege::User)
            .persistence(Persistence::Persistent),
        path,
        pref,
    };
    match t.apply(p.io(), &p.user_store()) {
        Ok(r) if r.already_applied => Response::ok(format!("{file} already uses {label}"), serde_json::Value::Null),
        Ok(_) => Response::ok(format!("GPU preference for {file}: {label} — reversible from Restore Points"), serde_json::Value::Null),
        Err(e) => Response::err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_levers_are_perf_options() {
        for (id, v) in PERF_LEVERS {
            let s = DRS.iter().find(|s| s.drs == *id).expect("in catalog");
            assert!(s.options.iter().any(|o| o.perf && o.value == v.to_string()), "{}", s.name);
        }
        // The vsync enum values are the SDK's (decimal of the hex constants).
        assert_eq!(0x6092_5292u32.to_string(), "1620202130");
        assert_eq!(0x0841_6747u32.to_string(), "138504007");
        assert_eq!(0x4781_4940u32.to_string(), "1199655232");
    }

    #[test]
    fn rc_file_edits_only_gridlock_profile() {
        let text = "# user file\n{ \"rules\": [ { \"pattern\": { \"feature\": \"procname\", \"matches\": \"game\" }, \"profile\": \"Mine\" } ],\n  \"profiles\": [ { \"name\": \"Mine\", \"settings\": [ { \"key\": \"GLSyncToVblank\", \"value\": true } ] } ] }";
        let mut doc = rc_parse(text).unwrap();
        assert_eq!(rc_get(&doc, "GLSyncToVblank"), None, "the user's own profile isn't GridLock's");
        rc_set(&mut doc, "GLSyncToVblank", Some("false"));
        rc_set(&mut doc, "GLLogMaxAniso", Some("4"));
        assert_eq!(rc_get(&doc, "GLSyncToVblank").as_deref(), Some("false"));
        assert_eq!(rc_get(&doc, "GLLogMaxAniso").as_deref(), Some("4"));
        assert_eq!(doc["rules"].as_array().unwrap().len(), 2);
        assert_eq!(doc["rules"][1]["profile"], PROFILE_NAME);
        rc_set(&mut doc, "GLSyncToVblank", None);
        rc_set(&mut doc, "GLLogMaxAniso", None);
        assert_eq!(doc["rules"].as_array().unwrap().len(), 1);
        assert_eq!(doc["profiles"][0]["name"], "Mine");
        let mut fresh = rc_parse("").unwrap();
        rc_set(&mut fresh, "GLShaderDiskCache", Some("true"));
        rc_set(&mut fresh, "GLShaderDiskCache", None);
        assert!(rc_is_empty(&fresh));
        assert!(rc_parse("{ rules: oops").is_err());
        assert!(profile_value_allowed("GLLogMaxAniso", "4") && !profile_value_allowed("GLLogMaxAniso", "9"));
        assert!(!profile_value_allowed("GLSELinuxBooleans", "true"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_profile_lever_round_trip_in_simulation() {
        let t = tempfile::tempdir().unwrap();
        let w = |p: &str, s: &str| {
            let f = t.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        let d = "sys/class/drm/card0/device";
        w(&format!("{d}/vendor"), "0x10de\n");
        w(&format!("{d}/device"), "0x2d04\n");
        w(&format!("{d}/uevent"), "DRIVER=nvidia\nPCI_SLOT_NAME=0000:01:00.0\n");
        let p = Platform::simulated(t.path().to_path_buf());
        let gpus = p.gpus();
        let (_, levers) = catalog(&p, &gpus);
        let l = levers.iter().find(|l| l.meta().id == "linux.nvprofile.vsync").expect("vsync lever");
        let store = p.user_store();
        use gridlock_core::lever::WithArg;
        assert!(WithArg { lever: l.as_ref(), arg: "maybe".into() }.apply(p.io(), &store).is_err(), "only listed options");
        WithArg { lever: l.as_ref(), arg: "false".into() }.apply(p.io(), &store).unwrap();
        let rc = std::fs::read_to_string(t.path().join("sim/nvidia-application-profiles-rc")).unwrap();
        assert!(rc.contains("\"GLSyncToVblank\"") && rc.contains("false"), "{rc}");
        gridlock_core::engine::rollback_tweak("linux.nvprofile.vsync", p.io(), &store).unwrap();
        assert!(!t.path().join("sim/nvidia-application-profiles-rc").exists(), "an emptied file GridLock made is removed");
    }

    #[test]
    fn exe_paths() {
        assert!(valid_exe_path("C:\\Games\\Cyberpunk 2077\\bin\\x64\\Cyberpunk2077.exe"));
        for bad in ["game.exe", "C:\\Games\\..\\x.exe", "C:\\a\\b.txt", "\\\\server\\share\\x.exe", "C:/x.exe"] {
            assert!(!valid_exe_path(bad), "{bad}");
        }
    }
}
