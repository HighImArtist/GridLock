//! Download safety: the layered file verdict, VirusTotal reputation
//! (bring-your-own-key, kept in the OS credential store), the quarantine and
//! the EXE Interceptor. Everything here runs as the signed-in user; nothing
//! needs or asks for administrator rights.

pub mod engine;
pub mod interceptor;
pub mod keyring;
pub mod quarantine;
pub mod verdict;
pub mod vt;

use crate::Platform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use verdict::{Engine, Facts, Verdict};

/// Full pipeline for one file: locked open → hash and structure → signature
/// and origin from the same handle → (handle released) → engine, publisher
/// checksum, reputation → verdict. `expected` is a SHA-256 the user pasted.
pub fn inspect(
    p: &Platform,
    path: &Path,
    in_downloads: bool,
    expected: Option<&str>,
    attempts: u32,
    allow_slow: bool,
) -> Result<Verdict, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string());
    let ext = verdict::ext_of(&name);
    let mut file = engine::lock_for_read(path, attempts).ok_or_else(|| {
        if !path.exists() {
            "File not found".to_string()
        } else if !path.is_file() {
            "Not a regular file (folders and links aren't scanned)".to_string()
        } else {
            "File is in use by another program".to_string()
        }
    })?;
    let bytes = verdict::read_locked(&mut file, &ext);
    let id = engine::identity(path, &file, &bytes.head, &ext);
    let motw = engine::read_origin(path, &file);
    // Release before the slow steps so a browser's final rename isn't refused.
    drop(file);
    let defender = engine::av_inspect(path, allow_slow);
    let amsi = match &bytes.script {
        Some(text) if !text.trim().is_empty() => engine::script_scan(text, &path.to_string_lossy()),
        _ => Engine::Skipped,
    };
    let checksum = verdict::check_sum(path, &bytes.sha256, expected);
    let vt = vt::lookup(p, &bytes.sha256);
    Ok(verdict::assess(Facts {
        path: path.display().to_string(),
        name,
        bytes,
        sig: id.sig,
        signer: id.signer,
        company: id.company,
        engine_name: engine::ENGINE_NAME,
        defender,
        amsi,
        checksum,
        motw,
        in_downloads,
        vt,
        whitelisted: false,
    }))
}

/// Manual "scan a file" (Security → EXE Interceptor).
pub fn scan_file(p: &Platform, path: &str, expected: Option<&str>) -> Value {
    let path = PathBuf::from(path.trim().trim_matches('"'));
    if !path.is_absolute() {
        return json!({ "ok": false, "error": "Enter the full path of the file" });
    }
    if let Some(e) = expected.map(str::trim).filter(|e| !e.is_empty())
        && verdict::parse_sha256(e).is_none()
    {
        return json!({ "ok": false, "error": "The checksum must be a SHA-256 (64 hex characters)" });
    }
    let in_downloads = interceptor::watch_dirs(p).iter().any(|d| path.starts_with(d));
    match inspect(p, &path, in_downloads, expected, 3, true) {
        Ok(v) => serde_json::to_value(v).unwrap_or_else(|e| json!({ "ok": false, "error": e.to_string() })),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

/// The newest files in the download folders that the interceptor would
/// check, for one-click manual scans.
pub fn recent_downloads(p: &Platform) -> Value {
    let mut files: Vec<(std::time::SystemTime, PathBuf, u64)> = Vec::new();
    for d in interceptor::watch_dirs(p) {
        interceptor::walk(&d, 2, &mut |path, m| {
            if interceptor::watched(path, true) {
                files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), path.to_path_buf(), m.len()));
            }
        });
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.truncate(12);
    let items: Vec<Value> = files
        .iter()
        .map(|(t, path, size)| {
            json!({
                "path": path.display().to_string(),
                "name": path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                "size": size,
                "age_s": t.elapsed().map(|d| d.as_secs()).unwrap_or(0),
            })
        })
        .collect();
    json!({ "ok": true, "items": items })
}
