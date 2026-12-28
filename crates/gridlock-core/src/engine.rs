//! The one apply / verify / rollback algorithm. Every tweak goes through it,
//! so the safety rules live in exactly one place:
//!
//! 1. Re-derive the plan from the live system (never trust a cached plan).
//! 2. Every target passes the allowlist (`SystemIo::check`).
//! 3. Capture every original in one atomic store write. No backup ⇒ no change.
//! 4. Write each target and read it back. Any failure undoes everything this
//!    apply already wrote, in reverse order, and says what (if anything) is left.

use crate::error::{Refusal, TweakError};
use crate::io::SystemIo;
use crate::snapshot::{SnapshotEntry, SnapshotStore};
use crate::target::{Target, Value, show};
use crate::tweak::{ApplyReport, Change, Detection, Plan, RollbackReport, Tweak, Verification};

/// Value equality as the kernel sees it: text compared trimmed and with runs
/// of whitespace collapsed (`4096\t131072` == `4096 131072`).
pub fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(Value::Text(x)), Some(Value::Text(y))) => norm(x) == norm(y),
        (a, b) => a == b,
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn preview<T: Tweak + ?Sized>(t: &T, io: &dyn SystemIo) -> Result<Plan, Refusal> {
    let desired = t.desired(io)?;
    let mut changes = Vec::with_capacity(desired.len());
    for (target, to) in desired {
        io.check(&target)?;
        let from = io.read(&target).map_err(|e| Refusal::Unknown(format!("can't read {target}: {e}")))?;
        changes.push(Change { target, from, to });
    }
    if changes.is_empty() {
        return Err(Refusal::Unsupported("nothing to change on this system".into()));
    }
    Ok(Plan { tweak_id: t.meta().id.clone(), changes })
}

pub fn detect<T: Tweak + ?Sized>(t: &T, io: &dyn SystemIo) -> Detection {
    match preview(t, io) {
        Ok(p) => {
            let pending = p.pending().count();
            if pending == 0 { Detection::Applied } else { Detection::NotApplied { pending, total: p.changes.len() } }
        }
        Err(refusal) => Detection::Refused { refusal },
    }
}

pub fn verify<T: Tweak + ?Sized>(t: &T, io: &dyn SystemIo) -> Verification {
    let desired = match t.desired(io) {
        Ok(d) => d,
        Err(r) => return Verification::Unknown { reason: r.to_string() },
    };
    let mut details = Vec::new();
    for (target, want) in desired {
        match io.read(&target) {
            Ok(have) if same(have.as_ref(), want.as_ref()) => {}
            Ok(have) => details.push(format!("{target}: {} (want {})", show(have.as_ref()), show(want.as_ref()))),
            Err(e) => return Verification::Unknown { reason: format!("can't read {target}: {e}") },
        }
    }
    if details.is_empty() { Verification::Verified } else { Verification::Mismatch { details } }
}

fn write_and_verify(io: &dyn SystemIo, target: &Target, value: Option<&Value>) -> Result<(), TweakError> {
    io.write(target, value).map_err(|message| TweakError::WriteFailed { target: target.to_string(), message })?;
    let back = io
        .read(target)
        .map_err(|message| TweakError::WriteFailed { target: target.to_string(), message: format!("can't read it back: {message}") })?;
    if !same(back.as_ref(), value) {
        return Err(TweakError::VerifyFailed { target: target.to_string(), wanted: show(value), found: show(back.as_ref()) });
    }
    Ok(())
}

/// Undo one write: only writes when the target no longer holds `value`.
fn put_back(io: &dyn SystemIo, target: &Target, value: Option<&Value>) -> Result<(), TweakError> {
    match io.read(target) {
        Ok(now) if same(now.as_ref(), value) => Ok(()),
        _ => write_and_verify(io, target, value),
    }
}

