//! Reference panel: Game FPS Boost — mirrors src/panels/FpsBoost.tsx (incl. the
//! fps-gamedvr-policy + fps-powerthrottle tweaks). This is the shape every other
//! native panel copies: catalog data → section cards → ON/OFF rows → one-click
//! apply/revert → status via `app.toast`. Backend calls go through the dry-run
//! `backend` bridge until wired to the real tauri-free core.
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
    RegTweak { id: "fps-gamemode", name: "Windows Game Mode", desc: "Prioritizes the foreground game; parks background activity. Microsoft's own switch — anti-cheat safe.", key: "HKCU:\\Software\\Microsoft\\GameBar", vname: "AutoGameModeEnabled", on: "1", off: "0", kind: "dword" },
    RegTweak { id: "fps-gamedvr", name: "Disable Game DVR / background capture", desc: "Stops the Xbox capture pipeline recording in the background — frees GPU encode + RAM.", key: "HKCU:\\System\\GameConfigStore", vname: "GameDVR_Enabled", on: "0", off: "1", kind: "dword" },
    RegTweak { id: "fps-fse", name: "Disable Fullscreen Optimizations", desc: "Forces classic exclusive fullscreen — lower latency in some titles; loses fast alt-tab.", key: "HKCU:\\System\\GameConfigStore", vname: "GameDVR_FSEBehaviorMode", on: "2", off: "0", kind: "dword" },
    RegTweak { id: "fps-hags", name: "Hardware-Accelerated GPU Scheduling", desc: "GPU manages its own scheduling queue — lower latency on RTX-class cards. Requires reboot.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers", vname: "HwSchMode", on: "2", off: "1", kind: "dword" },
    RegTweak { id: "fps-gamedvr-policy", name: "Force-disable Game DVR (machine policy)", desc: "System-wide policy that keeps Game DVR off even when a Windows update flips the per-user switch.", key: "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\GameDVR", vname: "AllowGameDVR", on: "0", off: "1", kind: "dword" },
];
const SCHEDULER: &[RegTweak] = &[
    RegTweak { id: "fps-sysresp", name: "System responsiveness: favor games", desc: "Lowers the CPU share reserved for background multimedia from 20% to 10%.", key: MMPROF, vname: "SystemResponsiveness", on: "10", off: "20", kind: "dword" },
    RegTweak { id: "fps-netthrottle", name: "Disable network throttling", desc: "Removes the ~10-packets/ms cap Windows applies during multimedia — fewer latency spikes online.", key: MMPROF, vname: "NetworkThrottlingIndex", on: "4294967295", off: "10", kind: "dword" },
    RegTweak { id: "fps-prisep", name: "Foreground app CPU boost", desc: "Win32PrioritySeparation 0x26 — longer, weighted timeslices for the focused game.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl", vname: "Win32PrioritySeparation", on: "38", off: "2", kind: "dword" },
    RegTweak { id: "fps-powerthrottle", name: "Disable power throttling (foreground)", desc: "Turns off EcoQoS throttling so the game's threads keep full clocks — better 1% lows, esp. on laptops.", key: "HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Power\\PowerThrottling", vname: "PowerThrottlingOff", on: "1", off: "0", kind: "dword" },
];
const INPUT: &[RegTweak] = &[
    RegTweak { id: "fps-mouseaccel", name: "Disable mouse acceleration", desc: "Raw 1:1 mouse input — the first thing every FPS player turns off.", key: "HKCU:\\Control Panel\\Mouse", vname: "MouseSpeed", on: "0", off: "1", kind: "string" },
    RegTweak { id: "fps-visualfx", name: "Visual effects: best performance", desc: "Explorer animations/shadows to the performance preset. Sign out/in to fully apply.", key: "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects", vname: "VisualFXSetting", on: "2", off: "0", kind: "dword" },
    RegTweak { id: "fps-transparency", name: "Disable window transparency", desc: "Removes acrylic/blur compositing cost — a little GPU headroom back.", key: "HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", vname: "EnableTransparency", on: "0", off: "1", kind: "dword" },
];

#[derive(Default)]
pub struct FpsState { pub on: HashMap<&'static str, bool> }

fn toggle(app: &mut GridLockApp, tw: &RegTweak, on: bool) {
    app.fps.on.insert(tw.id, on);
    let r = backend::apply_reg(tw.key, tw.vname, if on { tw.on } else { tw.off }, tw.kind);
    app.toast(if r.ok { "✓" } else { "✕" }, r.msg);
}

fn boost_all(app: &mut GridLockApp, on: bool) {
    let (mut ok, mut fail) = (0u32, 0u32);
    for tw in PIPELINE.iter().chain(SCHEDULER.iter()).chain(INPUT.iter()) {
        app.fps.on.insert(tw.id, on);
        if backend::apply_reg(tw.key, tw.vname, if on { tw.on } else { tw.off }, tw.kind).ok { ok += 1; } else { fail += 1; }
    }
    let p = backend::set_power(on);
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
