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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Dashboard,
    Sysmon,
    Security,
    Exe,
    Vpn,
    Overclock,
    Nvidia,
    Amd,
    Display,
    Msi,
    Tweaks,
    Restore,
    Registry,
    Latency,
    Fps,
    Games,
    Debloat,
    Troubleshoot,
    Theme,
    Updates,
}

pub struct NavItem {
    pub panel: Panel,
    pub title: &'static str,
    pub keywords: &'static str,
}

/// The Registry Editor page holds sysctl settings on Linux, which has no
/// registry, so it carries a Linux name there.
pub const REGISTRY_TITLE: &str = if cfg!(windows) { "Registry Editor" } else { "Kernel Settings" };

const fn nav(panel: Panel, title: &'static str, keywords: &'static str) -> NavItem {
    NavItem { panel, title, keywords }
}

/// The old app's sidebar icon for each panel (lucide, `shell/nav.ts`).
pub fn panel_icon(p: Panel) -> &'static str {
    use crate::icons::*;
    match p {
        Panel::Dashboard => LAYOUT_GRID,
        Panel::Sysmon => ACTIVITY,
        Panel::Security => SHIELD_CHECK,
        Panel::Exe => FILE_SEARCH,
        Panel::Vpn => NETWORK,
        Panel::Overclock => GAUGE,
        Panel::Nvidia => CIRCUIT_BOARD,
        Panel::Amd => CPU,
        Panel::Display => MONITOR,
        Panel::Msi => WAYPOINTS,
        Panel::Tweaks => SLIDERS_HORIZONTAL,
        Panel::Restore => HISTORY,
        Panel::Registry => FILE_CODE_2,
        Panel::Latency => WIFI,
        Panel::Fps => GAMEPAD_2,
        Panel::Games => JOYSTICK,
        Panel::Debloat => PACKAGE_MINUS,
        Panel::Troubleshoot => WRENCH,
        Panel::Theme => PALETTE,
        Panel::Updates => DOWNLOAD,
    }
}

/// The legacy navigation, group by group.
pub const NAV: &[(&str, &[NavItem])] = &[
    (
        "Overview",
        &[
            nav(Panel::Dashboard, "Dashboard", "home overview status"),
            nav(Panel::Sysmon, "System Monitor", "processes task manager cpu ram kill"),
        ],
    ),
    (
        "Security",
        &[
            nav(Panel::Security, "Security Center", "defender firewall virustotal scan kill switch hardening"),
            nav(Panel::Exe, "EXE Interceptor", "downloads scanner signature policy guard checksum"),
            nav(Panel::Vpn, "VPN Manager", "wireguard tunnel kill switch"),
        ],
    ),
    (
        "Hardware",
        &[
            nav(Panel::Overclock, "Overclock Suite", "gpu clock power limit fan profile cpu turbo throttle"),
            nav(Panel::Nvidia, "NVIDIA Optimizer", "gpu driver 3d settings latency"),
            nav(Panel::Amd, "AMD Optimizer", "ryzen ulps core parking x3d radeon"),
            nav(Panel::Display, "Display & Monitors", "resolution refresh hz hdr gamma primary"),
            nav(Panel::Msi, "MSI / IRQ Affinity", "interrupt msi affinity latency irq"),
        ],
    ),
    (
        "Optimization",
        &[
            nav(Panel::Tweaks, "System Tweaks", "privacy settings services apps"),
            nav(Panel::Restore, "Restore Points", "undo revert backup watchdog"),
            nav(Panel::Registry, REGISTRY_TITLE, "registry keys sysctl kernel settings"),
            nav(Panel::Latency, "Network & Latency", "ping bufferbloat lag sqm wifi ethernet speed test jitter"),
            nav(Panel::Fps, "Game FPS Boost", "gaming performance game mode hags"),
            nav(
                Panel::Games,
                "Game Profiles",
                "per game steam heroic proton wine launch options gamemode mangohud smooth motion fullscreen optimizations",
            ),
            nav(Panel::Debloat, "DeBloater", "remove apps programs uninstall winget flatpak snap install"),
        ],
    ),
    (
        "Repair",
        &[
            nav(
                Panel::Troubleshoot,
                "Troubleshooter",
                "sfc dism chkdsk network reset update drivers firmware crash diagnose health journal",
            ),
            nav(Panel::Theme, "Theme Builder", "accent colour color"),
            nav(Panel::Updates, "Updates", "update version upgrade new release download"),
        ],
    ),
];

pub fn panel_title(p: Panel) -> &'static str {
    NAV.iter().flat_map(|(_, items)| items.iter()).find(|n| n.panel == p).map(|n| n.title).unwrap_or("")
}

#[derive(Clone)]
pub struct TweakView {
    pub id: String,
    pub name: String,
    pub desc: String,
    pub tier: Tier,
    pub privilege: Privilege,
    pub persistence: Persistence,
    pub detection: Detection,
    pub has_snapshot: bool,
    pub places: Vec<(String, String)>,
    pub needs_reboot: bool,
    pub needs_relog: bool,
    /// Every setting this switch writes, as "what: now → after", for the
    /// explanation under the row. Empty when it can't be planned here.
    pub changes: Vec<String>,
}

impl TweakView {
    pub fn shown_in(&self, panel: &str, group: &str) -> bool {
        self.places.iter().any(|(p, g)| p == panel && g == group)
    }
}

#[derive(Clone)]
pub struct LeverView {
    pub id: String,
    pub name: String,
    pub desc: String,
    pub tier: Tier,
    pub privilege: Privilege,
    pub persistence: Persistence,
    pub places: Vec<(String, String)>,
    pub needs_reboot: bool,
    pub domain: Result<Domain, Refusal>,
    pub has_snapshot: bool,
}

impl LeverView {
    pub fn shown_in(&self, panel: &str, group: &str) -> bool {
        self.places.iter().any(|(p, g)| p == panel && g == group)
    }
}

pub struct Scan {
    pub tweaks: Vec<TweakView>,
    pub levers: Vec<LeverView>,
    pub gpus: Vec<GpuInfo>,
    pub caps: Vec<Vec<Capability>>,
    pub security: Vec<Check>,
    pub gaming: Vec<Check>,
    pub vpn: VpnStatus,
    pub admin_entries: Result<Vec<SnapshotEntry>, String>,
    pub user_entries: Result<Vec<SnapshotEntry>, String>,
    pub helper: Result<(), String>,
    pub cpu_name: String,
}

impl Scan {
    pub fn has_nvidia(&self) -> bool {
        self.gpus.iter().any(|g| g.vendor == Vendor::Nvidia)
    }
    pub fn has_amd(&self) -> bool {
        self.cpu_name.to_ascii_uppercase().contains("AMD") || self.gpus.iter().any(|g| g.vendor == Vendor::Amd)
    }
}

