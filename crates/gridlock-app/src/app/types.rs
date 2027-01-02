//! What the UI holds and what it can be asked to do.
use super::*;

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
    /// What this PC is made of: a name and what it is.
    pub parts: Vec<(&'static str, String)>,
}

impl Scan {
    pub fn has_nvidia(&self) -> bool {
        self.gpus.iter().any(|g| g.vendor == Vendor::Nvidia)
    }
    pub fn has_amd(&self) -> bool {
        self.cpu_name.to_ascii_uppercase().contains("AMD") || self.gpus.iter().any(|g| g.vendor == Vendor::Amd)
    }
}

/// One process group in the What's running (all processes of one name).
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
    /// Read the system again (Undo' Refresh).
    Rescan,
    OpenBundle(String),
    ApplyBundle(String),
    AskKill(String, Vec<u32>),
    Kill(Vec<u32>),
    /// One colour for all of GridLock, or each part its own again.
    SetAccent(Option<Color32>),
    Draft(String, String),
    /// Switch the automatic update check on or off.
    SetUpdateAuto(bool),
    /// Start the newly installed GridLock and close this one (Linux, after an update).
    RestartApp,
    /// Hide the update banner until GridLock starts again.
    HideUpdate,
}
