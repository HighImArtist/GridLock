//! The boundary between the core and a real (or fake) system.

use crate::error::Refusal;
use crate::target::{Target, Value};

/// Read and write targets. A platform implements this once; tweaks and the
/// engine never touch files, registries or drivers directly.
///
/// `check` is the allowlist gate. The engine calls it before every read that
/// feeds a write and before every write — including when replaying a snapshot
/// (a snapshot file is never trusted to name what may be written).
pub trait SystemIo: Send + Sync {
    /// `Ok(None)` = the target does not exist (a registry value not set, an
    /// nftables table not loaded). `Err` = it exists or should exist but
    /// couldn't be read — callers fail closed on it.
    fn read(&self, target: &Target) -> Result<Option<Value>, String>;
    /// `None` deletes / removes the target.
    fn write(&self, target: &Target, value: Option<&Value>) -> Result<(), String>;
    /// Whether GridLock may write this target at all.
    fn check(&self, target: &Target) -> Result<(), Refusal>;
    /// True when this IO only simulates (fake root / dry run). Shown in the UI.
    fn is_simulated(&self) -> bool {
        false
    }
}
