// ════════════════════════════════════════════════════════════
// QUARANTINE — move a dangerous file somewhere it can't run, restorably
// ════════════════════════════════════════════════════════════
// The file's bytes are XOR-scrambled into `<id>.qdata` (so it can't be
// double-clicked, and antivirus won't keep re-flagging the stored copy) next to
// a `<id>.json` sidecar with where it came from and why. Restore writes it back
// (renaming if the original path is taken) and re-attaches the internet
// Mark-of-the-Web, so Windows SmartScreen still checks it on first run.
//
// Store location follows the process's rights so a restore can never write
// with more privilege than whoever planted the sidecar:
//   elevated      → %ProgramData%\GridLock\Quarantine (SYSTEM + Administrators only)
//   not elevated  → %LOCALAPPDATA%\GridLock\Quarantine
use serde::{Deserialize, Serialize};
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
    #[serde(default)]
    pub zone_identifier: Option<String>,
}

pub fn store_dir() -> PathBuf {
    let dir = if crate::regcore::is_elevated() {
        crate::restore::data_dir().join("Quarantine")
    } else {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        base.join("GridLock").join("Quarantine")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn scramble(buf: &mut [u8], offset: u64) {
    for (i, b) in buf.iter_mut().enumerate() {
        *b ^= KEY[((offset + i as u64) % KEY.len() as u64) as usize];
    }
}

fn copy_scrambled(src: &mut impl Read, dst: &mut impl Write) -> std::io::Result<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut off = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok(off);
        }
        scramble(&mut buf[..n], off);
        dst.write_all(&buf[..n])?;
        off += n as u64;
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Refuse anything a mistaken or malicious request could use to remove a
/// system file: protected Windows/program folders, links, non-files.
fn refuse_path(path: &Path) -> Option<&'static str> {
    use std::os::windows::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(path) else { return Some("File not found") };
    if m.file_attributes() & 0x400 != 0 || !m.is_file() {
        return Some("Links and folders can't be quarantined");
    }
    let lc = path.to_string_lossy().to_ascii_lowercase();
    let protected = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .map(|p| p.to_ascii_lowercase().trim_end_matches('\\').to_string() + "\\");
    for p in protected {
        if lc.starts_with(&p) {
            return Some("Files inside Windows or Program Files can't be quarantined from here — use Windows Security");
        }
    }
    None
}

static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A collision-resistant id (nanosecond time, process id, in-process sequence,
/// hash prefix) whose `.qdata` file this call has created exclusively.
fn reserve_entry(dir: &Path, sha256: &str) -> Result<(String, PathBuf, std::fs::File), String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let pid = std::process::id();
    let hash: String = sha256.chars().filter(|c| c.is_ascii_hexdigit()).take(12).collect();
    let hash = if hash.is_empty() { "0".to_string() } else { hash.to_ascii_lowercase() };
    for _ in 0..32 {
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("{nanos:x}-{pid:x}-{seq:x}-{hash}");
        let data_path = dir.join(format!("{id}.qdata"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&data_path) {
            Ok(f) => return Ok((id, data_path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Can't write quarantine: {e}")),
        }
    }
    Err("Couldn't reserve a unique quarantine id".into())
}

/// Quarantine `path`. Returns the new entry.
pub fn quarantine(path: &Path, sha256: &str, level: &str, reason: &str) -> Result<Entry, String> {
    if let Some(why) = refuse_path(path) {
        return Err(why.into());
    }
    let dir = store_dir();
    // Reserve a unique id: create_new on the payload file means two quarantines
    // in the same instant (even of identical files) can never share — or
    // overwrite — each other's record, and cleanup below only ever removes the
    // files THIS call created.
    let (id, data_path, mut dst) = reserve_entry(&dir, sha256)?;
    let meta_path = dir.join(format!("{id}.json"));

    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let zone_identifier = std::fs::read_to_string(&ads).ok().filter(|s| s.len() < 4096);

    let size = {
        let mut src = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                drop(dst);
                let _ = std::fs::remove_file(&data_path);
                return Err(format!("Can't read the file: {e}"));
            }
        };
        let copied = copy_scrambled(&mut src, &mut dst);
        drop(dst);
        copied.map_err(|e| {
            let _ = std::fs::remove_file(&data_path);
            format!("Copy failed: {e}")
        })?
    };
    let entry = Entry {
        id: id.clone(),
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        original_path: path.display().to_string(),
        sha256: sha256.to_string(),
        size,
        level: level.to_string(),
        reason: reason.chars().take(600).collect(),
        when: now(),
        zone_identifier,
    };
    let json = serde_json::to_vec_pretty(&entry).map_err(|e| e.to_string())?;
    // create_new: never replace an existing record.
    let wrote = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&meta_path)
        .and_then(|mut f| f.write_all(&json));
    if let Err(e) = wrote {
        // Only remove the record if this call created it (AlreadyExists ⇒ not ours).
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&meta_path);
        }
        let _ = std::fs::remove_file(&data_path);
        return Err(format!("Can't write quarantine record: {e}"));
    }
    if let Err(e) = std::fs::remove_file(path) {
        let _ = std::fs::remove_file(&data_path);
        let _ = std::fs::remove_file(&meta_path);
        return Err(format!("Couldn't remove the original (is it open or running?): {e}"));
    }
    Ok(entry)
}

