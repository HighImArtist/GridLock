//! Quarantine: move a dangerous file somewhere it can't run, restorably
//! (ported from the legacy `quarantine.rs`). The bytes are XOR-scrambled into
//! `<id>.qdata` (it can't be opened or run, and antivirus won't keep
//! re-flagging the stored copy) next to a `<id>.json` record of where it came
//! from and why. The file is first renamed into the store, so what gets
//! quarantined is exactly what sat at the path. Restore writes it back
//! (renaming if the original path is taken), re-attaches the download origin
//! (Mark-of-the-Web / `user.xdg.origin.url`) and, on Linux, leaves the run
//! permission off.
//!
//! The store is per user: `%LOCALAPPDATA%\GridLock\Quarantine` or
//! `~/.local/share/gridlock/quarantine` (mode 0700). GridLock's window never
//! runs elevated, so a restore never writes with more rights than the user.

use crate::Platform;
use gridlock_core::protocol::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const KEY: &[u8; 16] = b"GridLock-Quarant";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub original_path: String,
    pub sha256: String,
    pub size: u64,
    pub level: String,
    pub reason: String,
    pub when: u64,
    /// Windows: the original Zone.Identifier stream.
    #[serde(default)]
    pub zone_identifier: Option<String>,
    /// Linux: the `user.xdg.origin.url` attribute.
    #[serde(default)]
    pub origin_url: Option<String>,
}

pub fn store_dir(p: &Platform) -> Result<PathBuf, String> {
    let dir = if p.is_simulated() {
        p.root().join("quarantine")
    } else {
        crate::user_data_dir().ok_or("no per-user data folder")?.join(if cfg!(windows) { "Quarantine" } else { "quarantine" })
    };
    create_private_dir(&dir)?;
    Ok(dir)
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("Can't create the quarantine: {e}"))?;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        Ok(())
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't create the quarantine: {e}"))
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn scramble(buf: &mut [u8], offset: u64) {
    for (i, b) in buf.iter_mut().enumerate() {
        *b ^= KEY[((offset + i as u64) % KEY.len() as u64) as usize];
    }
}

/// Copy `src` to `dst` scrambled; returns (bytes, SHA-256 of the plain bytes).
fn copy_scrambled(src: &mut impl Read, dst: &mut impl Write) -> std::io::Result<(u64, String)> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut off = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok((off, format!("{:x}", h.finalize())));
        }
        h.update(&buf[..n]);
        scramble(&mut buf[..n], off);
        dst.write_all(&buf[..n])?;
        off += n as u64;
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Refuse anything a mistaken request could use to remove a system file:
/// protected OS and program folders, links, non-files.
fn refuse_path(path: &Path) -> Option<&'static str> {
    if !path.is_absolute() {
        return Some("Path must be absolute");
    }
    let Ok(m) = std::fs::symlink_metadata(path) else { return Some("File not found") };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Some("Links and folders can't be quarantined");
        }
        let lc = path.to_string_lossy().to_ascii_lowercase();
        // From the API and known folders, not from %ProgramFiles% etc.
        use ::windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86};
        let kf = |id| crate::windows::known_folder(id).map(|p| p.to_string_lossy().into_owned());
        let protected = [Some(crate::windows::windows_dir()), kf(&FOLDERID_ProgramFiles), kf(&FOLDERID_ProgramFilesX86)]
            .into_iter()
            .flatten()
            .map(|p| p.to_ascii_lowercase().trim_end_matches('\\').to_string() + "\\");
        for p in protected {
            if lc.starts_with(&p) {
                return Some("Files inside Windows or Program Files can't be quarantined from here — use Windows Security");
            }
        }
    }
    if !m.is_file() {
        return Some("Links and folders can't be quarantined");
    }
    #[cfg(not(windows))]
    {
        const PROTECTED: &[&str] = &[
            "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/etc", "/boot", "/opt", "/var/lib", "/snap", "/proc", "/sys", "/dev",
            "/run",
        ];
        if PROTECTED.iter().any(|p| path.starts_with(p)) {
            return Some("System files can't be quarantined from here — use your package manager");
        }
    }
    None
}

static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A collision-resistant id whose `.qdata` file this call created exclusively.
fn reserve_entry(dir: &Path) -> Result<(String, PathBuf, std::fs::File), String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("{nanos:x}-{pid:x}-{seq:x}");
        let data_path = dir.join(format!("{id}.qdata"));
        match private_create(&data_path) {
            Ok(f) => return Ok((id, data_path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Can't write quarantine: {e}")),
        }
    }
    Err("Couldn't reserve a unique quarantine id".into())
}

