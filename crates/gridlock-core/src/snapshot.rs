//! The restore store: the original value of every target GridLock changed,
//! captured BEFORE the write.
//!
//! Rules carried over from the legacy `restore.rs`:
//! * **Capture before change.** The engine saves originals first; if the save
//!   fails nothing is written.
//! * **First write wins.** Re-applying (or a second tweak touching the same
//!   target) never overwrites the true original.
//! * **`original: None` means "did not exist"**, and restoring it deletes.
//! * **Atomic on disk.** Temp file + fsync + rename, under an OS file lock,
//!   so a crash never leaves a torn store and two processes can't interleave.
//! * **A corrupt store blocks changes** instead of being silently replaced.
//! * **The file is data, not authority.** Every replayed entry goes through
//!   `SystemIo::check` again (see `engine::rollback_*`).

use crate::target::{Target, Value};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotEntry {
    pub tweak_id: String,
    pub label: String,
    pub captured_at: u64,
    pub target: Target,
    pub original: Option<Value>,
    /// The change only takes effect at the next boot; the boot watchdog guards it.
    #[serde(default)]
    pub reboot_to_revert: bool,
}

impl SnapshotEntry {
    pub fn new(tweak_id: &str, label: &str, target: Target, original: Option<Value>) -> Self {
        SnapshotEntry {
            tweak_id: tweak_id.to_string(),
            label: label.to_string(),
            captured_at: now_secs(),
            target,
            original,
            reboot_to_revert: false,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    entries: Vec<SnapshotEntry>,
}

pub struct SnapshotStore {
    path: PathBuf,
    in_process: Mutex<()>,
    /// Per-user store: folder 0700, files 0600 (Unix).
    private: bool,
    /// Why this store can't be used (no home folder): every call fails
    /// instead of falling back to a shared folder such as /tmp.
    unavailable: Option<String>,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl SnapshotStore {
    /// The admin store (world-readable so the UI can list it).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        SnapshotStore { path: path.into(), in_process: Mutex::new(()), private: false, unavailable: None }
    }

    /// A per-user store: its folder is created 0700 and its files 0600.
    pub fn open_private(path: impl Into<PathBuf>) -> Self {
        SnapshotStore { private: true, ..Self::open(path) }
    }

    /// A store that refuses every call with `why`.
    pub fn unavailable(why: impl Into<String>) -> Self {
        SnapshotStore { unavailable: Some(why.into()), ..Self::open(PathBuf::new()) }
    }

    fn usable(&self) -> Result<(), String> {
        match &self.unavailable {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// All entries, oldest first.
    pub fn list(&self) -> Result<Vec<SnapshotEntry>, String> {
        self.usable()?;
        let _g = self.in_process.lock().map_err(|_| "store lock poisoned".to_string())?;
        Ok(self.read()?.entries)
    }

    pub fn entries_for(&self, tweak_id: &str) -> Result<Vec<SnapshotEntry>, String> {
        Ok(self.list()?.into_iter().filter(|e| e.tweak_id == tweak_id).collect())
    }

    pub fn has(&self, tweak_id: &str) -> bool {
        self.entries_for(tweak_id).map(|v| !v.is_empty()).unwrap_or(false)
    }

    /// Save every entry whose target isn't held yet, all in one atomic write.
    /// Returns the identities that were newly captured (the engine removes
    /// exactly those if the change then fails). `Err` ⇒ nothing was saved.
    pub fn capture_all(&self, new: Vec<SnapshotEntry>) -> Result<Vec<String>, String> {
        self.update(|file| {
            let mut added = Vec::new();
            for e in new {
                let ident = e.target.identity();
                if file.entries.iter().any(|x| x.target.identity() == ident) {
                    continue; // first write wins
                }
                added.push(ident);
                file.entries.push(e);
            }
            Ok(added)
        })
    }

    /// Drop the entries for these target identities.
    pub fn remove(&self, identities: &[String]) -> Result<(), String> {
        if identities.is_empty() {
            return Ok(());
        }
        self.update(|file| {
            file.entries.retain(|e| !identities.contains(&e.target.identity()));
            Ok(())
        })
    }

    fn lock_path(&self) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(".lock");
        PathBuf::from(p)
    }

    /// Read-modify-write under the in-process mutex and an OS file lock.
    fn update<T>(&self, f: impl FnOnce(&mut StoreFile) -> Result<T, String>) -> Result<T, String> {
        self.usable()?;
        let _g = self.in_process.lock().map_err(|_| "store lock poisoned".to_string())?;
        if let Some(dir) = self.path.parent() {
            create_dir(dir, self.private).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
        let mut lock_opts = OpenOptions::new();
        lock_opts.create(true).truncate(false).write(true);
        let lock_file = open_no_follow(&mut lock_opts, &self.lock_path(), 0o600).map_err(|e| format!("can't open the store lock: {e}"))?;
        lock_file.lock().map_err(|e| format!("can't lock the store: {e}"))?;
        let mut file = self.read()?;
        let out = f(&mut file)?;
        file.version = FORMAT_VERSION;
        self.write_atomic(&file)?;
        Ok(out)
    }

    fn read(&self) -> Result<StoreFile, String> {
        let mut text = String::new();
        let opened = open_no_follow(OpenOptions::new().read(true), &self.path, 0).and_then(|mut f| f.read_to_string(&mut text));
        match opened {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StoreFile::default()),
            Err(e) => return Err(format!("can't read the restore store {}: {e}", self.path.display())),
        }
        if text.trim().is_empty() {
            return Ok(StoreFile::default());
        }
        let file: StoreFile = serde_json::from_str(&text).map_err(|e| {
            format!(
                "the restore store {} is damaged ({e}); GridLock won't change anything until it is fixed or moved aside",
                self.path.display()
            )
        })?;
        if file.version > FORMAT_VERSION {
            return Err(format!("the restore store was written by a newer GridLock (format {})", file.version));
        }
        Ok(file)
    }

    fn write_atomic(&self, file: &StoreFile) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(format!(".tmp-{}", std::process::id()));
        let tmp = PathBuf::from(tmp);
        let result = (|| -> std::io::Result<()> {
            let mode = if self.private { 0o600 } else { 0o644 };
            let mut f = open_no_follow(OpenOptions::new().write(true).create_new(true), &tmp, mode)?;
            f.write_all(&json)?;
            f.sync_all()?;
            set_mode(&tmp, mode)?;
            fs::rename(&tmp, &self.path)?;
            if let Some(dir) = self.path.parent() {
                // Persist the rename itself. Directories can't be opened for
                // sync on Windows; best-effort there.
                if let Ok(d) = File::open(dir) {
                    let _ = d.sync_all();
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(|e| format!("can't write the restore store {}: {e}", self.path.display()))
    }
}

/// Open the store, its lock or its temp file in one step without following
/// a link at the final component (a symlink could redirect a privileged
/// write anywhere; a check before the open could be raced). Unix:
/// `O_NOFOLLOW` (a link fails with ELOOP). Windows: open the reparse point
/// itself and refuse it.
#[cfg(unix)]
fn open_no_follow(opts: &mut OpenOptions, p: &Path, mode: u32) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    if mode != 0 {
        opts.mode(mode);
    }
    opts.custom_flags(libc::O_NOFOLLOW).open(p).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            std::io::Error::other(format!("{} is a link; refusing to use it", p.display()))
        } else {
            e
        }
    })
}
#[cfg(windows)]
fn open_no_follow(opts: &mut OpenOptions, p: &Path, _mode: u32) -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let f = opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
    if f.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other(format!("{} is a link; refusing to use it", p.display())));
    }
    Ok(f)
}