pub fn apply<T: Tweak + ?Sized>(t: &T, io: &dyn SystemIo, store: &SnapshotStore) -> Result<ApplyReport, TweakError> {
    let meta = t.meta();
    let plan = preview(t, io)?;
    let pending: Vec<&Change> = plan.pending().collect();
    if pending.is_empty() {
        return Ok(ApplyReport { changed: 0, already_applied: true });
    }
    // Capture all originals in one write before touching anything.
    let entries = pending.iter().map(|c| SnapshotEntry::new(&meta.id, &meta.name, c.target.clone(), c.from.clone())).collect();
    let captured = store.capture_all(entries).map_err(TweakError::SnapshotFailed)?;

    let mut written: Vec<&Change> = Vec::with_capacity(pending.len());
    for c in &pending {
        if let Err(cause) = write_and_verify(io, &c.target, c.to.as_ref()) {
            // Undo this apply: the failed target (it may be half-written) and
            // everything before it, newest first, back to the value read just
            // before this apply.
            let mut leftovers = Vec::new();
            for undo in std::iter::once(*c).chain(written.iter().rev().copied()) {
                if put_back(io, &undo.target, undo.from.as_ref()).is_err() {
                    leftovers.push(undo.target.to_string());
                }
            }
            if leftovers.is_empty() {
                // Fully undone: drop the backups this apply added. If even
                // that fails, the entries stay — harmless, restoring them
                // writes the value that is already there.
                let _ = store.remove(&captured);
                return Err(cause);
            }
            return Err(TweakError::RollbackIncomplete { cause: cause.to_string(), leftovers });
        }
        written.push(c);
    }
    Ok(ApplyReport { changed: written.len(), already_applied: false })
}

/// Restore these entries (newest first). Each one is re-checked against the
/// allowlist — the store is data, not authority. Restored entries are removed;
/// failed ones stay so the user can retry.
pub fn restore_entries(entries: Vec<SnapshotEntry>, io: &dyn SystemIo, store: &SnapshotStore) -> RollbackReport {
    let mut report = RollbackReport::default();
    let mut done = Vec::new();
    for e in entries.into_iter().rev() {
        let res = io.check(&e.target).map_err(TweakError::from).and_then(|_| write_and_verify(io, &e.target, e.original.as_ref()));
        match res {
            Ok(()) => {
                report.restored += 1;
                done.push(e.target.identity());
            }
            Err(err) => report.failed.push(format!("{}: {err}", e.target)),
        }
    }
    if let Err(e) = store.remove(&done) {
        report.failed.push(format!("restored, but the restore store couldn't be updated: {e}"));
    }
    report
}

pub fn rollback_tweak(tweak_id: &str, io: &dyn SystemIo, store: &SnapshotStore) -> Result<RollbackReport, TweakError> {
    let entries = store.entries_for(tweak_id).map_err(TweakError::Other)?;
    Ok(restore_entries(entries, io, store))
}

