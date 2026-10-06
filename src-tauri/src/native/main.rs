//! GridLock native shell (egui/eframe) — the WebView2-free UI.
//!
//! TRANSITIONAL: this bin builds ALONGSIDE the Tauri app (feature `native`) so
//! panels are ported one at a time without ever breaking the shipping app. Every
//! mutating system call goes through `backend.rs` — those calls are REAL (same
//! regcore allowlist/deny-list gate as the Tauri app), and revert restores the
//! captured originals. When all 16 panels are live here, the Tauri bin
//! + WebView2 dependency get deleted and this becomes `gridlock.exe`.
//!
//! Build/run:  cargo run --features native --bin gridlock-native
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)] // scaffold: palette/nav fields fill in as panels land

mod backend;
mod panels;

// Shared backend cores pulled in from the main crate tree (both are self-contained
// + tauri-free, so the native bin compiles them directly — no lib split needed
// yet). `watchdog` provides the single-source registry deny-list that `regcore`
// gates against, so the protected-key boundary is identical to the Tauri app.
#[path = "../watchdog.rs"]
mod watchdog;
#[path = "../regcore.rs"]
mod regcore;
// Tauri-free power-plan switch (scheme GUIDs + powrprof FFI) — same source the
// Tauri `power.rs` re-exports, so the power plan behaves identically in both apps.
#[path = "../powercore.rs"]
mod powercore;

use eframe::egui;

// ── Palette — mirrors src/styles/main.css :root ──────────────
pub mod theme {
    use eframe::egui::Color32;
    pub const BG: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x0f);
    pub const BG2: Color32 = Color32::from_rgb(0x11, 0x11, 0x18);
    pub const BG3: Color32 = Color32::from_rgb(0x16, 0x16, 0x1e);
    pub const BG4: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x26);
    pub const BG5: Color32 = Color32::from_rgb(0x22, 0x22, 0x2e);
    pub const ACCENT: Color32 = Color32::from_rgb(0x34, 0x98, 0xdb);
    pub const ACCENT3: Color32 = Color32::from_rgb(0x1f, 0x63, 0x91);
    pub const TEXT: Color32 = Color32::from_rgb(0xf8, 0xfa, 0xfc);
    pub const TEXT2: Color32 = Color32::from_rgb(0x94, 0xa3, 0xb8);
    pub const TEXT3: Color32 = Color32::from_rgb(0x47, 0x55, 0x69);
    pub const OK: Color32 = Color32::from_rgb(0x2e, 0xcc, 0x71);
    pub const WARN: Color32 = Color32::from_rgb(0xd9, 0xa4, 0x41);
    pub const DANGER: Color32 = Color32::from_rgb(0xe7, 0x4c, 0x3c);
}