/// create_new; owner-only on Unix.
fn private_create(p: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

/// The download origin to keep with the record.
fn origin_of(path: &Path) -> (Option<String>, Option<String>) {
    #[cfg(windows)]
    {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        (std::fs::read_to_string(&ads).ok().filter(|s| s.len() < 4096), None)
    }
    #[cfg(not(windows))]
    {
        let url = super::engine::lock_for_read(path, 1).and_then(|f| super::engine::read_origin(path, &f)).and_then(|m| m.host_url);
        (None, url)
    }
}

/// Quarantine `path` into `store`.
pub fn quarantine_in(store: &Path, path: &Path, level: &str, reason: &str) -> Result<Entry, String> {
    if let Some(why) = refuse_path(path) {
        return Err(why.into());
    }
    let (zone_identifier, origin_url) = origin_of(path);
    let (id, data_path, mut dst) = reserve_entry(store)?;
    let meta_path = store.join(format!("{id}.json"));
    // Move it out of reach first (same filesystem); fall back to copy+remove.
    let staging = store.join(format!("{id}.staging"));
    let moved = std::fs::rename(path, &staging).is_ok();
    let undo = |why: String| -> String {
        let _ = std::fs::remove_file(&data_path);
        if moved && std::fs::rename(&staging, path).is_err() {
            return format!("{why}; the file is kept at {}", staging.display());
        }
        why
    };
    let copied = std::fs::File::open(if moved { &staging } else { path })
        .map_err(|e| format!("Can't read the file: {e}"))
        .and_then(|mut src| copy_scrambled(&mut src, &mut dst).map_err(|e| format!("Copy failed: {e}")));
    drop(dst);
    let (size, sha256) = copied.map_err(&undo)?;
    let entry = Entry {
        id: id.clone(),
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        original_path: path.display().to_string(),
        sha256,
        size,
        level: level.to_string(),
        reason: reason.chars().take(600).collect(),
        when: now(),
        zone_identifier,
        origin_url,
    };
    let json = serde_json::to_vec_pretty(&entry).map_err(|e| undo(e.to_string()))?;
    if let Err(e) = private_create(&meta_path).and_then(|mut f| f.write_all(&json)) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&meta_path);
        }
        return Err(undo(format!("Can't write quarantine record: {e}")));
    }
    let removed = if moved { std::fs::remove_file(&staging) } else { std::fs::remove_file(path) };
    if let Err(e) = removed {
        let _ = std::fs::remove_file(&meta_path);
        return Err(undo(format!("Couldn't remove the original (is it open or running?): {e}")));
    }
    Ok(entry)
}

pub fn list_in(store: &Path) -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(store)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<Entry>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|e| valid_id(&e.id))
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.when));
    v
}

fn load(store: &Path, id: &str) -> Result<Entry, String> {
    if !valid_id(id) {
        return Err("Invalid quarantine id".into());
    }
    let raw = std::fs::read(store.join(format!("{id}.json"))).map_err(|_| "Not found in quarantine".to_string())?;
    let e: Entry = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if e.id != id {
        return Err("Quarantine record is damaged".into());
    }
    Ok(e)
}

fn free_target(original: &Path) -> PathBuf {
    if !original.exists() {
        return original.to_path_buf();
    }
    let stem = original.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = original.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    let parent = original.parent().unwrap_or(Path::new("."));
    (1..100)
        .map(|i| parent.join(format!("{stem} (restored{}){ext}", if i == 1 { String::new() } else { format!(" {i}") })))
        .find(|p| !p.exists())
        .unwrap_or_else(|| parent.join(format!("{stem} (restored {}){ext}", now())))
}

pub fn restore_in(store: &Path, id: &str) -> Result<String, String> {
    let e = load(store, id)?;
    let original = PathBuf::from(&e.original_path);
    if !original.is_absolute() {
        return Err("Quarantine record is damaged".into());
    }
    if let Some(parent) = original.parent() {
        std::fs::create_dir_all(parent).map_err(|x| format!("Can't recreate the folder: {x}"))?;
    }
    let target = free_target(&original);
    let mut src = std::fs::File::open(store.join(format!("{id}.qdata"))).map_err(|x| x.to_string())?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|x| x.to_string())?;
    copy_scrambled(&mut src, &mut dst).map_err(|x| x.to_string())?;
    // Keep the download warning on it: the system still gets a say on first run.
    #[cfg(windows)]
    {
        drop(dst);
        let mut ads = target.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        let zi = e.zone_identifier.clone().unwrap_or_else(|| "[ZoneTransfer]\r\nZoneId=3\r\n".into());
        let _ = std::fs::write(&ads, zi);
    }
    #[cfg(not(windows))]
    {
        use std::os::fd::AsRawFd;
        let url = e.origin_url.clone().unwrap_or_else(|| "quarantine:restored".into());
        // SAFETY: open descriptor; name and value are valid buffers of the given length.
        unsafe {
            libc::fsetxattr(dst.as_raw_fd(), c"user.xdg.origin.url".as_ptr(), url.as_ptr().cast(), url.len(), 0);
        }
        drop(dst);
    }
    let _ = std::fs::remove_file(store.join(format!("{id}.qdata")));
    let _ = std::fs::remove_file(store.join(format!("{id}.json")));
    Ok(target.display().to_string())
}