/// One process group in the System Monitor (all processes of one name).
#[derive(Clone, Debug)]
pub struct ProcRow {
    pub name: String,
    pub pids: Vec<u32>,
    pub cpu: f32,
    pub mem: u64,
    pub mine: bool,
}

pub enum Msg {
    Scanned(Box<Scan>),
    Telemetry(Vec<Option<Telemetry>>),
    Preview(String, Result<Plan, Refusal>),
    BundlePreview(String, Vec<BundleItem>),
    Done(Response, Option<String>),
    Data(String, Value),
}

/// One tweak of a bundle in the preview: what it would change, or why not.
pub struct BundleItem {
    pub name: String,
    pub admin: bool,
    pub plan: Result<Plan, Refusal>,
}

pub enum Dialog {
    Preview {
        key: String,
        name: String,
        admin: bool,
        arg: Option<String>,
        plan: Option<Result<Plan, Refusal>>,
    },
    ConfirmRestore {
        id: String,
        name: String,
        admin: bool,
        entries: Vec<SnapshotEntry>,
    },
    ConfirmRestoreAll,
    Bundle {
        id: String,
        name: String,
        items: Option<Vec<BundleItem>>,
    },
    ConfirmAction {
        id: String,
        arg: Option<String>,
        title: String,
        body: String,
    },
    ConfirmKill {
        name: String,
        pids: Vec<u32>,
    },
    /// A display change that reverts by itself at `until` unless kept.
    KeepDisplay {
        device: String,
        msg: String,
        until: Instant,
    },
}

pub type JobFn = Box<dyn FnOnce(&Platform) -> Response + Send>;
/// Read-only work whose answer is stored under a data key (no rescan).
pub type DataFn = Box<dyn FnOnce(&Platform) -> Value + Send>;

#[allow(clippy::enum_variant_names)]
pub enum Action {
    Nav(Panel),
    Tab(Panel, &'static str),
    OpenPreview(String),
    OpenRestore(String),
    Apply(String),
    Rollback(String, bool),
    RollbackAll,
    AskRollbackAll,
    PreviewLever(String, String),
    ApplyLever(String, String),
    RunAction(String, Option<String>),
    AskAction(String, Option<String>),
    /// Confirm a catalog action with its own title and text (a strict
    /// Defender booster shows its caveat).
    #[cfg_attr(not(windows), allow(dead_code))]
    AskActionWith {
        id: String,
        arg: Option<String>,
        title: String,
        body: String,
    },
    Admin(Request, Option<String>),
    Job(String, Option<String>, JobFn),
    Load(String, DataFn),
    Interceptor(bool),
    CloseDialog,
    Query(String),
    Refresh(String),
    /// Read the system again (Restore Points' Refresh).
    Rescan,
    OpenBundle(String),
    ApplyBundle(String),
    AskKill(String, Vec<u32>),
    Kill(Vec<u32>),
    SetAccent(Color32),
    Draft(String, String),
    /// Switch the automatic update check on or off.
    SetUpdateAuto(bool),
    /// Start the newly installed GridLock and close this one (Linux, after an update).
    RestartApp,
    /// Hide the update banner until GridLock starts again.
    HideUpdate,
}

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

