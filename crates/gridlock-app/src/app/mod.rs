//! The GridLock window. Runs unprivileged; every system change either goes
//! through the privileged helper (admin tweaks, levers, actions, VPN) or,
//! for per-user settings, through the same engine in-process. Slow work runs
//! on worker threads so the UI never blocks; nothing repaints unless
//! something changed (live metrics tick once a second).
//!
//! The panels and their grouping are the legacy app's (`src/shell/nav.ts`);
//! each panel lives in `panels/`.

use crate::theme::*;
use crate::widgets::*;
use eframe::egui::{self, Align, Align2, Color32, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Stroke, Ui};
use gridlock_core::lever::Domain;
use gridlock_core::protocol::{Request, Response};
use gridlock_core::snapshot::SnapshotEntry;
use gridlock_core::target::show;
use gridlock_core::tweak::{Detection, Persistence, Plan, Privilege, Tier};
use gridlock_core::{Refusal, Tweak, engine};
use gridlock_gpu::{Capability, GpuInfo, Telemetry, Vendor};
use gridlock_platform::{Check, Platform, VpnStatus};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

mod actions;
mod chrome;
mod dialogs;
mod events;
mod nav;
mod palette;
mod scan;
mod types;

pub use nav::*;
use scan::scan;
pub use types::*;

pub const HISTORY: usize = 60;

pub struct GridLockApp {
    pub platform: Arc<Platform>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub panel: Panel,
    pub scan: Option<Scan>,
    pub busy: Option<String>,
    telemetry_inflight: bool,
    last_telemetry: Option<Instant>,
    pub toast: Option<(String, bool, Instant)>,
    pub dialog: Option<Dialog>,
    palette: Option<(String, usize)>,
    pub sys: Option<sysinfo::System>,
    pub disks: Option<sysinfo::Disks>,
    pub cpu: f32,
    pub mem: (u64, u64),
    last_metrics: Instant,
    last_disk: Option<Instant>,
    pub disk: Option<(String, u64, u64)>,
    pub cpu_hist: VecDeque<f32>,
    pub mem_hist: VecDeque<f32>,
    pub gpu_hist: VecDeque<f32>,
    pub temp_hist: VecDeque<f32>,
    pub telemetry: Vec<Option<Telemetry>>,
    pub data: HashMap<String, Value>,
    inflight: HashSet<String>,
    pub drafts: HashMap<String, String>,
    pub tabs: HashMap<Panel, &'static str>,
    pub events: Vec<(SystemTime, String, bool)>,
    pub procs: Vec<ProcRow>,
    pub procs_paused: bool,
    last_procs: Option<Instant>,
    pub import_name: String,
    pub import_text: String,
    pub ks_tunnel: Option<String>,
    pub accent_draft: Color32,
    /// The interceptor's latest verdicts, newest first.
    pub intercepts: VecDeque<gridlock_platform::scan::verdict::Verdict>,
    /// The automatic update check is on (per-user setting).
    pub update_auto: bool,
    update_checked: Option<Instant>,
    pub update_hidden: bool,
    /// Linux: the version the helper just installed (restart to use it).
    pub update_restart: Option<String>,
}

impl GridLockApp {
    pub fn new(cc: &eframe::CreationContext<'_>, platform: Platform) -> Self {
        load_accent();
        apply(&cc.egui_ctx);
        let (tx, rx) = channel();
        let mut app = GridLockApp {
            platform: Arc::new(platform),
            tx,
            rx,
            panel: Panel::Dashboard,
            scan: None,
            busy: None,
            telemetry_inflight: false,
            last_telemetry: None,
            toast: None,
            dialog: None,
            palette: None,
            sys: sysinfo::System::new().ok(),
            disks: sysinfo::Disks::new_with_refreshed_list().ok(),
            cpu: 0.0,
            mem: (0, 0),
            last_metrics: Instant::now() - Duration::from_secs(5),
            last_disk: None,
            disk: None,
            cpu_hist: VecDeque::with_capacity(HISTORY),
            mem_hist: VecDeque::with_capacity(HISTORY),
            gpu_hist: VecDeque::with_capacity(HISTORY),
            temp_hist: VecDeque::with_capacity(HISTORY),
            telemetry: Vec::new(),
            data: HashMap::new(),
            inflight: HashSet::new(),
            drafts: HashMap::new(),
            tabs: HashMap::new(),
            events: Vec::new(),
            procs: Vec::new(),
            procs_paused: false,
            last_procs: None,
            import_name: String::new(),
            import_text: String::new(),
            ks_tunnel: None,
            accent_draft: accent(),
            intercepts: VecDeque::new(),
            update_auto: gridlock_platform::update::auto_check(),
            update_checked: None,
            update_hidden: false,
            update_restart: None,
        };
        app.rescan(&cc.egui_ctx);
        app
    }