pub fn list() -> Vec<Entry> {
    let mut v: Vec<Entry> = std::fs::read_dir(store_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<Entry>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|e| valid_id(&e.id))
        .collect();
    v.sort_by(|a, b| b.when.cmp(&a.when));
    v
}

fn load(id: &str) -> Result<Entry, String> {
    if !valid_id(id) {
        return Err("Invalid quarantine id".into());
    }
    let raw = std::fs::read(store_dir().join(format!("{id}.json"))).map_err(|_| "Not found in quarantine".to_string())?;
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

pub fn restore(id: &str) -> Result<String, String> {
    let e = load(id)?;
    let original = PathBuf::from(&e.original_path);
    if !original.is_absolute() {
        return Err("Quarantine record is damaged".into());
    }
    if let Some(parent) = original.parent() {
        std::fs::create_dir_all(parent).map_err(|x| format!("Can't recreate the folder: {x}"))?;
    }
    let target = free_target(&original);
    let dir = store_dir();
    let mut src = std::fs::File::open(dir.join(format!("{id}.qdata"))).map_err(|x| x.to_string())?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|x| x.to_string())?;
    copy_scrambled(&mut src, &mut dst).map_err(|x| x.to_string())?;
    drop(dst);
    // Keep the download warning on it: SmartScreen still gets a say on first run.
    let mut ads = target.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let zi = e.zone_identifier.clone().unwrap_or_else(|| "[ZoneTransfer]\r\nZoneId=3\r\n".into());
    let _ = std::fs::write(&ads, zi);
    let _ = std::fs::remove_file(dir.join(format!("{id}.qdata")));
    let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    Ok(target.display().to_string())
}

pub fn delete(id: &str) -> Result<(), String> {
    load(id)?;
    let dir = store_dir();
    std::fs::remove_file(dir.join(format!("{id}.qdata"))).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    Ok(())
}

// ── Commands ─────────────────────────────────────────────────
#[tauri::command(async)]
pub fn quarantine_list() -> serde_json::Value {
    serde_json::json!({ "ok": true, "items": list(), "dir": store_dir().display().to_string() })
}

/// Quarantine a file the user chose from a verdict. Re-hashes it so the record
/// matches what was actually removed.
#[tauri::command(async)]
pub fn quarantine_file(path: String, level: String, reason: String) -> serde_json::Value {
    let p = PathBuf::from(&path);
    let sha = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        match std::fs::File::open(&p) {
            Ok(mut f) => {
                let _ = std::io::copy(&mut f, &mut h);
                format!("{:x}", h.finalize())
            }
            Err(e) => return serde_json::json!({ "ok": false, "error": e.to_string() }),
        }
    };
    let level = if ["malicious", "suspicious", "caution", "clean"].contains(&level.as_str()) { level } else { "manual".into() };
    match quarantine(&p, &sha, &level, &reason) {
        Ok(e) => serde_json::json!({ "ok": true, "entry": e }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[tauri::command(async)]
pub fn quarantine_restore(id: String) -> serde_json::Value {
    match restore(&id) {
        Ok(p) => serde_json::json!({ "ok": true, "path": p }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    }
}

#[tauri::command(async)]
pub fn quarantine_delete(id: String) -> serde_json::Value {
    match delete(&id) {
        Ok(()) => serde_json::json!({ "ok": true }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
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
        assert!(!valid_id(""));
    }

    #[test]
    fn identical_files_in_the_same_instant_get_separate_records() {
        let dir = std::env::temp_dir().join(format!("gl-q-dup-{}", now()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.exe"), dir.join("b.exe"));
        std::fs::write(&a, b"MZ same bytes").unwrap();
        std::fs::write(&b, b"MZ same bytes").unwrap();
        let ea = quarantine(&a, "0123456789abcdef", "suspicious", "t").unwrap();
        let eb = quarantine(&b, "0123456789abcdef", "suspicious", "t").unwrap();
        assert_ne!(ea.id, eb.id);
        assert!(valid_id(&ea.id) && valid_id(&eb.id));
        assert_eq!(restore(&ea.id).unwrap(), a.display().to_string());
        assert_eq!(restore(&eb.id).unwrap(), b.display().to_string());
        assert!(a.exists() && b.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quarantine_and_restore_round_trip() {
        let dir = std::env::temp_dir().join(format!("gl-q-test-{}", now()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("sample.exe");
        std::fs::write(&f, b"MZ not really a program").unwrap();
        let e = quarantine(&f, "0123456789abcdef", "suspicious", "test").unwrap();
        assert!(!f.exists());
        let back = restore(&e.id).unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), b"MZ not really a program");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
