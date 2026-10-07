//! Reference panel: Game FPS Boost — mirrors src/panels/FpsBoost.tsx (incl. the
//! fps-gamedvr-policy + fps-powerthrottle tweaks). This is the shape every other
//! native panel copies: catalog data → section cards → ON/OFF rows → one-click
//! apply/revert → status via `app.toast`. Backend calls are REAL (registry +
//! power plan via the `backend` bridge, which restores captured originals).
//! Ids match the React panels so both UIs name the same tweak the same way.
use crate::{backend, theme, GridLockApp};
use eframe::egui;
use std::collections::HashMap;

pub struct RegTweak {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub key: &'static str,
    pub vname: &'static str,
    pub on: &'static str,
    pub off: &'static str,
    pub kind: &'static str,
}

const MMPROF: &str = "HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile";

const PIPELINE: &[RegTweak] = &[
    RegTweak { id: "gamemode", name: "Windows Game Mode", desc: "Prioritizes the foreground game; parks background activity. Microsoft's own switch — anti-cheat safe.", key: "HKCU:\\Software\\Microsoft\\GameBar", vname: "AutoGameModeEnabled", on: "1", off: "0", kind: "dword" },
    RegTweak { id: "gamedvr", name: "Disable Game DVR / background capture", desc: "Stops the Xbox capture pipeline recording in the background — frees GPU encode + RAM.", key: "HKCU:\\System\\GameConfigStore", vname: "GameDVR_Enabled", on: "0", off: "1", kind: "dword" },
    RegTweak { id: "fse", name: "Disable Fullscreen Optimizations", desc: "Classic exclusive fullscreen — lower latency in some titles, no change in others; loses fast alt-tab.", key: "HKCU:\\System\\GameConfigStore", vname: "GameDVR_FSEBehaviorMode", on: "2", off: "0", kind: "dword" },
    RegTweak { id: "hags", name: "Hardware-Accelerated GPU Scheduling", desc: "GPU manages its own scheduling queue — effect varies by GPU, driver and game. Requires reboot.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers", vname: "HwSchMode", on: "2", off: "1", kind: "dword" },
    RegTweak { id: "fps-gamedvr-policy", name: "Force-disable Game DVR (machine policy)", desc: "System-wide policy that keeps Game DVR off even when a Windows update flips the per-user switch.", key: "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\GameDVR", vname: "AllowGameDVR", on: "0", off: "1", kind: "dword" },
];
const SCHEDULER: &[RegTweak] = &[
    RegTweak { id: "fps-sysresp", name: "System responsiveness: favor games", desc: "MMCSS reserve 20% → 10%. Only affects threads registered with the multimedia scheduler; game-dependent.", key: MMPROF, vname: "SystemResponsiveness", on: "10", off: "20", kind: "dword" },
    RegTweak { id: "fps-netthrottle", name: "Disable network throttling", desc: "Removes the multimedia-playback packet-processing limit. Can raise throughput on fast links; no controlled evidence it changes game ping.", key: MMPROF, vname: "NetworkThrottlingIndex", on: "4294967295", off: "10", kind: "dword" },
    RegTweak { id: "fps-prisep", name: "Foreground app CPU boost", desc: "Win32PrioritySeparation 0x26 — longer, weighted timeslices for the focused game.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl", vname: "Win32PrioritySeparation", on: "38", off: "2", kind: "dword" },
    RegTweak { id: "tw-powerthrottle", name: "Disable power throttling (foreground)", desc: "Turns off EcoQoS power throttling — may steady clocks on laptops; often no change on desktops.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Power\\PowerThrottling", vname: "PowerThrottlingOff", on: "1", off: "0", kind: "dword" },
];
const INPUT: &[RegTweak] = &[
    RegTweak { id: "fps-mouseaccel", name: "Disable mouse acceleration", desc: "Raw 1:1 mouse input — the first thing every FPS player turns off.", key: "HKCU:\\Control Panel\\Mouse", vname: "MouseSpeed", on: "0", off: "1", kind: "string" },
    RegTweak { id: "visualfx", name: "Visual effects: best performance", desc: "Explorer animations/shadows to the performance preset. Sign out/in to fully apply.", key: "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects", vname: "VisualFXSetting", on: "2", off: "0", kind: "dword" },
    RegTweak { id: "transparency", name: "Disable window transparency", desc: "Removes acrylic/blur compositing cost — a little GPU headroom back.", key: "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", vname: "EnableTransparency", on: "0", off: "1", kind: "dword" },
];