pub fn delete_in(store: &Path, id: &str) -> Result<(), String> {
    load(store, id)?;
    std::fs::remove_file(store.join(format!("{id}.qdata"))).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(store.join(format!("{id}.json")));
    Ok(())
}

// ── Platform-facing API ──────────────────────────────────────

pub fn list(p: &Platform) -> Value {
    match store_dir(p) {
        Ok(d) => json!({ "ok": true, "items": list_in(&d), "dir": d.display().to_string() }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

pub fn quarantine(p: &Platform, path: &Path, level: &str, reason: &str) -> Result<Entry, String> {
    quarantine_in(&store_dir(p)?, path, level, reason)
}

/// Quarantine a file the user picked from a verdict.
pub fn quarantine_file(p: &Platform, path: &str, level: &str, reason: &str) -> Response {
    let level = if ["malicious", "suspicious", "caution", "clean"].contains(&level) { level } else { "manual" };
    match quarantine(p, Path::new(path), level, reason) {
        Ok(e) => Response::ok(format!("{} moved to quarantine", e.name), json!({ "entry": e })),
        Err(e) => Response::err(format!("Could not quarantine the file: {e}")),
    }
}

pub fn restore(p: &Platform, id: &str) -> Response {
    match store_dir(p).and_then(|d| restore_in(&d, id)) {
        Ok(path) => Response::ok(format!("Restored to {path}"), json!({ "path": path })),
        Err(e) => Response::err(format!("Restore failed: {e}")),
    }
}

pub fn delete(p: &Platform, id: &str) -> Response {
    match store_dir(p).and_then(|d| delete_in(&d, id)) {
        Ok(()) => Response::ok("Deleted from quarantine", Value::Null),
        Err(e) => Response::err(format!("Delete failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scramble_round_trips_across_chunk_boundaries() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i * 7) as u8).collect();
        let mut enc = Vec::new();
        copy_scrambled(&mut &data[..], &mut enc).unwrap();
        assert_ne!(enc[..2], data[..2]);
        let mut dec = Vec::new();
        copy_scrambled(&mut &enc[..], &mut dec).unwrap();
        assert_eq!(dec, data);
    }

    #[test]
    fn ids_are_validated() {
        assert!(valid_id("18f2a-abcdef012345"));
        assert!(!valid_id("..\\..\\x"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }

    #[test]
    fn identical_files_get_separate_records_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        create_private_dir(&store).unwrap();
        let (a, b) = (dir.path().join("a.exe"), dir.path().join("b.exe"));
        std::fs::write(&a, b"MZ same bytes").unwrap();
        std::fs::write(&b, b"MZ same bytes").unwrap();
        let ea = quarantine_in(&store, &a, "suspicious", "t").unwrap();
        let eb = quarantine_in(&store, &b, "suspicious", "t").unwrap();
        assert_ne!(ea.id, eb.id);
        assert_eq!(ea.sha256, eb.sha256);
        assert!(!a.exists() && !b.exists());
        assert_eq!(list_in(&store).len(), 2);
        // Nothing readable is left behind: only scrambled data and records.
        for f in std::fs::read_dir(&store).unwrap().flatten() {
            let n = f.file_name().to_string_lossy().to_string();
            assert!(n.ends_with(".qdata") || n.ends_with(".json"), "{n}");
        }
        assert_eq!(restore_in(&store, &ea.id).unwrap(), a.display().to_string());
        assert_eq!(std::fs::read(&a).unwrap(), b"MZ same bytes");
        // Taken path: restored next to it.
        std::fs::write(&b, b"new").unwrap();
        let back = restore_in(&store, &eb.id).unwrap();
        assert!(back.ends_with("b (restored).exe"));
        assert!(list_in(&store).is_empty());
        delete_in(&store, &ea.id).unwrap_err();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_dirs_and_system_paths() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        create_private_dir(&store).unwrap();
        assert_eq!(std::fs::metadata(&store).unwrap().permissions().mode() & 0o777, 0o700);
        let f = dir.path().join("x.sh");
        std::fs::write(&f, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let l = dir.path().join("l.sh");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        assert!(quarantine_in(&store, &l, "manual", "").is_err());
        assert!(quarantine_in(&store, dir.path(), "manual", "").is_err());
        assert!(quarantine_in(&store, Path::new("/usr/bin/true"), "manual", "").is_err());
        assert!(quarantine_in(&store, Path::new("relative.sh"), "manual", "").is_err());
        assert!(f.exists() && l.exists());
        // Restored files come back without the run permission.
        let e = quarantine_in(&store, &f, "manual", "").unwrap();
        restore_in(&store, &e.id).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o111, 0);
    }
}
