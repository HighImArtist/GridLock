//! GridLock core — everything that is the same on every OS.
//!
//! * [`tweak`]: the `Tweak` trait (detect / preview / apply / verify / rollback)
//!   and its metadata.
//! * [`target`]: *what* a change touches (a kernel attribute, a sysctl, a
//!   registry value, …) as plain data, plus the value written there.
//! * [`io`]: the `SystemIo` trait a platform implements to read/write targets,
//!   with an allowlist gate. Tests use [`fake::FakeIo`].
//! * [`snapshot`]: the restore store. Originals are captured *before* any write,
//!   first-write-wins, atomic on disk.
//! * [`engine`]: the one apply/rollback algorithm every tweak goes through.
//! * [`lever`]: tweaks that take one parsed, range-checked argument.
//! * [`vpn`], [`killswitch`]: WireGuard config validation and the
//!   platform-neutral kill-switch plan.
//! * [`protocol`]: requests the unprivileged UI sends to the privileged helper.
//! * [`watchdog`]: boot-failure auto-rollback brain for reboot-to-revert changes.

pub mod engine;
pub mod error;
pub mod fake;
pub mod io;
pub mod killswitch;
pub mod lever;
pub mod protocol;
pub mod snapshot;
pub mod target;
pub mod tweak;
pub mod vpn;
pub mod watchdog;

pub use error::{Refusal, TweakError};
pub use io::SystemIo;
pub use snapshot::SnapshotStore;
pub use target::{AttrFormat, Target, Value};
pub use tweak::{Category, Detection, Plan, Privilege, Tier, Tweak, TweakMeta, Verification};