    // Background work
    fn spawn(&self, ctx: &egui::Context, f: impl FnOnce(&Platform) -> Msg + Send + 'static) {
        let (p, tx, ctx) = (self.platform.clone(), self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&p));
            ctx.request_repaint();
        });
    }

    fn rescan(&mut self, ctx: &egui::Context) {
        self.spawn(ctx, |p| Msg::Scanned(Box::new(scan(p))));
    }

    fn run_job(&mut self, ctx: &egui::Context, label: &str, key: Option<String>, f: impl FnOnce(&Platform) -> Response + Send + 'static) {
        if self.busy.is_some() {
            return; // one change at a time
        }
        self.busy = Some(label.to_string());
        self.spawn(ctx, move |p| Msg::Done(f(p), key));
    }

    /// A panel's data: cached value, or `None` while it loads (first call
    /// starts the load).
    pub fn want(&self, key: &str, acts: &mut Vec<Action>) -> Option<&Value> {
        match self.data.get(key) {
            Some(v) => Some(v),
            None => {
                if !self.inflight.contains(key) {
                    acts.push(Action::Query(key.to_string()));
                }
                None
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn loading(&self, key: &str) -> bool {
        self.inflight.contains(key)
    }

    pub fn tab(&self, p: Panel, default: &'static str) -> &'static str {
        self.tabs.get(&p).copied().unwrap_or(default)
    }

    pub fn draft(&self, key: &str) -> Option<&str> {
        self.drafts.get(key).map(String::as_str)
    }

    pub fn tweak(&self, id: &str) -> Option<&TweakView> {
        self.scan.as_ref()?.tweaks.iter().find(|t| t.id == id)
    }

    pub fn lever(&self, id: &str) -> Option<&LeverView> {
        self.scan.as_ref()?.levers.iter().find(|t| t.id == id)
    }

    pub fn entries(&self, admin: bool) -> Vec<SnapshotEntry> {
        let Some(s) = &self.scan else { return Vec::new() };
        let r = if admin { &s.admin_entries } else { &s.user_entries };
        r.clone().unwrap_or_default()
    }

    pub fn visible(&self, p: Panel) -> bool {
        match (p, &self.scan) {
            (Panel::Nvidia, Some(s)) => s.has_nvidia(),
            (Panel::Amd, Some(s)) => s.has_amd(),
            _ => true,
        }
    }
}
#[cfg(test)]
impl GridLockApp {
    pub fn scanned(&self) -> bool {
        self.scan.is_some()
    }
    pub fn idle(&self) -> bool {
        self.busy.is_none()
    }
    pub fn bundle_ready(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Bundle { items: Some(_), .. }))
    }
    #[cfg(not(windows))] // used by the Linux-only UI test
    pub fn preview_ready(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Preview { plan: Some(_), .. }))
    }
    pub fn last_toast(&self) -> Option<(String, bool)> {
        self.toast.as_ref().map(|(m, ok, _)| (m.clone(), *ok))
    }
}

impl eframe::App for GridLockApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let mut acts = Vec::new();
        // Update check: at start and every six hours, unless switched off.
        if self.update_auto
            && !self.platform.is_simulated()
            && self.update_checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(6 * 3600))
        {
            self.update_checked = Some(Instant::now());
            acts.push(Action::Refresh("update".into()));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.palette = if self.palette.is_some() { None } else { Some((String::new(), 0)) };
        }

        egui::Panel::top("titlebar").exact_size(36.0).resizable(false).show_separator_line(false).frame(Frame::new().fill(BG2)).show(
            ui,
            |ui| {
                ui.horizontal_centered(|ui| self.titlebar(ui));
                let r = ui.max_rect();
                ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, BORDER));
            },
        );

        egui::Panel::left("sidebar").exact_size(216.0).resizable(false).show_separator_line(false).frame(Frame::new().fill(BG2)).show(
            ui,
            |ui| {
                let r = ui.max_rect();
                ui.painter().vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, BORDER));
                self.sidebar(ui, &mut acts);
            },
        );

        // Main column: 20/24/32 padding, at most 1240 wide, centred.
        egui::CentralPanel::no_frame().frame(Frame::new().fill(BG)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                let w = (full.width() - 48.0).clamp(200.0, 1240.0);
                let x = full.left() + ((full.width() - w) / 2.0).max(24.0);
                let col = Rect::from_min_size(egui::pos2(x, full.top() + 20.0), egui::vec2(w, f32::INFINITY));
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(col).layout(Layout::top_down(Align::Min)), |ui| {
                    ui.set_width(w);
                    crate::panels::repair::update_banner(self, ui, &mut acts);
                    crate::panels::show(self, ui, &mut acts);
                });
                ui.allocate_rect(Rect::from_min_max(full.min, egui::pos2(full.right(), r.response.rect.bottom() + 32.0)), Sense::hover());
            });
        });

        // Toast (`.notif`): bottom right, bg4, hairline, float shadow.
        if let Some((msg, ok, at)) = &self.toast {
            let (msg, ok, at) = (msg.clone(), *ok, *at);
            if ok && at.elapsed() > Duration::from_secs(6) {
                self.toast = None;
            } else {
                egui::Area::new(egui::Id::unique("toast"))
                    .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
                    .order(egui::Order::Foreground)
                    .show(&ctx, |ui| {
                        Frame::new()
                            .fill(BG4)
                            .stroke(Stroke::new(1.0, if ok { BORDER2 } else { RED.gamma_multiply(0.5) }))
                            .corner_radius(CornerRadius::same(R))
                            .inner_margin(Margin::symmetric(12, 7))
                            .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) })
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.horizontal(|ui| {
                                    tag(ui, if ok { "done" } else { "failed" }, if ok { GREEN } else { RED });
                                    ui.add(egui::Label::new(RichText::new(&msg).size(12.0).color(TEXT)).wrap());
                                    if quiet_button(ui, "Dismiss", true).clicked() {
                                        self.toast = None;
                                    }
                                });
                            });
                    });
            }
        }

        self.dialog_ui(&ctx, &mut acts);
        self.palette_ui(&ctx, &mut acts);
        self.handle(&ctx, acts);
    }
}