// ── Nav model — mirrors src/shell/Sidebar.tsx SECTIONS ───────
struct NavItem { id: &'static str, icon: &'static str, label: &'static str }
struct NavSection { label: &'static str, items: &'static [NavItem] }
const SECTIONS: &[NavSection] = &[
    NavSection { label: "Overview", items: &[
        NavItem { id: "dashboard", icon: "▦", label: "Dashboard" },
        NavItem { id: "sysmon", icon: "▤", label: "System Monitor" },
    ] },
    NavSection { label: "Security", items: &[
        NavItem { id: "security", icon: "🛡", label: "Security Center" },
        NavItem { id: "exe", icon: "⚡", label: "EXE Interceptor" },
        NavItem { id: "vpn", icon: "🌐", label: "VPN Manager" },
    ] },
    NavSection { label: "Hardware", items: &[
        NavItem { id: "overclock", icon: "🔥", label: "Overclock Suite" },
        NavItem { id: "nvidia", icon: "🎮", label: "NVIDIA Optimizer" },
        NavItem { id: "display", icon: "🖥", label: "Display & Monitors" },
        NavItem { id: "msimode", icon: "🧩", label: "MSI / IRQ Affinity" },
    ] },
    NavSection { label: "Optimization", items: &[
        NavItem { id: "tweaks", icon: "⚙", label: "System Tweaks" },
        NavItem { id: "restore", icon: "↩", label: "Restore Points" },
        NavItem { id: "registry", icon: "📝", label: "Registry Editor" },
        NavItem { id: "fps", icon: "🎯", label: "Game FPS Boost" },
        NavItem { id: "debloat", icon: "🧹", label: "DeBloater" },
    ] },
    NavSection { label: "Repair", items: &[
        NavItem { id: "troubleshoot", icon: "🔧", label: "Troubleshooter" },
        NavItem { id: "theme", icon: "🎨", label: "Theme Builder" },
    ] },
];

fn title_for(id: &str) -> &'static str {
    match id {
        "dashboard" => "Dashboard", "sysmon" => "System Monitor",
        "security" => "Security Center", "exe" => "EXE Interceptor", "vpn" => "VPN Manager",
        "overclock" => "Overclock Suite", "nvidia" => "NVIDIA Optimizer",
        "display" => "Display & Monitors", "msimode" => "MSI Mode & IRQ Affinity",
        "tweaks" => "System Tweaks", "restore" => "Restore Points",
        "registry" => "Registry Editor", "fps" => "Game FPS Boost",
        "debloat" => "DeBloater", "troubleshoot" => "Troubleshooter", "theme" => "Theme Builder",
        _ => "GridLock",
    }
}

pub struct Toast { pub icon: String, pub msg: String }

pub struct GridLockApp {
    pub active: String,
    pub toasts: Vec<Toast>,
    pub fps: panels::fps::FpsState,
}

impl GridLockApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_theme(&cc.egui_ctx);
        Self { active: "fps".into(), toasts: Vec::new(), fps: panels::fps::FpsState::default() }
    }
    pub fn toast(&mut self, icon: &str, msg: impl Into<String>) {
        self.toasts.push(Toast { icon: icon.into(), msg: msg.into() });
        if self.toasts.len() > 8 { self.toasts.remove(0); }
    }
}

fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = theme::BG;
    v.window_fill = theme::BG2;
    v.extreme_bg_color = theme::BG3;
    v.override_text_color = Some(theme::TEXT);
    v.widgets.noninteractive.bg_fill = theme::BG3;
    v.widgets.inactive.bg_fill = theme::BG4;
    v.widgets.hovered.bg_fill = theme::BG5;
    v.widgets.active.bg_fill = theme::ACCENT;
    v.selection.bg_fill = theme::ACCENT3;
    ctx.set_visuals(v);
}

impl eframe::App for GridLockApp {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        egui::SidePanel::left("nav").exact_width(224.0).show(ctx, |ui| {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("⬢ GridLock").color(theme::ACCENT).heading());
            ui.label(egui::RichText::new("native · no webview").color(theme::TEXT3).small());
            ui.add_space(6.0);
            let mut nav: Option<String> = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for sec in SECTIONS {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(sec.label.to_uppercase()).color(theme::TEXT3).small());
                    for it in sec.items {
                        let sel = self.active == it.id;
                        if ui.selectable_label(sel, format!("{}  {}", it.icon, it.label)).clicked() {
                            nav = Some(it.id.to_string());
                        }
                    }
                }
            });
            if let Some(id) = nav { self.active = id; }
        });

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(title_for(&self.active)).color(theme::TEXT).heading());
            ui.add_space(8.0);
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.add_space(3.0);
            match self.toasts.last() {
                Some(t) => ui.label(egui::RichText::new(format!("{}  {}", t.icon, t.msg)).color(theme::TEXT2).small()),
                None => ui.label(egui::RichText::new("Ready · native shell (preview — changes are real)").color(theme::TEXT3).small()),
            };
            ui.add_space(3.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.active.as_str() {
                "fps" => panels::fps::render(self, ui),
                other => panels::stub(ui, title_for(other)),
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("GridLock"),
        ..Default::default()
    };
    eframe::run_native("GridLock", opts, Box::new(|cc| Ok(Box::new(GridLockApp::new(cc)))))
}
