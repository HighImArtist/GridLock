// ════════════════════════════════════════════════════════════
// DIRECT DOWNLOADS — installers that aren't in winget / the Store
// ════════════════════════════════════════════════════════════
// For a curated GitHub project, GridLock downloads the latest official release
// asset itself, marks it as coming from the internet (so SmartScreen still has
// its say), and runs it through the same verdict engine as the EXE Interceptor
// BEFORE anything is opened:
//   malicious              → deleted, never run
//   suspicious / caution   → the user sees the reasons and must confirm
//   clean                  → opened straight away
// The confirmation is bound to the file's SHA256, so the file can't be swapped
// between the verdict and the launch. .msi/.exe open their own installer UI;
// .zip is extracted to %LOCALAPPDATA%\Programs\<repo> and the folder opened.
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_BYTES: u64 = 300 * 1024 * 1024;

// catalog id → (downloaded file, sha256) awaiting the user's confirmation.
static PENDING: Lazy<Mutex<HashMap<String, (PathBuf, String)>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub(crate) fn valid_repo(owner: &str, repo: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !s.starts_with('.');
    ok(owner) && ok(repo)
}

/// Pick the release asset to install: Windows installers first, 64-bit first,
/// never ARM, source or symbol archives.
pub(crate) fn pick_asset(names: &[String]) -> Option<usize> {
    let score = |n: &str| -> Option<i32> {
        let l = n.to_ascii_lowercase();
        if ["arm64", "aarch64", "source", "src.", "-src", "symbols", "pdb", "debug", "linux", "macos", "darwin", ".sig", ".sha"]
            .iter()
            .any(|b| l.contains(b))
        {
            return None;
        }
        let ext = if l.ends_with(".msi") { 30 } else if l.ends_with(".exe") { 20 } else if l.ends_with(".zip") { 10 } else { return None };
        let arch = if ["x64", "amd64", "win64", "x86_64"].iter().any(|a| l.contains(a)) { 5 } else if l.contains("x86") || l.contains("win32") { -5 } else { 0 };
        Some(ext + arch)
    };
    names.iter().enumerate().filter_map(|(i, n)| score(n).map(|s| (s, i))).max_by_key(|(s, i)| (*s, -(*i as i64))).map(|(_, i)| i)
}

fn safe_file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    s.trim_start_matches('.').chars().take(120).collect()
}

fn download_dir() -> PathBuf {
    let d = std::env::temp_dir().join("GridLock").join("downloads");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn fetch_latest(owner: &str, repo: &str) -> Result<(String, String, u64), String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let json: serde_json::Value = ureq::get(&url)
        .set("User-Agent", "GridLock")
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(20))
        .call()
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?
        .into_json()
        .map_err(|e| e.to_string())?;
    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let names: Vec<String> = assets.iter().map(|a| a["name"].as_str().unwrap_or("").to_string()).collect();
    let i = pick_asset(&names).ok_or("The latest release has no Windows download")?;
    let a = &assets[i];
    let dl = a["browser_download_url"].as_str().unwrap_or("").to_string();
    // Only GitHub's own download hosts — a release can't redirect us elsewhere.
    if !dl.starts_with(&format!("https://github.com/{owner}/{repo}/releases/download/")) {
        return Err("Unexpected download location".into());
    }
    Ok((dl, names[i].clone(), a["size"].as_u64().unwrap_or(0)))
}

fn download(url: &str, dest: &Path) -> Result<(), String> {
    let resp = ureq::get(url)
        .set("User-Agent", "GridLock")
        .timeout(std::time::Duration::from_secs(600))
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let mut reader = resp.into_reader().take(MAX_BYTES + 1);
    let mut f = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Download failed: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_BYTES {
            drop(f);
            let _ = std::fs::remove_file(dest);
            return Err("Download is larger than expected — stopped".into());
        }
        f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    drop(f);
    // Mark-of-the-Web, exactly like a browser download.
    let mut ads = dest.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let _ = std::fs::write(&ads, format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={url}\r\n"));
    Ok(())
}

fn sha256_of(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(format!("{:x}", h.finalize()))
}

fn open(path: &Path, repo: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "msi" => {
            std::process::Command::new("msiexec.exe").arg("/i").arg(path).spawn().map_err(|e| e.to_string())?;
            Ok("Installer opened — follow its steps".into())
        }
        "exe" => {
            std::process::Command::new(path).spawn().map_err(|e| e.to_string())?;
            Ok("Installer opened — follow its steps".into())
        }
        "zip" => {
            let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).ok_or("No LOCALAPPDATA")?;
            let target = base.join("Programs").join(safe_file_name(repo));
            let (_, err, ok) = crate::util::ps_env(
                "Expand-Archive -LiteralPath $env:GL_SRC -DestinationPath $env:GL_DST -Force",
                &[("GL_SRC", &path.to_string_lossy()), ("GL_DST", &target.to_string_lossy())],
            );
            if !ok {
                return Err(format!("Couldn't extract: {}", err.lines().next().unwrap_or("")));
            }
            let _ = std::process::Command::new("explorer.exe").arg(&target).creation_flags(crate::util::NO_WINDOW).spawn();
            Ok(format!("Extracted to {} — follow the project's setup steps (opened the folder)", target.display()))
        }
        _ => Err("Unsupported download type".into()),
    }
}