/// The store folder; a per-user one is 0700 (Unix).
fn create_dir(dir: &Path, private: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::DirBuilderExt;
        return fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
    }
    let _ = private;
    fs::create_dir_all(dir)
}

/// The admin store is world-readable (so the unprivileged UI can list a
/// root-owned store) but only its owner can write it; a per-user store is
/// its owner's alone.
#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(p: &str) -> Target {
        Target::Sysctl { key: p.into() }
    }

    #[test]
    fn missing_file_is_empty_and_first_write_wins() {
        let dir = tempfile::tempdir().unwrap();
        let s = SnapshotStore::open(dir.path().join("snap.json"));
        assert!(s.list().unwrap().is_empty());
        let a = s.capture_all(vec![SnapshotEntry::new("t1", "T1", attr("vm.swappiness"), Some(Value::text("60")))]).unwrap();
        assert_eq!(a.len(), 1);
        // Same target again, different "original": ignored.
        let b = s.capture_all(vec![SnapshotEntry::new("t2", "T2", attr("vm.swappiness"), Some(Value::text("10")))]).unwrap();
        assert!(b.is_empty());
        let all = s.list().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].original, Some(Value::text("60")));
        assert_eq!(all[0].tweak_id, "t1");
    }

    #[test]
    fn corrupt_store_refuses_instead_of_resetting() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("snap.json");
        fs::write(&p, "{not json").unwrap();
        let s = SnapshotStore::open(&p);
        assert!(s.list().is_err());
        assert!(s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None)]).is_err());
        // Untouched.
        assert_eq!(fs::read_to_string(&p).unwrap(), "{not json");
    }

    #[test]
    fn newer_format_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("snap.json");
        fs::write(&p, r#"{"version": 99, "entries": []}"#).unwrap();
        assert!(SnapshotStore::open(&p).list().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_store_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("elsewhere.json");
        fs::write(&real, "").unwrap();
        let link = dir.path().join("snap.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let s = SnapshotStore::open(&link);
        assert!(s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None)]).is_err());
    }

    /// Finding 11: the lock file is opened without following a link, and
    /// a per-user store is private.
    #[cfg(unix)]
    #[test]
    fn lock_link_refused_and_private_store_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, "keep").unwrap();
        let p = dir.path().join("a").join("snap.json");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join("a/snap.json.lock")).unwrap();
        let s = SnapshotStore::open(&p);
        let e = s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None)]).unwrap_err();
        assert!(e.contains("link"), "{e}");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");

        let p = dir.path().join("home/state/gridlock/snapshots.json");
        let s = SnapshotStore::open_private(&p);
        s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None)]).unwrap();
        let mode = |q: &Path| fs::metadata(q).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        assert_eq!(mode(&p), 0o600);
        assert_eq!(s.list().unwrap().len(), 1);
    }

    #[test]
    fn unavailable_store_refuses_everything() {
        let s = SnapshotStore::unavailable("no home folder");
        assert_eq!(s.list().unwrap_err(), "no home folder");
        assert!(s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None)]).is_err());
        assert!(s.remove(&["x".into()]).is_err());
    }

    #[test]
    fn remove_only_named_identities() {
        let dir = tempfile::tempdir().unwrap();
        let s = SnapshotStore::open(dir.path().join("snap.json"));
        s.capture_all(vec![SnapshotEntry::new("t", "T", attr("a.b"), None), SnapshotEntry::new("t", "T", attr("c.d"), None)]).unwrap();
        s.remove(&[attr("a.b").identity()]).unwrap();
        let left = s.list().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].target, attr("c.d"));
    }
}
