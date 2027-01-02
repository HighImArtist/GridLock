//! The GridLock window. Runs unprivileged; every system change either goes
//! through the privileged helper (admin tweaks, levers, actions, VPN) or,
//! for per-user settings, through the same engine in-process. Slow work runs
//! on worker threads so the UI never blocks; nothing repaints unless
//! something changed (live numbers tick once a second where they are shown).
//!
//! The parts and their tools are in `nav`; each tool's page is in `panels/`.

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
    /// The tool that was open last in each part.
    last_in: HashMap<&'static str, Panel>,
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
            last_in: HashMap::new(),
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

        // the open part's colour is the accent of everything on the page
        if open_area(area_of(self.panel).colour) {
            apply_visuals(&ctx);
        }
        let bar = |name: &'static str, high: f32| egui::Panel::top(name).exact_size(high).resizable(false).show_separator_line(false);
        bar("top", chrome::BAR).frame(Frame::new().fill(BG)).show(ui, |ui| {
            ui.horizontal_centered(|ui| self.top_bar(ui, &mut acts));
        });
        bar("line", chrome::LINE).frame(Frame::new().fill(BG)).show(ui, |ui| self.line(ui, &mut acts));

        egui::CentralPanel::no_frame().frame(Frame::new().fill(BG)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(self.panel).auto_shrink([false, false]).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                let col = chrome::page_column(full);
                let col = Rect::from_min_size(col.min + egui::vec2(0.0, 14.0), egui::vec2(col.width(), f32::INFINITY));
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(col).layout(Layout::top_down(Align::Min)), |ui| {
                    ui.set_width(col.width());
                    crate::panels::repair::update_banner(self, ui, &mut acts);
                    crate::panels::show(self, ui, &mut acts);
                });
                ui.allocate_rect(Rect::from_min_max(full.min, egui::pos2(full.right(), r.response.rect.bottom() + 40.0)), Sense::hover());
            });
        });

        self.toast_ui(&ctx);
        self.dialog_ui(&ctx, &mut acts);
        self.palette_ui(&ctx, &mut acts);
        self.handle(&ctx, acts);
    }
}

impl GridLockApp {
    /// How the last change went, at the foot of the window. A failure stays until it is put away.
    fn toast_ui(&mut self, ctx: &egui::Context) {
        const SHOWN: Duration = Duration::from_secs(6);
        let Some((msg, ok, at)) = &self.toast else { return };
        let (ok, gone) = (*ok, *ok && at.elapsed() > SHOWN);
        if gone {
            self.toast = None;
            return;
        }
        if ok {
            ctx.request_repaint_after(SHOWN.saturating_sub(at.elapsed()));
        }
        let (glyph, tone) = if ok { (crate::icons::CIRCLE_CHECK, GREEN) } else { (crate::icons::OCTAGON_ALERT, RED) };
        let mut close = false;
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -22.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                Frame::new().fill(TEXT).corner_radius(CornerRadius::same(R_LG)).inner_margin(Margin::symmetric(18, 12)).show(ui, |ui| {
                    ui.set_max_width(560.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 12.0, tone);
                        paint_icon(ui, r.center(), glyph, 15.0, ON_INK);
                        ui.add(egui::Label::new(RichText::new(msg).size(14.0).color(ON_INK)).wrap());
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Dismiss"));
                        paint_icon(ui, r.center(), crate::icons::X, 15.0, ON_INK);
                        close = resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                    });
                });
            });
        if close {
            self.toast = None;
        }
    }
}