/// Download + verdict + (maybe) open. `confirm_sha` is the hash the user agreed to.
pub fn install_github(id: &str, owner: &str, repo: &str, label: &str, confirm_sha: Option<String>) -> serde_json::Value {
    if !valid_repo(owner, repo) {
        return serde_json::json!({ "ok": false, "error": "Invalid project in catalog" });
    }
    // Second step: the user confirmed a non-clean verdict for this exact file.
    if let Some(sha) = confirm_sha {
        let Some((path, expected)) = PENDING.lock().unwrap().remove(id) else {
            return serde_json::json!({ "ok": false, "error": "Nothing waiting to install — try again" });
        };
        if sha != expected || sha256_of(&path).as_deref() != Some(expected.as_str()) {
            let _ = std::fs::remove_file(&path);
            return serde_json::json!({ "ok": false, "error": "The downloaded file changed after it was checked — deleted it" });
        }
        return match open(&path, repo) {
            Ok(msg) => serde_json::json!({ "ok": true, "msg": format!("{label}: {msg}") }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        };
    }

    let (url, asset, size) = match fetch_latest(owner, repo) {
        Ok(x) => x,
        Err(e) => return serde_json::json!({ "ok": false, "error": e }),
    };
    if size > MAX_BYTES {
        return serde_json::json!({ "ok": false, "error": "Download is unusually large — not fetched" });
    }
    let dest = download_dir().join(safe_file_name(&asset));
    if let Err(e) = download(&url, &dest) {
        return serde_json::json!({ "ok": false, "error": e });
    }
    let verdict = match crate::verdict::inspect(&dest, true, |p| crate::verdict::lock_deny_write(p, 3)) {
        Ok(v) => v,
        Err(e) => {
            // Usually Defender removing it on write.
            return serde_json::json!({ "ok": false, "error": format!("{label} couldn't be checked ({e}) — antivirus may have removed it") });
        }
    };
    use crate::verdict::Level;
    match verdict.level {
        Level::Malicious => {
            let _ = std::fs::remove_file(&dest);
            serde_json::json!({ "ok": false, "error": format!("{label} was flagged as malicious and deleted: {}", verdict.headline), "verdict": verdict })
        }
        Level::Clean => match open(&dest, repo) {
            Ok(msg) => serde_json::json!({ "ok": true, "msg": format!("{label}: {msg}"), "verdict": verdict }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        },
        _ => {
            PENDING.lock().unwrap().insert(id.to_string(), (dest, verdict.sha256.clone()));
            serde_json::json!({ "ok": false, "needs_confirm": true, "sha256": verdict.sha256.clone(), "verdict": verdict })
        }
    }
}

/// Open an official download page (fixed catalog literal) in the browser.
pub fn open_page(url: &str, label: &str) -> serde_json::Value {
    use std::os::windows::process::CommandExt;
    if !url.starts_with("https://") || url.chars().any(|c| c.is_whitespace() || c == '"' || c.is_control()) {
        return serde_json::json!({ "ok": false, "error": "Invalid page in catalog" });
    }
    let ok = std::process::Command::new("explorer.exe").arg(url).creation_flags(crate::util::NO_WINDOW).spawn().is_ok();
    serde_json::json!({
        "ok": ok,
        "msg": format!("Opened {label}'s official download page. The EXE Interceptor scans the file when it lands in Downloads."),
        "error": if ok { "" } else { "Couldn't open the browser" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn asset_choice_prefers_x64_installers() {
        let n = names(&["Source code.zip", "tool-arm64.msi", "tool-x86.exe", "tool-x64.exe", "tool.zip"]);
        assert_eq!(pick_asset(&n), Some(3));
        let n = names(&["Release_x64.zip", "Release_arm64.zip", "readme.txt"]);
        assert_eq!(pick_asset(&n), Some(0));
        assert_eq!(pick_asset(&names(&["notes.txt", "tool-linux.tar.gz"])), None);
    }

    #[test]
    fn repo_and_file_names_are_sanitised() {
        assert!(valid_repo("Maplespe", "ExplorerBlurMica"));
        assert!(!valid_repo("a/b", "c"));
        assert!(!valid_repo("..", "x"));
        assert_eq!(safe_file_name("..\\evil name.exe"), "_evil_name.exe");
    }
}