    // ── Background work ─────────────────────────────────────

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

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Scanned(s) => {
                    if self.ks_tunnel.is_none() {
                        self.ks_tunnel = s.vpn.configs.first().cloned();
                    }
                    self.scan = Some(*s);
                }
                Msg::Telemetry(t) => {
                    let util = t.iter().flatten().filter_map(|t| t.util_pct).max();
                    push_hist(&mut self.gpu_hist, util.map(|u| u as f32).unwrap_or(0.0));
                    // Sparklines run 0–100; temperatures to 110 °C.
                    let temp = t.iter().flatten().filter_map(|t| t.temp_c).reduce(f32::max);
                    push_hist(&mut self.temp_hist, temp.map_or(0.0, |c| (c / 1.1).min(100.0)));
                    self.telemetry = t;
                    self.telemetry_inflight = false;
                    self.last_telemetry = Some(Instant::now());
                }
                Msg::Preview(key, plan) => {
                    if let Some(Dialog::Preview { key: k, plan: p, .. }) = &mut self.dialog
                        && *k == key
                    {
                        *p = Some(plan);
                    }
                }
                Msg::BundlePreview(id, list) => {
                    if let Some(Dialog::Bundle { id: did, items, .. }) = &mut self.dialog
                        && *did == id
                    {
                        *items = Some(list);
                    }
                }
                Msg::Data(key, mut v) => {
                    self.inflight.remove(&key);
                    // A load may carry one audit line (e.g. a finished latency test).
                    if let Some(a) = v.as_object_mut().and_then(|o| o.remove("audit"))
                        && let Some(text) = a["text"].as_str()
                    {
                        self.events.push((SystemTime::now(), text.to_string(), a["ok"].as_bool().unwrap_or(true)));
                    }
                    self.data.insert(key, v);
                }
                Msg::Done(r, key) => {
                    self.busy = None;
                    self.events.push((SystemTime::now(), r.message.clone(), r.ok));
                    if self.events.len() > 200 {
                        self.events.remove(0);
                    }
                    // Something may have changed: re-read everything but the catalogs.
                    self.data.retain(|k, _| crate::data::STATIC_KEYS.contains(&k.as_str()) || k.starts_with("result:"));
                    if let Some(k) = key {
                        self.data
                            .insert(format!("result:{k}"), serde_json::json!({ "ok": r.ok, "message": r.message, "detail": r.detail }));
                    }
                    if r.ok && r.detail["pending_display"] == true {
                        let secs = r.detail["confirm_secs"].as_u64().unwrap_or(15);
                        self.dialog = Some(Dialog::KeepDisplay {
                            device: r.detail["device"].as_str().unwrap_or_default().to_string(),
                            msg: r.message.clone(),
                            until: Instant::now() + Duration::from_secs(secs),
                        });
                    }
                    // The Setup replaces GridLock's files: close so it can.
                    if r.ok && r.detail["quit_for_update"] == true {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if r.ok && r.detail["restart_for_update"] == true {
                        self.update_restart = r.detail["version"].as_str().map(str::to_string);
                    }
                    self.toast = Some((r.message, r.ok, Instant::now()));
                    self.rescan(ctx);
                }
            }
        }
        // EXE Interceptor verdicts arrive from its workers.
        for e in gridlock_platform::scan::interceptor::drain() {
            let when = SystemTime::UNIX_EPOCH + Duration::from_secs(e.when);
            let quiet = matches!(e.level, "ok" | "info");
            self.events.push((when, format!("{} — {}", e.action, e.detail), quiet || e.level == "warn"));
            if e.level == "danger" {
                self.toast = Some((e.detail.clone(), false, Instant::now()));
            }
            self.data.remove("quarantine");
            self.data.remove("scan.recent");
            if let Some(v) = e.verdict {
                self.intercepts.push_front(v);
                self.intercepts.truncate(10);
            }
        }
        if self.events.len() > 200 {
            let extra = self.events.len() - 200;
            self.events.drain(..extra);
        }
        // Live numbers: CPU/RAM every second, disk every 30 s, GPU every two.
        if self.last_metrics.elapsed() >= Duration::from_secs(1) {
            if let Some(sys) = &mut self.sys {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                self.cpu = sys.global_cpu_usage();
                self.mem = (sys.used_memory(), sys.total_memory());
            }
            push_hist(&mut self.cpu_hist, self.cpu);
            let (u, t) = self.mem;
            push_hist(&mut self.mem_hist, if t > 0 { u as f32 / t as f32 * 100.0 } else { 0.0 });
            self.last_metrics = Instant::now();
        }
        if self.last_disk.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            if let Some(d) = &mut self.disks {
                d.refresh(true);
                self.disk = system_disk(d);
            }
            self.last_disk = Some(Instant::now());
        }
        if self.panel == Panel::Sysmon && !self.procs_paused && self.last_procs.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            self.refresh_procs();
        }
        let gpu_visible = matches!(self.panel, Panel::Dashboard | Panel::Overclock | Panel::Nvidia | Panel::Amd | Panel::Sysmon);
        let due = self.last_telemetry.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if gpu_visible
            && due
            && !self.telemetry_inflight
            && let Some(gpus) = self.scan.as_ref().map(|s| s.gpus.clone())
        {
            self.telemetry_inflight = true;
            self.spawn(ctx, move |p| {
                let root = p.sys_root();
                Msg::Telemetry(gpus.iter().map(|g| gridlock_gpu::telemetry(&root, g)).collect())
            });
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    pub fn refresh_procs(&mut self) {
        self.last_procs = Some(Instant::now());
        let Some(sys) = &mut self.sys else { return };
        // The default refresh leaves out the owner, so every process looked
        // like another user's; read it once per process.
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_tasks();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let me = sysinfo::get_current_pid().ok().and_then(|pid| sys.process(pid)).and_then(|p| p.user_id().cloned());
        let ncpu = sys.cpus().len().max(1) as f32;
        let mut groups: HashMap<String, ProcRow> = HashMap::new();
        for (pid, p) in sys.processes() {
            if p.thread_kind().is_some() {
                continue; // Linux threads are listed as tasks; count the process once.
            }
            let name = p.name().to_string_lossy().into_owned();
            let e = groups.entry(name.clone()).or_insert(ProcRow { name, pids: Vec::new(), cpu: 0.0, mem: 0, mine: true });
            e.pids.push(pid.as_u32());
            e.cpu += p.cpu_usage() / ncpu;
            e.mem += p.memory();
            e.mine &= me.is_some() && p.user_id() == me.as_ref();
        }
        let mut v: Vec<ProcRow> = groups.into_values().collect();
        v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem)));
        self.procs = v;
    }

    fn handle(&mut self, ctx: &egui::Context, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Nav(p) => {
                    self.panel = p;
                    self.palette = None;
                }
                Action::Tab(p, t) => {
                    self.tabs.insert(p, t);
                }
                Action::Draft(k, v) => {
                    self.drafts.insert(k, v);
                }
                Action::CloseDialog => self.dialog = None,
                Action::Query(key) => {
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| {
                            let v = crate::data::query(p, &key);
                            Msg::Data(key, v)
                        });
                    }
                }
                Action::Rescan => self.rescan(ctx),
                Action::SetUpdateAuto(on) => {
                    self.update_auto = on;
                    if let Err(e) = gridlock_platform::update::set_auto_check(on) {
                        self.toast = Some((format!("Couldn't save the setting: {e}"), false, Instant::now()));
                    }
                }
                Action::HideUpdate => self.update_hidden = true,
                Action::RestartApp => {
                    // After an update the running file is replaced: start the installed one.
                    let exe =
                        if cfg!(windows) { std::env::current_exe().ok() } else { Some(std::path::PathBuf::from("/usr/bin/gridlock")) };
                    match exe.map(|e| std::process::Command::new(e).spawn()) {
                        Some(Ok(_)) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        _ => {
                            self.toast = Some(("Couldn't start GridLock again; start it from the app menu.".into(), false, Instant::now()))
                        }
                    }
                }
                Action::Refresh(key) => {
                    self.data.remove(&key);
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| {
                            let v = crate::data::query(p, &key);
                            Msg::Data(key, v)
                        });
                    }
                }
                Action::OpenPreview(id) => {
                    let Some(tv) = self.tweak(&id).cloned() else { continue };
                    self.dialog = Some(Dialog::Preview {
                        key: id.clone(),
                        name: tv.name,
                        admin: tv.privilege == Privilege::Admin,
                        arg: None,
                        plan: None,
                    });
                    self.spawn(ctx, move |p| {
                        let cat = p.catalog(&p.gpus());
                        let plan = match cat.iter().find(|t| t.meta().id == id) {
                            Some(t) => t.preview(p.io()),
                            None => Err(Refusal::Unknown("this tweak is no longer available".into())),
                        };
                        Msg::Preview(id, plan)
                    });
                }
                Action::PreviewLever(id, arg) => {
                    let Some(lv) = self.lever(&id).cloned() else { continue };
                    let key = format!("{id}={arg}");
                    self.dialog = Some(Dialog::Preview {
                        key: key.clone(),
                        name: lv.name,
                        admin: lv.privilege == Privilege::Admin,
                        arg: Some(arg.clone()),
                        plan: None,
                    });
                    self.spawn(ctx, move |p| {
                        let levers = p.levers(&p.gpus());
                        let plan = match levers.iter().find(|l| l.meta().id == id) {
                            Some(l) => gridlock_core::lever::WithArg { lever: l.as_ref(), arg }.preview(p.io()),
                            None => Err(Refusal::Unknown("this setting is no longer available".into())),
                        };
                        Msg::Preview(key, plan)
                    });
                }
                Action::OpenRestore(id) => {
                    let (name, admin) = match (self.tweak(&id), self.lever(&id)) {
                        (Some(t), _) => (t.name.clone(), t.privilege == Privilege::Admin),
                        (None, Some(l)) => (l.name.clone(), l.privilege == Privilege::Admin),
                        _ => continue,
                    };
                    let entries = self.entries(admin).into_iter().filter(|e| e.tweak_id == id).collect();
                    self.dialog = Some(Dialog::ConfirmRestore { id, name, admin, entries });
                }
                Action::AskRollbackAll => self.dialog = Some(Dialog::ConfirmRestoreAll),
                Action::Apply(id) => {
                    self.dialog = None;
                    let admin = self.tweak(&id).is_some_and(|t| t.privilege == Privilege::Admin);
                    self.run_job(ctx, "applying", None, move |p| {
                        if admin {
                            return p.run_admin(Request::ApplyTweak { id }, None);
                        }
                        let cat = p.catalog(&p.gpus());
                        let Some(t) = cat.iter().find(|t| t.meta().id == id) else {
                            return Response::err("tweak not found");
                        };
                        match t.apply(p.io(), &p.user_store()) {
                            Ok(r) if r.already_applied => Response::ok("Already on — nothing changed", Value::Null),
                            Ok(r) => Response::ok(format!("Applied: {} change(s), verified", r.changed), Value::Null),
                            Err(e) => Response::err(e.to_string()),
                        }
                    });
                }
                Action::ApplyLever(id, arg) => {
                    self.dialog = None;
                    let admin = self.lever(&id).is_some_and(|l| l.privilege == Privilege::Admin);
                    self.run_job(ctx, "applying", None, move |p| {
                        if admin {
                            return p.run_admin(Request::ApplyLever { id, arg }, None);
                        }
                        let levers = p.levers(&p.gpus());
                        let Some(l) = levers.iter().find(|l| l.meta().id == id) else {
                            return Response::err("setting not found");
                        };
                        match (gridlock_core::lever::WithArg { lever: l.as_ref(), arg }).apply(p.io(), &p.user_store()) {
                            Ok(r) if r.already_applied => Response::ok("Already set — nothing changed", Value::Null),
                            Ok(r) => Response::ok(format!("Applied: {} change(s), verified", r.changed), Value::Null),
                            Err(e) => Response::err(e.to_string()),
                        }
                    });
                }
                Action::Rollback(id, admin) => {
                    self.dialog = None;
                    self.run_job(ctx, "restoring", None, move |p| {
                        if admin {
                            return p.run_admin(Request::RollbackTweak { id }, None);
                        }
                        rollback_msg(engine::rollback_tweak(&id, p.io(), &p.user_store()))
                    });
                }
                Action::RollbackAll => {
                    self.dialog = None;
                    let has_admin = !self.entries(true).is_empty();
                    self.run_job(ctx, "restoring everything", None, move |p| {
                        let user = rollback_msg(engine::rollback_all(p.io(), &p.user_store()));
                        if !has_admin {
                            return user;
                        }
                        let admin = p.run_admin(Request::RollbackAll, None);
                        Response { ok: user.ok && admin.ok, message: format!("{} / {}", admin.message, user.message), detail: Value::Null }
                    });
                }
                Action::AskAction(id, arg) => {
                    let Some(s) = gridlock_platform::actions::spec(&id) else { continue };
                    let what = arg
                        .as_deref()
                        .map(|a| {
                            gridlock_platform::actions::CURATED_ARGS
                                .iter()
                                .find(|(i, v, _)| *i == id && *v == a)
                                .map(|t| t.2.to_string())
                                .unwrap_or_else(|| a.to_string())
                        })
                        .map(|w| format!(": {w}"))
                        .unwrap_or_default();
                    self.dialog =
                        Some(Dialog::ConfirmAction { id: id.clone(), arg, title: format!("{}{what}", s.label), body: s.desc.to_string() });
                }
                Action::AskActionWith { id, arg, title, body } => {
                    if gridlock_platform::actions::spec(&id).is_some() {
                        self.dialog = Some(Dialog::ConfirmAction { id, arg, title, body });
                    }
                }
                Action::RunAction(id, arg) => {
                    self.dialog = None;
                    let label = gridlock_platform::actions::spec(&id).map(|s| s.label.to_lowercase()).unwrap_or_else(|| id.clone());
                    let key = id.clone();
                    self.run_job(ctx, &label, Some(key), move |p| gridlock_platform::actions::run(p, &id, arg.as_deref(), false));
                }
                Action::Admin(req, stdin) => {
                    let label = req.to_args().join(" ");
                    self.run_job(ctx, &label, None, move |p| p.run_admin(req, stdin.as_deref()));
                }
                Action::Job(label, key, f) => {
                    self.dialog = None;
                    self.run_job(ctx, &label, key, f);
                }
                Action::Load(key, f) => {
                    if self.inflight.insert(key.clone()) {
                        self.spawn(ctx, move |p| Msg::Data(key, f(p)));
                    }
                }
                Action::Interceptor(on) => {
                    let p = self.platform.clone();
                    let label = if on { "arming the interceptor" } else { "disarming the interceptor" };
                    self.run_job(ctx, label, None, move |_| {
                        if on { gridlock_platform::scan::interceptor::start(p) } else { gridlock_platform::scan::interceptor::stop() }
                    });
                }
                Action::OpenBundle(id) => {
                    let Some(b) = self.platform.bundles().iter().find(|b| b.id == id).copied() else { continue };
                    self.dialog = Some(Dialog::Bundle { id: id.clone(), name: b.name.into(), items: None });
                    self.spawn(ctx, move |p| {
                        let cat = p.catalog(&p.gpus());
                        let items = p
                            .bundle_ids(&b)
                            .iter()
                            .filter_map(|tid| cat.iter().find(|t| &t.meta().id == tid))
                            .map(|t| BundleItem {
                                name: t.meta().name.clone(),
                                admin: t.meta().privilege == Privilege::Admin,
                                plan: t.preview(p.io()),
                            })
                            .collect();
                        Msg::BundlePreview(id, items)
                    });
                }
                Action::ApplyBundle(id) => {
                    let admin_pending = match &self.dialog {
                        Some(Dialog::Bundle { items: Some(items), .. }) => {
                            items.iter().any(|i| i.admin && i.plan.as_ref().is_ok_and(|p| !p.is_noop()))
                        }
                        _ => true,
                    };
                    self.dialog = None;
                    let Some(b) = self.platform.bundles().iter().find(|b| b.id == id).copied() else { continue };
                    self.run_job(ctx, "applying bundle", None, move |p| {
                        // Per-user part in-process, then one helper run (one
                        // consent prompt) for every admin tweak in the bundle.
                        let mut report = gridlock_platform::apply_bundle(p, &b, Privilege::User, &p.user_store());
                        if !admin_pending {
                            return report.into_response();
                        }
                        let admin = p.run_admin(Request::ApplyBundle { id: b.id.to_string() }, None);
                        match serde_json::from_value::<gridlock_platform::BundleReport>(
                            admin.detail.get("bundle").cloned().unwrap_or_default(),
                        ) {
                            Ok(v) => {
                                report.merge(v);
                                report.into_response()
                            }
                            // No report: the helper refused or wasn't authorised.
                            Err(_) => Response {
                                ok: false,
                                message: format!("{} — admin part: {}", report.summary(), admin.message),
                                detail: Value::Null,
                            },
                        }
                    });
                }
                Action::AskKill(name, pids) => self.dialog = Some(Dialog::ConfirmKill { name, pids }),
                Action::Kill(pids) => {
                    self.dialog = None;
                    let msg = self.kill(&pids);
                    self.events.push((SystemTime::now(), msg.message.clone(), msg.ok));
                    self.toast = Some((msg.message, msg.ok, Instant::now()));
                    self.refresh_procs();
                }
                Action::SetAccent(c) => {
                    set_accent(c);
                    self.accent_draft = c;
                    apply_visuals(ctx);
                    if let Err(e) = save_accent(c) {
                        self.toast = Some((format!("Accent applied, but couldn't be saved: {e}"), false, Instant::now()));
                    }
                }
            }
        }
    }

    /// End processes the user owns (never one on the protected list, never
    /// GridLock itself). Polite first (SIGTERM / WM close), then forced.
    fn kill(&mut self, pids: &[u32]) -> Response {
        let Some(sys) = &mut self.sys else { return Response::err("process list unavailable") };
        let me = std::process::id();
        let (mut ok, mut failed) = (0, 0);
        for &pid in pids {
            let Some(p) = sys.process(sysinfo::Pid::from_u32(pid)) else { continue };
            let name = p.name().to_string_lossy().to_ascii_lowercase();
            if pid == me || crate::panels::overview::unkillable(&name) {
                failed += 1;
                continue;
            }
            let done = p.kill_with(sysinfo::Signal::Term).unwrap_or(false) || p.kill();
            if done { ok += 1 } else { failed += 1 }
        }
        if failed == 0 {
            Response::ok(format!("Ended {ok} process(es)"), Value::Null)
        } else {
            Response::err(format!("Ended {ok}, couldn't end {failed} (protected, another user's, or already gone)"))
        }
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

fn push_hist(h: &mut VecDeque<f32>, v: f32) {
    if h.len() == HISTORY {
        h.pop_front();
    }
    h.push_back(v);
}

/// (mount, total, available) of the system drive (`C:\` / `/`).
fn system_disk(d: &sysinfo::Disks) -> Option<(String, u64, u64)> {
    let want = if cfg!(windows) { std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\" } else { "/".into() };
    d.into_iter()
        .find(|x| x.mount_point().to_string_lossy().eq_ignore_ascii_case(&want))
        .map(|x| (want.trim_end_matches('\\').to_string(), x.total_space(), x.available_space()))
}

pub fn rollback_msg(r: Result<gridlock_core::tweak::RollbackReport, gridlock_core::TweakError>) -> Response {
    match r {
        Ok(rep) if rep.failed.is_empty() => Response::ok(format!("Restored {} value(s)", rep.restored), Value::Null),
        Ok(rep) => Response::err(format!("Restored {}, failed: {}", rep.restored, rep.failed.join("; "))),
        Err(e) => Response::err(e.to_string()),
    }
}

/// Everything the UI shows, read-only, on a worker thread.
fn scan(p: &Platform) -> Scan {
    let gpus = p.gpus();
    let cat = p.catalog(&gpus);
    let admin_store = p.admin_store();
    let user_store = p.user_store();
    let admin_entries = admin_store.list();
    let user_entries = user_store.list();
    let held = |id: &str, admin: bool| {
        let e = if admin { &admin_entries } else { &user_entries };
        e.as_ref().is_ok_and(|v| v.iter().any(|x| x.tweak_id == id))
    };
    let tweaks = cat
        .iter()
        .map(|t| {
            let m = t.meta();
            TweakView {
                id: m.id.clone(),
                name: m.name.clone(),
                desc: m.description.clone(),
                tier: m.tier,
                privilege: m.privilege,
                persistence: m.persistence,
                detection: t.detect(p.io()),
                has_snapshot: held(&m.id, m.privilege == Privilege::Admin),
                places: m.places.clone(),
                needs_reboot: m.needs_reboot,
                needs_relog: m.needs_relog,
                changes: t
                    .preview(p.io())
                    .map(|plan| {
                        plan.changes
                            .iter()
                            .map(|c| {
                                let (from, to) = (gridlock_core::target::show(c.from.as_ref()), gridlock_core::target::show(c.to.as_ref()));
                                if from == to { format!("{}: already {to}", c.target) } else { format!("{}: {from} → {to}", c.target) }
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();
    let levers = p
        .levers(&gpus)
        .iter()
        .map(|l| {
            let m = l.meta();
            LeverView {
                id: m.id.clone(),
                name: m.name.clone(),
                desc: m.description.clone(),
                tier: m.tier,
                privilege: m.privilege,
                persistence: m.persistence,
                places: m.places.clone(),
                needs_reboot: m.needs_reboot,
                domain: l.domain(p.io()),
                has_snapshot: held(&m.id, m.privilege == Privilege::Admin),
            }
        })
        .collect();
    let root = p.sys_root();
    Scan {
        caps: gpus.iter().map(|g| gridlock_gpu::capabilities(&root, g)).collect(),
        tweaks,
        levers,
        gpus,
        security: p.security_checks(),
        gaming: p.gaming_checks(),
        vpn: p.vpn_status(),
        admin_entries,
        user_entries,
        helper: p.helper_ready(),
        cpu_name: p.cpu_name(),
    }
}

// ── Frame: title bar, sidebar, dialogs, palette ─────────────

/// A dialog head (`.glass-modal-head`): 13/600 title, hairline across the
/// whole dialog below it.
fn dialog_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(semibold(13.0)).color(TEXT));
    ui.add_space(6.0);
    let y = ui.cursor().top();
    let r = ui.max_rect();
    ui.painter().hline(r.left() - 14.0..=r.right() + 14.0, y, Stroke::new(1.0, BORDER));
    ui.add_space(12.0);
}

impl GridLockApp {
    /// `.titlebar`: brand over the sidebar column, the page name, the
    /// palette trigger centred, live meters and VPN state on the right.
    fn titlebar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let wide = full.width() > 1180.0;
        // Brand (lock mark + name), as wide as the sidebar.
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(14.0);
        icon(ui, crate::icons::LOCK, 16.0, accent());
        ui.label(RichText::new("GridLock").font(semibold(12.0)).color(TEXT));
        let used = ui.cursor().left() - full.left();
        ui.add_space((216.0 - used).max(0.0));
        if wide {
            ui.label(RichText::new(panel_title(self.panel)).font(medium(12.0)).color(TEXT2));
        }
        if self.platform.is_simulated() {
            ui.add_space(8.0);
            tag(ui, "simulation", ORANGE);
        }
        // Search trigger, centred in the window, but never over the crumb.
        let w = (full.width() * 0.4).min(420.0);
        let mut rect = Rect::from_center_size(egui::pos2(full.center().x, full.center().y), egui::vec2(w, 24.0));
        let clear = ui.cursor().left() + 8.0;
        if rect.left() < clear {
            rect = rect.translate(egui::vec2(clear - rect.left(), 0.0));
        }
        let resp = ui.interact(rect, ui.scope_id().with("palette-trigger"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Search panels and tweaks (Ctrl+K)"));
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(R), BG4);
        p.rect_stroke(
            rect,
            CornerRadius::same(R),
            Stroke::new(1.0, if resp.hovered() { BORDER2 } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        let fg = if resp.hovered() { TEXT2 } else { TEXT3 };
        paint_icon(ui, rect.left_center() + egui::vec2(15.0, 0.0), crate::icons::SEARCH, 13.0, fg);
        ui.painter().text(rect.left_center() + egui::vec2(30.0, 0.0), Align2::LEFT_CENTER, "Search panels and tweaks", regular(12.0), fg);
        let mut x = rect.right() - 6.0;
        for k in ["K", "Ctrl"] {
            let g = ui.painter().layout_no_wrap(k.to_string(), mono_medium(10.0), TEXT3);
            let kw = (g.size().x + 8.0).max(18.0);
            let kr = Rect::from_min_size(egui::pos2(x - kw, rect.center().y - 9.0), egui::vec2(kw, 18.0));
            ui.painter().rect_filled(kr, CornerRadius::same(4), BG3);
            ui.painter().rect_stroke(kr, CornerRadius::same(4), Stroke::new(1.0, BORDER2), egui::StrokeKind::Inside);
            ui.painter().hline(kr.x_range().shrink(2.0), kr.bottom() - 1.0, Stroke::new(1.0, BORDER2));
            ui.painter().galley(kr.center() - g.size() / 2.0 - egui::vec2(0.0, 0.5), g, TEXT3);
            x -= kw + 4.0;
        }
        if resp.clicked() {
            self.palette = Some((String::new(), 0));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(12.0);
            let vpn = self.scan.as_ref().map(|s| (&s.vpn.interfaces, &s.vpn.killswitch));
            let (text, col) = match vpn {
                Some((ifs, ks)) if !ifs.is_empty() => (format!("vpn {}{}", ifs[0].name, if ks.is_some() { " · ks" } else { "" }), GREEN),
                Some((_, Some(_))) => ("vpn off · ks armed".to_string(), ORANGE),
                Some(_) => ("vpn off".to_string(), TEXT3),
                None => ("vpn —".to_string(), TEXT3),
            };
            ui.label(RichText::new(text).font(mono(11.0)).color(col));
            ui.add_space(6.0);
            dot(ui, col.gamma_multiply(0.9));
            ui.add_space(12.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, 18.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, BORDER);
            if full.width() > 860.0 {
                ui.add_space(12.0);
                let (u, t) = self.mem;
                let ram = if t > 0 { u as f32 / t as f32 * 100.0 } else { 0.0 };
                let mut job = egui::text::LayoutJob::default();
                let dim = egui::TextFormat::simple(mono(11.0), TEXT3);
                let val = egui::TextFormat::simple(mono_medium(11.0), TEXT2);
                job.append("cpu ", 0.0, dim.clone());
                job.append(&format!("{:.0}%", self.cpu), 0.0, val.clone());
                job.append("   ram ", 0.0, dim);
                job.append(&format!("{ram:.0}%"), 0.0, val);
                ui.label(job);
            }
            if let Some(b) = &self.busy {
                ui.add_space(12.0);
                tag(ui, &format!("{b}…"), accent());
            }
        });
    }

    /// `.sidebar`: group labels (11/500 text4), 28px items with a 16px icon,
    /// the selected one on bg5 with the accent bar at the edge, a mono badge
    /// for failing security checks, version at the foot.
    fn sidebar(&self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let full = ui.max_rect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            Frame::new().inner_margin(Margin { left: 8, right: 8, top: 10, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 1.0;
                for (gi, (group, items)) in NAV.iter().enumerate() {
                    let items: Vec<&NavItem> = items.iter().filter(|it| self.visible(it.panel)).collect();
                    if items.is_empty() {
                        continue;
                    }
                    if gi > 0 {
                        ui.add_space(14.0);
                    }
                    let (lr, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
                    ui.painter().text(lr.left_center() + egui::vec2(8.0, 0.0), Align2::LEFT_CENTER, *group, medium(11.0), TEXT4);
                    ui.add_space(3.0);
                    for it in items {
                        let selected = self.panel == it.panel;
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, it.title));
                        let hot = resp.hovered();
                        let painter = ui.painter();
                        if selected {
                            painter.rect_filled(rect, CornerRadius::same(R), BG5);
                            painter.rect_filled(
                                Rect::from_min_size(egui::pos2(full.left(), rect.top() + 7.0), egui::vec2(2.0, rect.height() - 14.0)),
                                1.0,
                                accent(),
                            );
                        } else if hot {
                            painter.rect_filled(rect, CornerRadius::same(R), SURFACE2);
                        }
                        let ic = if selected || hot { TEXT2 } else { TEXT3 };
                        paint_icon(ui, rect.left_center() + egui::vec2(8.0, 0.0), panel_icon(it.panel), 16.0, ic);
                        ui.painter().text(
                            rect.left_center() + egui::vec2(25.0, 0.0),
                            Align2::LEFT_CENTER,
                            it.title,
                            regular(13.0),
                            if selected || hot { TEXT } else { TEXT2 },
                        );
                        if it.panel == Panel::Security
                            && let Some(s) = &self.scan
                        {
                            let n = s.security.iter().filter(|c| c.state == gridlock_platform::CheckState::Fail).count();
                            if n > 0 {
                                ui.painter().text(
                                    rect.right_center() - egui::vec2(8.0, 0.0),
                                    Align2::RIGHT_CENTER,
                                    n.to_string(),
                                    mono(11.0),
                                    ORANGE,
                                );
                            }
                        }
                        if resp.has_focus() {
                            ui.painter().rect_stroke(
                                rect.shrink(1.0),
                                CornerRadius::same(R_SM),
                                Stroke::new(2.0, accent()),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if resp.clicked() {
                            acts.push(Action::Nav(it.panel));
                        }
                    }
                }
                // Foot: pinned to the bottom when the list is shorter than the column.
                let left = (full.bottom() - ui.cursor().top() - 34.0).max(14.0);
                ui.add_space(left);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.label(RichText::new("GridLock").font(mono(11.0)).color(TEXT4));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).font(mono(11.0)).color(TEXT4));
                    });
                });
            });
        });
    }

    pub fn banners(&self, ui: &mut Ui) {
        if self.platform.is_simulated() {
            callout(
                ui,
                ORANGE,
                &format!(
                    "Simulation: every read and write happens inside {} — nothing on this PC is changed.",
                    self.platform.root().display()
                ),
            );
            ui.add_space(8.0);
        }
        if let Some(Err(e)) = self.scan.as_ref().map(|s| &s.helper)
            && !matches!(self.panel, Panel::Dashboard | Panel::Sysmon | Panel::Theme)
        {
            callout(ui, ORANGE, &format!("Changes that need admin rights are unavailable: {e}"));
            ui.add_space(8.0);
        }
    }

    fn dialog_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(d) = &self.dialog else { return };
        let frame = Frame::new()
            .fill(BG3)
            .stroke(Stroke::new(1.0, BORDER2))
            .corner_radius(CornerRadius::same(R_XL))
            .inner_margin(Margin::symmetric(14, 12))
            .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) });
        let resp = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(520.0);
            match d {
                Dialog::Preview { key, name, admin, arg, plan } => {
                    dialog_title(ui, name);
                    match plan {
                        None => {
                            ui.label(RichText::new("Reading the current values…").color(TEXT3));
                        }
                        Some(Err(r)) => {
                            callout(ui, ORANGE, &format!("GridLock won't make this change: {r}"));
                            ui.add_space(8.0);
                            if ghost_button(ui, "Close", true).clicked() {
                                acts.push(Action::CloseDialog);
                            }
                        }
                        Some(Ok(p)) => {
                            ui.label(
                                RichText::new("These values will change. The current ones are saved first; if any write fails, everything is put back.")
                                    .color(TEXT2)
                                    .size(12.0),
                            );
                            ui.add_space(8.0);
                            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                egui::Grid::new("plan").num_columns(2).spacing(egui::vec2(16.0, 4.0)).striped(true).show(ui, |ui| {
                                    for c in p.pending() {
                                        ui.label(RichText::new(c.target.to_string()).monospace().size(11.0).color(TEXT2));
                                        ui.label(
                                            RichText::new(format!("{} → {}", show(c.from.as_ref()), show(c.to.as_ref())))
                                                .monospace()
                                                .size(11.0)
                                                .color(TEXT),
                                        );
                                        ui.end_row();
                                    }
                                });
                            });
                            ui.add_space(10.0);
                            let reboot = self.lever(key.split('=').next().unwrap_or("")).is_some_and(|l| l.needs_reboot)
                                || self.tweak(key).is_some_and(|t| t.needs_reboot);
                            if reboot {
                                ui.label(RichText::new("Takes effect after a restart.").color(ORANGE).size(12.0));
                            }
                            if *admin && !self.platform.is_simulated() {
                                ui.label(RichText::new("Your system will ask for your password (polkit / UAC).").color(TEXT3).size(12.0));
                                ui.add_space(6.0);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ink_button(ui, "Apply", !p.is_noop()).clicked() {
                                    acts.push(match arg {
                                        Some(a) => Action::ApplyLever(key.split('=').next().unwrap_or("").to_string(), a.clone()),
                                        None => Action::Apply(key.clone()),
                                    });
                                }
                                if ghost_button(ui, "Cancel", true).clicked() {
                                    acts.push(Action::CloseDialog);
                                }
                            });
                        }
                    }
                }
                Dialog::ConfirmRestore { id, name, admin, entries } => {
                    dialog_title(ui, &format!("Turn off: {name}"));
                    ui.label(RichText::new("These saved values will be written back and read again to confirm:").color(TEXT2).size(12.0));
                    ui.add_space(6.0);
                    for e in entries {
                        ui.label(RichText::new(format!("{}  →  {}", e.target, show(e.original.as_ref()))).monospace().size(11.0).color(TEXT));
                    }
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ink_button(ui, "Restore", true).clicked() {
                            acts.push(Action::Rollback(id.clone(), *admin));
                        }
                        if ghost_button(ui, "Cancel", true).clicked() {
                            acts.push(Action::CloseDialog);
                        }
                    });
                }
                Dialog::Bundle { id, name, items } => {
                    dialog_title(ui, name);
                    match items {
                        None => {
                            ui.label(RichText::new("Reading the current values…").color(TEXT3));
                        }
                        Some(items) => {
                            ui.label(
                                RichText::new("Each switch is applied on its own: its current values are saved first, and if one fails only that one is undone. Restore them one by one or all at once from Restore Points.")
                                    .color(TEXT2)
                                    .size(12.0),
                            );
                            ui.add_space(8.0);
                            let mut pending = 0;
                            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                                for it in items {
                                    let (word, col, lines) = match &it.plan {
                                        Ok(p) if p.is_noop() => ("already on", TEXT3, Vec::new()),
                                        Ok(p) => {
                                            pending += 1;
                                            let l: Vec<String> = p
                                                .pending()
                                                .map(|c| format!("{}  {} → {}", c.target, show(c.from.as_ref()), show(c.to.as_ref())))
                                                .collect();
                                            ("will change", GREEN, l)
                                        }
                                        Err(r) => ("skipped", ORANGE, vec![r.to_string()]),
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&it.name).color(TEXT));
                                        tag(ui, word, col);
                                        if it.admin {
                                            tag(ui, "needs admin", TEXT3);
                                        }
                                    });
                                    for l in lines {
                                        ui.label(RichText::new(l).monospace().size(11.0).color(TEXT2));
                                    }
                                    ui.add_space(4.0);
                                }
                            });
                            ui.add_space(10.0);
                            if items.iter().any(|i| i.admin && i.plan.as_ref().is_ok_and(|p| !p.is_noop())) && !self.platform.is_simulated() {
                                ui.label(RichText::new("Your system asks for your password once for the admin part.").color(TEXT3).size(12.0));
                                ui.add_space(6.0);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ink_button(ui, "Apply bundle", pending > 0).clicked() {
                                    acts.push(Action::ApplyBundle(id.clone()));
                                }
                                if ghost_button(ui, "Cancel", true).clicked() {
                                    acts.push(Action::CloseDialog);
                                }
                            });
                        }
                    }
                }
                Dialog::ConfirmRestoreAll => {
                    dialog_title(ui, "Restore everything?");
                    ui.label(
                        RichText::new("Every value GridLock saved is written back, newest first. Anything that can't be restored stays listed.")
                            .color(TEXT2)
                            .size(12.0),
                    );
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if danger_button(ui, "Restore everything", true).clicked() {
                            acts.push(Action::RollbackAll);
                        }
                        if ghost_button(ui, "Cancel", true).clicked() {
                            acts.push(Action::CloseDialog);
                        }
                    });
                }
                Dialog::ConfirmAction { id, arg, title, body } => {
                    dialog_title(ui, title);
                    ui.label(RichText::new(body).color(TEXT2).size(12.0));
                    let admin = gridlock_platform::actions::spec(id).is_some_and(|s| s.admin);
                    if admin && !self.platform.is_simulated() {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Your system will ask for your password (polkit / UAC).").color(TEXT3).size(12.0));
                    }
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ink_button(ui, "Run", true).clicked() {
                            acts.push(Action::RunAction(id.clone(), arg.clone()));
                        }
                        if ghost_button(ui, "Cancel", true).clicked() {
                            acts.push(Action::CloseDialog);
                        }
                    });
                }
                Dialog::KeepDisplay { device, msg, until } => {
                    let left = until.saturating_duration_since(Instant::now()).as_secs();
                    dialog_title(ui, "Keep these display settings?");
                    ui.label(
                        RichText::new(format!(
                            "{msg}\n\nThey revert automatically in {left} seconds unless you keep them — so a mode your monitor can't show fixes itself."
                        ))
                        .color(TEXT2)
                        .size(12.0),
                    );
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ink_button(ui, "Keep", left > 0).clicked() {
                            let device = device.clone();
                            acts.push(Action::Job(
                                "keeping display settings".into(),
                                None,
                                Box::new(move |p| gridlock_platform::display::confirm(p, &device)),
                            ));
                        }
                        if ghost_button(ui, "Revert", true).clicked() {
                            let device = device.clone();
                            acts.push(Action::Job(
                                "reverting display settings".into(),
                                None,
                                Box::new(move |p| gridlock_platform::display::revert(p, &device)),
                            ));
                        }
                    });
                    if left == 0 {
                        acts.push(Action::CloseDialog);
                        acts.push(Action::Refresh("displays".into()));
                    }
                }
                Dialog::ConfirmKill { name, pids } => {
                    dialog_title(ui, &format!("End {name}?"));
                    ui.label(
                        RichText::new(format!(
                            "{} process(es). Unsaved work in it is lost. GridLock asks it to close first and only forces it when it doesn't.",
                            pids.len()
                        ))
                        .color(TEXT2)
                        .size(12.0),
                    );
                    ui.add_space(10.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if danger_button(ui, "End process", true).clicked() {
                            acts.push(Action::Kill(pids.clone()));
                        }
                        if ghost_button(ui, "Cancel", true).clicked() {
                            acts.push(Action::CloseDialog);
                        }
                    });
                }
            }
        });
        if resp.should_close() {
            acts.push(Action::CloseDialog);
        }
    }

    fn palette_ui(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some((query, sel)) = &mut self.palette else { return };
        let mut items: Vec<(String, String, Action)> = Vec::new();
        for (_, list) in NAV {
            for it in list.iter() {
                let visible = match (it.panel, &self.scan) {
                    (Panel::Nvidia, Some(s)) => s.has_nvidia(),
                    (Panel::Amd, Some(s)) => s.has_amd(),
                    _ => true,
                };
                if visible {
                    items.push((it.title.to_string(), format!("panel {}", it.keywords), Action::Nav(it.panel)));
                }
            }
        }
        if let Some(s) = &self.scan {
            for t in &s.tweaks {
                items.push((t.name.clone(), "tweak".into(), Action::OpenPreview(t.id.clone())));
            }
        }
        let q = query.to_lowercase();
        items.retain(|(n, k, _)| q.is_empty() || n.to_lowercase().contains(&q) || k.contains(&q));
        items.truncate(12);
        let mut chosen: Option<usize> = None;
        // `.palette`: 620 wide, radius 10, a 46px search line, 36px items with
        // an icon and a meta column, a hint footer.
        let frame = Frame::new().fill(BG3).stroke(Stroke::new(1.0, BORDER2)).corner_radius(CornerRadius::same(R_XL)).shadow(egui::Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(140),
        });
        let resp = egui::Modal::new(egui::Id::unique("palette")).frame(frame).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::symmetric(14, 0)).show(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 46.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    icon(ui, crate::icons::SEARCH, 16.0, TEXT3);
                    let te = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text(RichText::new("Go to a panel or find a tweak…").color(TEXT4))
                            .font(regular(14.0))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                    te.request_focus();
                });
            });
            hairline(ui);
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                *sel = (*sel + 1).min(items.len().saturating_sub(1));
            }
            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                *sel = sel.saturating_sub(1);
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) && !items.is_empty() {
                chosen = Some((*sel).min(items.len() - 1));
            }
            Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if items.is_empty() {
                    ui.add_space(22.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("Nothing matches.").size(12.0).color(TEXT3)));
                    ui.add_space(22.0);
                }
                for (i, (n, kind, a)) in items.iter().enumerate() {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, n));
                    if i == *sel || r.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(R), BG5);
                    }
                    let glyph = match a {
                        Action::Nav(p) => panel_icon(*p),
                        _ => crate::icons::TOGGLE_RIGHT,
                    };
                    paint_icon(ui, rect.left_center() + egui::vec2(16.0, 0.0), glyph, 16.0, TEXT3);
                    ui.painter().text(rect.left_center() + egui::vec2(34.0, 0.0), Align2::LEFT_CENTER, n, regular(13.0), TEXT);
                    let meta = if kind.starts_with("panel") { "panel" } else { "tweak" };
                    ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), Align2::RIGHT_CENTER, meta, regular(11.0), TEXT3);
                    if r.clicked() {
                        chosen = Some(i);
                    }
                }
            });
            hairline(ui);
            Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    use crate::icons::{ARROW_DOWN, ARROW_UP, CORNER_DOWN_LEFT};
                    for (keys, what) in [(&[ARROW_UP, ARROW_DOWN][..], "move"), (&[CORNER_DOWN_LEFT][..], "open"), (&[][..], "close")] {
                        if keys.is_empty() {
                            ui.label(RichText::new("esc").font(mono(11.0)).color(TEXT3));
                        }
                        for k in keys {
                            icon(ui, k, 12.0, TEXT3);
                        }
                        ui.label(RichText::new(what).size(11.0).color(TEXT3));
                        ui.add_space(10.0);
                    }
                });
            });
        });
        if let Some(i) = chosen {
            let (_, _, a) = items.swap_remove(i);
            if let Action::OpenPreview(id) = &a {
                if let Some(t) = self.scan.as_ref().and_then(|s| s.tweaks.iter().find(|t| &t.id == id)) {
                    let target = t.places.first().map(|(p, _)| p.as_str()).unwrap_or("tweaks");
                    acts.push(Action::Nav(panel_for(target)));
                    if let Some((p, g)) = t.places.first()
                        && let Some(tab) = crate::panels::tab_for(p, g)
                    {
                        acts.push(Action::Tab(panel_for(p), tab));
                    }
                    acts.push(if t.has_snapshot { Action::OpenRestore(id.clone()) } else { Action::OpenPreview(id.clone()) });
                }
            } else {
                acts.push(a);
            }
            self.palette = None;
        } else if resp.should_close() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.palette = None;
        }
    }
}

/// A placement's panel id → panel.
pub fn panel_for(id: &str) -> Panel {
    match id {
        "security" => Panel::Security,
        "overclock" => Panel::Overclock,
        "nvidia" => Panel::Nvidia,
        "amd" => Panel::Amd,
        "display" => Panel::Display,
        "msimode" => Panel::Msi,
        "registry" => Panel::Registry,
        "latency" => Panel::Latency,
        "fps" => Panel::Fps,
        "games" => Panel::Games,
        "debloat" => Panel::Debloat,
        "troubleshoot" => Panel::Troubleshoot,
        "restore" => Panel::Restore,
        "update" => Panel::Updates,
        _ => Panel::Tweaks,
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
