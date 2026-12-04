//! Errors. A [`Refusal`] is the fail-closed answer: GridLock could not prove
//! the change is safe here, so it will not make it.

use thiserror::Error;

/// Why a tweak will not be applied. Never a crash — a state the UI shows.
#[derive(Debug, Clone, PartialEq, Eq, Error, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum Refusal {
    /// The hardware, driver or OS does not offer this lever.
    #[error("not supported here: {0}")]
    Unsupported(String),
    /// Another manager owns this setting (power-profiles-daemon, tuned,
    /// GameMode, a firewall front-end…). Writing behind its back would be undone
    /// or fight it.
    #[error("managed by something else: {0}")]
    Conflict(String),
    /// The current state could not be read, so the change can't be verified
    /// safe. Fail closed.
    #[error("couldn't verify it is safe: {0}")]
    Unknown(String),
    /// The target is outside GridLock's allowlist.
    #[error("not allowed: {0}")]
    NotAllowed(String),
}

#[derive(Debug, Error)]
pub enum TweakError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("couldn't save a restore point, so nothing was changed: {0}")]
    SnapshotFailed(String),
    #[error("writing {target} failed: {message}")]
    WriteFailed { target: String, message: String },
    /// The write reported success but reading back shows something else.
    #[error("{target} reads back {found:?} after writing {wanted:?}")]
    VerifyFailed { target: String, wanted: String, found: String },
    /// The change failed and the automatic undo failed too — the user must
    /// know exactly what is left.
    #[error("{cause}; undo also failed for: {}", leftovers.join(", "))]
    RollbackIncomplete { cause: String, leftovers: Vec<String> },
    #[error("{0}")]
    Other(String),
}

impl TweakError {
    pub fn other(e: impl std::fmt::Display) -> Self {
        TweakError::Other(e.to_string())
    }
}
