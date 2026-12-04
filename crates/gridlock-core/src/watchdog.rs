//! Boot watchdog brain (ported from the legacy `watchdog.rs`, made
//! platform-neutral).
//!
//! A change that only takes effect at the next boot can stop the machine from
//! ever reaching the desktop — exactly when the app can't run to undo it.
//! Before such a change, GridLock ARMS a marker holding the exact undo writes.
//! The privileged service calls [`Watchdog::on_boot`] early in every boot and
//! [`Watchdog::on_desktop`] once an interactive session exists:
//!
//! * not armed → nothing to do;
//! * a boot reaches the desktop → the change is good → disarm (commit);
//! * `threshold` consecutive boots never reach it → replay the undo writes →
//!   disarm (auto-rollback).
//!
//! The marker is self-contained (raw targets + values), so the service needs
//! no tweak code to roll back.

use crate::engine::same;
use crate::io::SystemIo;
use crate::snapshot::now_secs;
use crate::target::{Target, Value};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_THRESHOLD: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoOp {
    pub target: Target,
    pub value: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRevert {
    pub label: String,
    pub armed_at: u64,
    pub threshold: u32,
    /// Boots that started under this marker and never reached the desktop.
    pub failed_boots: u32,
    /// The boot that last ran `on_boot` (dedupes repeated ticks in one boot).
    pub last_boot_id: Option<String>,
    pub undo: Vec<UndoOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickOutcome {
    NotArmed,
    SameBoot,
    Counting { failed_boots: u32, threshold: u32 },
    Committed,
    RolledBack { failed: Vec<String> },
}

pub struct Watchdog {
    marker: PathBuf,
}

impl Watchdog {
    pub fn new(marker: impl Into<PathBuf>) -> Self {
        Watchdog { marker: marker.into() }
    }

    pub fn status(&self) -> Result<Option<PendingRevert>, String> {
        match fs::read_to_string(&self.marker) {
            Ok(t) => serde_json::from_str(&t).map(Some).map_err(|e| format!("watchdog marker damaged: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("can't read the watchdog marker: {e}")),
        }
    }

    /// Arm (or extend) the marker. Undo ops for a target already held keep
    /// the first (true original) value.
    pub fn arm(&self, label: &str, undo: Vec<UndoOp>, threshold: u32) -> Result<(), String> {
        let mut p = self.status()?.unwrap_or(PendingRevert {
            label: label.to_string(),
            armed_at: now_secs(),
            threshold: threshold.max(1),
            failed_boots: 0,
            last_boot_id: None,
            undo: Vec::new(),
        });
        for op in undo {
            if !p.undo.iter().any(|o| o.target.identity() == op.target.identity()) {
                p.undo.push(op);
            }
        }
        self.save(&p)
    }

    pub fn disarm(&self) -> Result<(), String> {
        match fs::remove_file(&self.marker) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("can't remove the watchdog marker: {e}")),
        }
    }

    pub fn on_boot(&self, boot_id: &str, io: &dyn SystemIo) -> TickOutcome {
        let mut p = match self.status() {
            Ok(Some(p)) => p,
            Ok(None) => return TickOutcome::NotArmed,
            // A damaged marker can't be trusted to say what to write; leave
            // it for a human rather than guess.
            Err(e) => return TickOutcome::RolledBack { failed: vec![e] },
        };
        if p.last_boot_id.as_deref() == Some(boot_id) {
            return TickOutcome::SameBoot;
        }
        if p.last_boot_id.is_some() {
            p.failed_boots += 1; // the previous boot never committed
        }
        if p.failed_boots >= p.threshold {
            let mut failed = Vec::new();
            for op in p.undo.iter().rev() {
                let r = io.check(&op.target).map_err(|e| e.to_string()).and_then(|_| {
                    io.write(&op.target, op.value.as_ref())?;
                    match io.read(&op.target)? {
                        v if same(v.as_ref(), op.value.as_ref()) => Ok(()),
                        _ => Err("did not stick".to_string()),
                    }
                });
                if let Err(e) = r {
                    failed.push(format!("{}: {e}", op.target));
                }
            }
            if failed.is_empty()
                && let Err(e) = self.disarm()
            {
                failed.push(e);
            }
            return TickOutcome::RolledBack { failed };
        }
        p.last_boot_id = Some(boot_id.to_string());
        let out = TickOutcome::Counting { failed_boots: p.failed_boots, threshold: p.threshold };
        match self.save(&p) {
            Ok(()) => out,
            Err(e) => TickOutcome::RolledBack { failed: vec![e] },
        }
    }

    pub fn on_desktop(&self) -> TickOutcome {
        match self.status() {
            Ok(Some(_)) => match self.disarm() {
                Ok(()) => TickOutcome::Committed,
                Err(e) => TickOutcome::RolledBack { failed: vec![e] },
            },
            _ => TickOutcome::NotArmed,
        }
    }

    fn save(&self, p: &PendingRevert) -> Result<(), String> {
        write_json_atomic(&self.marker, p)
    }
}

pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err(format!("{} is a link; refusing to use it", path.display()));
    }
    let json = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let r = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r.map_err(|e| format!("can't write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeIo;

    fn t() -> Target {
        Target::Registry { key: "HKLM\\SYSTEM\\X".into(), name: "MSISupported".into() }
    }

    fn armed(dir: &Path, io: &FakeIo) -> Watchdog {
        io.set(t(), Value::U32(1)); // the risky value now in place
        let w = Watchdog::new(dir.join("pending.json"));
        w.arm("MSI mode", vec![UndoOp { target: t(), value: Some(Value::U32(0)) }], 3).unwrap();
        w
    }

    #[test]
    fn desktop_commits() {
        let d = tempfile::tempdir().unwrap();
        let io = FakeIo::default();
        let w = armed(d.path(), &io);
        assert!(matches!(w.on_boot("b1", &io), TickOutcome::Counting { failed_boots: 0, .. }));
        assert_eq!(w.on_boot("b1", &io), TickOutcome::SameBoot);
        assert_eq!(w.on_desktop(), TickOutcome::Committed);
        assert_eq!(w.on_boot("b2", &io), TickOutcome::NotArmed);
        assert_eq!(io.get(&t()), Some(Value::U32(1)));
    }

    #[test]
    fn three_failed_boots_roll_back() {
        let d = tempfile::tempdir().unwrap();
        let io = FakeIo::default();
        let w = armed(d.path(), &io);
        assert!(matches!(w.on_boot("b1", &io), TickOutcome::Counting { failed_boots: 0, .. }));
        assert!(matches!(w.on_boot("b2", &io), TickOutcome::Counting { failed_boots: 1, .. }));
        assert!(matches!(w.on_boot("b3", &io), TickOutcome::Counting { failed_boots: 2, .. }));
        assert_eq!(w.on_boot("b4", &io), TickOutcome::RolledBack { failed: vec![] });
        assert_eq!(io.get(&t()), Some(Value::U32(0)));
        assert_eq!(w.status().unwrap(), None);
    }

    #[test]
    fn rollback_rechecks_allowlist_and_keeps_marker_on_failure() {
        let d = tempfile::tempdir().unwrap();
        let io = FakeIo::default();
        let w = armed(d.path(), &io);
        io.deny(t());
        for b in ["b1", "b2", "b3"] {
            w.on_boot(b, &io);
        }
        assert!(matches!(w.on_boot("b4", &io), TickOutcome::RolledBack { ref failed } if failed.len() == 1));
        assert!(w.status().unwrap().is_some());
    }

    #[test]
    fn rearm_keeps_first_original() {
        let d = tempfile::tempdir().unwrap();
        let io = FakeIo::default();
        let w = armed(d.path(), &io);
        w.arm("again", vec![UndoOp { target: t(), value: Some(Value::U32(7)) }], 3).unwrap();
        let p = w.status().unwrap().unwrap();
        assert_eq!(p.undo.len(), 1);
        assert_eq!(p.undo[0].value, Some(Value::U32(0)));
    }
}