pub fn rollback_all(io: &dyn SystemIo, store: &SnapshotStore) -> Result<RollbackReport, TweakError> {
    let entries = store.list().map_err(TweakError::Other)?;
    Ok(restore_entries(entries, io, store))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeIo;
    use crate::tweak::TweakMeta;

    struct SetTwo {
        meta: TweakMeta,
    }
    impl Tweak for SetTwo {
        fn meta(&self) -> &TweakMeta {
            &self.meta
        }
        fn desired(&self, _io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
            Ok(vec![
                (Target::Sysctl { key: "vm.a".into() }, Some(Value::text("1"))),
                (Target::Sysctl { key: "vm.b".into() }, Some(Value::text("2"))),
            ])
        }
    }

    fn setup() -> (FakeIo, SnapshotStore, tempfile::TempDir, SetTwo) {
        let io = FakeIo::default();
        io.set(Target::Sysctl { key: "vm.a".into() }, Value::text("10"));
        io.set(Target::Sysctl { key: "vm.b".into() }, Value::text("20"));
        let dir = tempfile::tempdir().unwrap();
        let store = SnapshotStore::open(dir.path().join("s.json"));
        (io, store, dir, SetTwo { meta: TweakMeta::new("t.two", "Two", "") })
    }

    #[test]
    fn apply_verify_rollback_roundtrip() {
        let (io, store, _d, t) = setup();
        assert_eq!(t.detect(&io), Detection::NotApplied { pending: 2, total: 2 });
        let r = t.apply(&io, &store).unwrap();
        assert_eq!(r.changed, 2);
        assert_eq!(t.verify(&io), Verification::Verified);
        assert_eq!(t.detect(&io), Detection::Applied);
        assert_eq!(store.entries_for("t.two").unwrap().len(), 2);
        // Re-apply is a no-op and keeps the true originals.
        assert!(t.apply(&io, &store).unwrap().already_applied);
        let rb = t.rollback(&io, &store).unwrap();
        assert_eq!(rb.restored, 2);
        assert!(rb.failed.is_empty());
        assert_eq!(io.get(&Target::Sysctl { key: "vm.a".into() }), Some(Value::text("10")));
        assert_eq!(io.get(&Target::Sysctl { key: "vm.b".into() }), Some(Value::text("20")));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn failed_write_undoes_earlier_writes_and_drops_backups() {
        let (io, store, _d, t) = setup();
        io.fail_writes_to(Target::Sysctl { key: "vm.b".into() });
        let err = t.apply(&io, &store).unwrap_err();
        assert!(matches!(err, TweakError::WriteFailed { .. }), "{err}");
        assert_eq!(io.get(&Target::Sysctl { key: "vm.a".into() }), Some(Value::text("10")));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn write_that_does_not_stick_is_a_verify_failure_and_is_undone() {
        let (io, store, _d, t) = setup();
        io.ignore_writes_to(Target::Sysctl { key: "vm.b".into() });
        let err = t.apply(&io, &store).unwrap_err();
        assert!(matches!(err, TweakError::VerifyFailed { .. }), "{err}");
        assert_eq!(io.get(&Target::Sysctl { key: "vm.a".into() }), Some(Value::text("10")));
    }

    #[test]
    fn unsaved_backup_means_nothing_changes() {
        let (io, _store, dir, t) = setup();
        let p = dir.path().join("broken.json");
        std::fs::write(&p, "garbage").unwrap();
        let store = SnapshotStore::open(&p);
        assert!(matches!(t.apply(&io, &store), Err(TweakError::SnapshotFailed(_))));
        assert_eq!(io.get(&Target::Sysctl { key: "vm.a".into() }), Some(Value::text("10")));
        assert_eq!(io.writes(), 0);
    }

    #[test]
    fn disallowed_target_is_refused_before_any_read() {
        let (io, store, _d, t) = setup();
        io.deny(Target::Sysctl { key: "vm.b".into() });
        assert!(matches!(t.preview(&io), Err(Refusal::NotAllowed(_))));
        assert!(matches!(t.apply(&io, &store), Err(TweakError::Refused(Refusal::NotAllowed(_)))));
        assert_eq!(io.writes(), 0);
    }

    #[test]
    fn unreadable_target_fails_closed() {
        let (io, store, _d, t) = setup();
        io.fail_reads_of(Target::Sysctl { key: "vm.a".into() });
        assert!(matches!(t.detect(&io), Detection::Refused { refusal: Refusal::Unknown(_) }));
        assert!(t.apply(&io, &store).is_err());
        assert_eq!(io.writes(), 0);
    }

    #[test]
    fn replay_rechecks_the_allowlist() {
        let (io, store, _d, t) = setup();
        t.apply(&io, &store).unwrap();
        io.deny(Target::Sysctl { key: "vm.a".into() });
        let rb = rollback_all(&io, &store).unwrap();
        assert_eq!(rb.restored, 1);
        assert_eq!(rb.failed.len(), 1);
        // The refused entry stays in the store.
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn whitespace_insensitive_compare() {
        assert!(same(Some(&Value::text("4096\t131072 ")), Some(&Value::text("4096 131072"))));
        assert!(!same(Some(&Value::text("1")), None));
        assert!(same(None, None));
    }
}
