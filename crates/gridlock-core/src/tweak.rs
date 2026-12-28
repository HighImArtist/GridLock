//! The tweak model. A tweak only has to say *what the end state should be*
//! (`desired`); preview, apply, verify and rollback are the shared engine, so
//! every tweak gets the same snapshot-before-write and fail-closed behaviour.

use crate::engine;
use crate::error::{Refusal, TweakError};
use crate::io::SystemIo;
use crate::snapshot::SnapshotStore;
use crate::target::{Target, Value};
use serde::{Deserialize, Serialize};

/// How much a tweak gives up. Mirrors the legacy app's Safe / Advanced / Caution tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Nothing here can break anything.
    Safe,
    /// Changes how the system behaves in a way most people want.
    Advanced,
    /// Gives something up — read the description first.
    Caution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Performance,
    Gaming,
    Power,
    Storage,
    Network,
    Privacy,
    Security,
    Gpu,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Performance => "Performance",
            Category::Gaming => "Gaming",
            Category::Power => "Power",
            Category::Storage => "Storage",
            Category::Network => "Network",
            Category::Privacy => "Privacy",
            Category::Security => "Security",
            Category::Gpu => "GPU",
        }
    }
}

/// Who may make the change. `Admin` tweaks go through the privileged helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Privilege {
    User,
    Admin,
}

/// How long an applied tweak lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Persistence {
    /// Runtime only (sysfs, sysctl, nftables): a reboot puts it back.
    UntilReboot,
    /// Survives a reboot (registry, power scheme).
    Persistent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweakMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: Category,
    pub tier: Tier,
    pub privilege: Privilege,
    pub persistence: Persistence,
    /// Where the UI shows it: (panel id, section/tab id), e.g. `("fps",
    /// "pipeline")`. A tweak can appear on several panels (HAGS is on both
    /// FPS Boost and NVIDIA Optimizer), exactly as in the legacy app.
    #[serde(default)]
    pub places: Vec<(String, String)>,
    /// Takes effect only after a restart / after signing out.
    #[serde(default)]
    pub needs_reboot: bool,
    #[serde(default)]
    pub needs_relog: bool,
}

impl TweakMeta {
    pub fn new(id: impl Into<String>, name: impl Into<String>, description: impl Into<String>) -> Self {
        TweakMeta {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            category: Category::Performance,
            tier: Tier::Safe,
            privilege: Privilege::Admin,
            persistence: Persistence::UntilReboot,
            places: Vec::new(),
            needs_reboot: false,
            needs_relog: false,
        }
    }
    pub fn place(mut self, panel: &str, group: &str) -> Self {
        self.places.push((panel.to_string(), group.to_string()));
        self
    }
    pub fn shown_on(&self, panel: &str) -> bool {
        self.places.iter().any(|(p, _)| p == panel)
    }
    pub fn shown_in(&self, panel: &str, group: &str) -> bool {
        self.places.iter().any(|(p, g)| p == panel && g == group)
    }
    pub fn category(mut self, c: Category) -> Self {
        self.category = c;
        self
    }
    pub fn tier(mut self, t: Tier) -> Self {
        self.tier = t;
        self
    }
    pub fn privilege(mut self, p: Privilege) -> Self {
        self.privilege = p;
        self
    }
    pub fn persistence(mut self, p: Persistence) -> Self {
        self.persistence = p;
        self
    }
}

/// One write the tweak would make: `from` is what is there now (None = not set).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub target: Target,
    pub from: Option<Value>,
    pub to: Option<Value>,
}

impl Change {
    pub fn is_pending(&self) -> bool {
        !engine::same(self.from.as_ref(), self.to.as_ref())
    }
}

/// Everything `apply` would do, computed read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub tweak_id: String,
    pub changes: Vec<Change>,
}

impl Plan {
    pub fn pending(&self) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter(|c| c.is_pending())
    }
    pub fn is_noop(&self) -> bool {
        self.pending().next().is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Detection {
    /// Every target already has the desired value.
    Applied,
    /// `pending` of `total` targets differ.
    NotApplied { pending: usize, total: usize },
    /// Not available here / can't be verified safe.
    Refused { refusal: Refusal },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Verification {
    Verified,
    Mismatch { details: Vec<String> },
    Unknown { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApplyReport {
    pub changed: usize,
    pub already_applied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RollbackReport {
    pub restored: usize,
    /// Targets that could not be restored; their snapshot entries are kept.
    pub failed: Vec<String>,
}

pub trait Tweak: Send + Sync {
    fn meta(&self) -> &TweakMeta;

    /// The end state this tweak wants, read-only. Return a [`Refusal`] when
    /// the precondition can't be verified (fail closed): unsupported hardware,
    /// another manager owns the setting, a value can't be read.
    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal>;

    /// Read-only: is it here, and is it on?
    fn detect(&self, io: &dyn SystemIo) -> Detection {
        engine::detect(self, io)
    }
    /// Read-only: the exact writes `apply` would make (current → new).
    fn preview(&self, io: &dyn SystemIo) -> Result<Plan, Refusal> {
        engine::preview(self, io)
    }
    /// Capture originals, write, read back. Undoes itself if any step fails.
    fn apply(&self, io: &dyn SystemIo, store: &SnapshotStore) -> Result<ApplyReport, TweakError> {
        engine::apply(self, io, store)
    }
    /// Read back every target and compare with the desired state.
    fn verify(&self, io: &dyn SystemIo) -> Verification {
        engine::verify(self, io)
    }
    /// Put back the originals captured for this tweak.
    fn rollback(&self, io: &dyn SystemIo, store: &SnapshotStore) -> Result<RollbackReport, TweakError> {
        engine::rollback_tweak(&self.meta().id, io, store)
    }
}