#[derive(Default)]
pub struct FpsState {
    pub on: HashMap<&'static str, bool>,
    loaded: bool,
}

fn all_tweaks() -> impl Iterator<Item = &'static RegTweak> {
    PIPELINE.iter().chain(SCHEDULER.iter()).chain(INPUT.iter())
}

// Show the machine's real state, not an assumed all-OFF: a row is ON only when
// the registry currently holds the tweak's ON value.
fn load_state(app: &mut GridLockApp) {
    for tw in all_tweaks() {
        let on = backend::read_reg(tw.key, tw.vname).as_deref() == Some(tw.on);
        app.fps.on.insert(tw.id, on);
    }
    app.fps.loaded = true;
}

fn set_one(tw: &RegTweak, on: bool) -> backend::Outcome {
    if on {
        backend::apply_reg(tw.key, tw.vname, tw.on, tw.kind)
    } else {
        backend::revert_reg(tw.key, tw.vname, tw.off, tw.kind)
    }
}

fn toggle(app: &mut GridLockApp, tw: &RegTweak, on: bool) {
    let r = set_one(tw, on);
    if r.ok {
        app.fps.on.insert(tw.id, on);
    }
    app.toast(if r.ok { "✓" } else { "✕" }, r.msg);
}

fn boost_all(app: &mut GridLockApp, on: bool) {
    let (mut ok, mut fail) = (0u32, 0u32);
    for tw in all_tweaks() {
        if set_one(tw, on).ok {
            app.fps.on.insert(tw.id, on);
            ok += 1;
        } else {
            fail += 1;
        }
    }
    let p = if on { backend::boost_power() } else { backend::revert_power() };
    let verb = if on { "Boost" } else { "Revert" };
    let blocked = if fail > 0 { format!(", {fail} need admin/blocked") } else { String::new() };
    app.toast(if fail == 0 { "🚀" } else { "⚠" }, format!("{verb}: {ok} applied{blocked}; {}", p.msg));
}

fn card(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none().fill(theme::BG2).rounding(8.0).inner_margin(12.0).show(ui, |ui| body(ui));
    ui.add_space(8.0);
}

fn group(ui: &mut egui::Ui, app: &mut GridLockApp, title: &str, tweaks: &'static [RegTweak]) {
    let states: Vec<bool> = tweaks.iter().map(|t| *app.fps.on.get(t.id).unwrap_or(&false)).collect();
    let mut clicked: Option<(usize, bool)> = None;
    card(ui, |ui| {
        ui.label(egui::RichText::new(title).color(theme::TEXT).strong());
        ui.add_space(6.0);
        for (i, tw) in tweaks.iter().enumerate() {
            ui.label(egui::RichText::new(tw.name).color(theme::TEXT));
            ui.label(egui::RichText::new(tw.desc).color(theme::TEXT3).small());
            ui.horizontal(|ui| {
                if ui.add(egui::SelectableLabel::new(states[i], "ON")).clicked() { clicked = Some((i, true)); }
                if ui.add(egui::SelectableLabel::new(!states[i], "OFF")).clicked() { clicked = Some((i, false)); }
            });
            ui.add_space(6.0);
        }
    });
    if let Some((i, on)) = clicked { toggle(app, &tweaks[i], on); }
}

pub fn render(app: &mut GridLockApp, ui: &mut egui::Ui) {
    if !app.fps.loaded {
        load_state(app);
    }
    ui.add_space(8.0);
    card(ui, |ui| {
        ui.label(egui::RichText::new("🛡  Anti-cheat safe").color(theme::OK).strong());
        ui.label(
            egui::RichText::new(
                "Only standard Windows + driver settings — nothing touches TPM, Secure Boot, memory \
                 integrity (VBS/HVCI), test signing or kernel drivers. One click to boost, one to revert.",
            )
            .color(theme::TEXT2)
            .small(),
        );
    });

    let mut boost: Option<bool> = None;
    card(ui, |ui| {
        ui.label(egui::RichText::new("One-Click Boost").color(theme::TEXT).strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(egui::RichText::new("🚀 Boost Everything").color(theme::TEXT)).fill(theme::ACCENT)).clicked() { boost = Some(true); }
            if ui.button("↩ Revert All").clicked() { boost = Some(false); }
        });
    });
    if let Some(on) = boost { boost_all(app, on); }

    group(ui, app, "Gaming Pipeline", PIPELINE);
    group(ui, app, "CPU Scheduler & Network", SCHEDULER);
    group(ui, app, "Input & Visuals", INPUT);
}
