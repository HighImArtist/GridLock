//! Updates over HTTPS from GitHub Releases (1.3.0).
//!
//! Every release carries `gridlock-update.json` (the version, and per system
//! the file name, size and SHA-256) and `gridlock-update.json.sig`, an
//! Ed25519 signature over that file. The release workflow signs it with a key
//! that only the workflow holds; the matching public key is built into
//! GridLock (`packaging/update-public-key.txt`). GridLock uses an update only
//! when the signature checks out, the version is newer than its own and the
//! downloaded file has exactly the size and SHA-256 the signed file names.
//! Everything is fetched over HTTPS from github.com.
//!
//! * Windows: the app downloads `GridLock-Setup-x86_64.exe`, keeps the file
//!   locked against changes while it checks and starts it (`/S /RELAUNCH`).
//!   Windows asks for admin rights; the Setup closes GridLock, installs over
//!   it and starts it again.
//! * Linux: the helper (root, through pkexec) is asked for one version
//!   number. It downloads and checks the release archive itself and puts the
//!   files where install.sh puts them.
//!
//! The check runs when GridLock starts and every six hours while it is open,
//! unless the user switched it off (`update.json` in the settings folder).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

pub const REPO: &str = "HighImArtist/GridLock";
const LATEST: &str = "https://github.com/HighImArtist/GridLock/releases/latest/download";
pub const MANIFEST: &str = "gridlock-update.json";
const PUBLIC_KEY_HEX: &str = include_str!("../../../packaging/update-public-key.txt");
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_ASSET: u64 = 256 * 1024 * 1024;

/// One downloadable file of a release.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Asset {
    pub name: String,
    pub sha256: String,
    pub size: u64,
}

/// The signed `gridlock-update.json`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Manifest {
    pub product: String,
    pub version: String,
    pub files: BTreeMap<String, Asset>,
}

/// The version of this build.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// `1.2.3` → (1, 2, 3). Digits only, exactly three parts.
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let part = |p: &str| (!p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<u32>().ok()).flatten();
    let mut it = s.split('.');
    let v = (part(it.next()?)?, part(it.next()?)?, part(it.next()?)?);
    it.next().is_none().then_some(v)
}

/// True when `candidate` is a higher version than `than`.
pub fn is_newer(candidate: &str, than: &str) -> bool {
    matches!((parse_version(candidate), parse_version(than)), (Some(a), Some(b)) if a > b)
}

/// The manifest entry for this system.
pub fn platform_key() -> &'static str {
    if cfg!(windows) { "windows-x86_64" } else { "linux-x86_64" }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn public_key() -> Vec<u8> {
    hex_decode(PUBLIC_KEY_HEX).unwrap_or_default()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A release file name: letters, digits, `.`, `_`, `-`; no path.
fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 100 && !n.starts_with('.') && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Check the signature (hex Ed25519) over the exact bytes, then read them.
pub fn verify_manifest(bytes: &[u8], sig_hex: &str) -> Result<Manifest, String> {
    verify_with(&public_key(), bytes, sig_hex)
}

fn verify_with(key: &[u8], bytes: &[u8], sig_hex: &str) -> Result<Manifest, String> {
    let sig = hex_decode(sig_hex).filter(|s| s.len() == 64).ok_or("the update's signature is malformed, so GridLock did not use it")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(bytes, &sig)
        .map_err(|_| "the update is not signed with GridLock's release key, so GridLock did not use it".to_string())?;
    let m: Manifest = serde_json::from_slice(bytes).map_err(|e| format!("the update file can't be read: {e}"))?;
    if m.product != "gridlock" {
        return Err("the update file is for another program".into());
    }
    if parse_version(&m.version).is_none() {
        return Err(format!("the update names an invalid version {:?}", m.version));
    }
    for (k, a) in &m.files {
        let ok = valid_name(&a.name) && gridlock_core::protocol::valid_sha256(&a.sha256) && a.size > 0 && a.size <= MAX_ASSET;
        if !ok {
            return Err(format!("the update's entry for {k} is invalid"));
        }
    }
    Ok(m)
}

// ── Network ─────────────────────────────────────────────────

fn get(url: &str, limit: u64, total: Duration) -> Result<Vec<u8>, String> {
    let file = url.rsplit('/').next().unwrap_or(url);
    let agent = crate::scan::vt::https_agent(total);
    let mut resp = agent.get(url).call().map_err(|e| format!("couldn't reach GitHub: {e}"))?;
    match resp.status().as_u16() {
        200 => {}
        404 => return Err(format!("the latest release has no {file} (releases before 1.3.0 can't update themselves)")),
        code => return Err(format!("GitHub answered {code} for {file}")),
    }
    resp.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| format!("the download of {file} stopped: {e}"))
}

/// One file of the release `tag`, at most `limit` bytes.
pub fn release_file(tag: &str, name: &str, limit: u64) -> Result<Vec<u8>, String> {
    if !valid_name(name) || !gridlock_core::protocol::valid_arg(tag) {
        return Err("invalid release file".into());
    }
    get(&format!("https://github.com/{REPO}/releases/download/{tag}/{name}"), limit, Duration::from_secs(30 * 60))
}

/// The newest release's signed manifest, checked.
pub fn fetch_latest() -> Result<Manifest, String> {
    let body = get(&format!("{LATEST}/{MANIFEST}"), MAX_MANIFEST, Duration::from_secs(60))?;
    let sig = get(&format!("{LATEST}/{MANIFEST}.sig"), 1024, Duration::from_secs(60))?;
    verify_manifest(&body, &String::from_utf8_lossy(&sig))
}

/// `{ ok, current, latest, available }` for the Updates page and the banner.
pub fn status(p: &crate::Platform) -> Value {
    if p.is_simulated() {
        return json!({ "ok": true, "current": current(), "latest": current(), "available": false, "simulated": true });
    }
    match fetch_latest() {
        Ok(m) => {
            let available = is_newer(&m.version, current()) && m.files.contains_key(platform_key());
            json!({ "ok": true, "current": current(), "latest": m.version, "available": available })
        }
        Err(e) => json!({ "ok": false, "current": current(), "error": e }),
    }
}

/// Fetch the manifest again, make sure `version` is still the newest and
/// newer than this build, download this system's file and check its size and
/// SHA-256 against the signed manifest. The file stays in memory.
pub fn download(version: &str) -> Result<(Asset, Vec<u8>), String> {
    let m = fetch_latest()?;
    if m.version != version {
        return Err(format!("the newest release is now {}, not {version}: check for updates again", m.version));
    }
    if !is_newer(&m.version, current()) {
        return Err(format!("GridLock {} is already this version or newer", current()));
    }
    let a = m.files.get(platform_key()).ok_or("this release has no download for this system")?.clone();
    let bytes = release_file(&format!("v{}", m.version), &a.name, a.size)?;
    if bytes.len() as u64 != a.size || sha256_hex(&bytes) != a.sha256 {
        return Err(format!("{} does not match the signed checksum, so GridLock did not use it", a.name));
    }
    Ok((a, bytes))
}

/// An action argument: a valid version newer than this build.
pub fn version_allowed(v: &str) -> Result<(), String> {
    if is_newer(v, current()) { Ok(()) } else { Err(format!("{v:?} is not a newer GridLock version")) }
}

// ── The automatic check (a per-user setting) ────────────────

fn settings_file() -> Option<std::path::PathBuf> {
    crate::user_config_dir().map(|d| d.join("update.json"))
}

/// Whether GridLock checks for updates by itself (on unless switched off).
pub fn auto_check() -> bool {
    settings_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["auto"].as_bool())
        .unwrap_or(true)
}

pub fn set_auto_check(on: bool) -> Result<(), String> {
    let f = settings_file().ok_or("no settings folder")?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, json!({ "auto": on }).to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
}

// ── Windows: download, lock, check, start the Setup ─────────

#[cfg(windows)]
pub fn install_windows(version: &str) -> gridlock_core::protocol::Response {
    match download(version) {
        Ok((asset, bytes)) => run_setup(&bytes, &asset.sha256, version),
        Err(e) => gridlock_core::protocol::Response::err(e),
    }
}

/// Save the Setup, lock it, check it against `sha256` through the locked
/// handle and start it. Only [`install_windows`] calls this with a download;
/// the live test calls it with a Setup built in the same run.
#[cfg(windows)]
pub fn run_setup(bytes: &[u8], sha256: &str, version: &str) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    use std::io::Read;
    if parse_version(version).is_none() {
        return Response::err("invalid version");
    }
    let Some(dir) = crate::user_data_dir().map(|d| d.join("updates")) else {
        return Response::err("no per-user data folder for the download");
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Response::err(format!("couldn't make the folder {}: {e}", dir.display()));
    }
    // Older downloads go.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_file()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let path = dir.join(format!("GridLock-Setup-{version}.exe"));
    let part = dir.join(format!("GridLock-Setup-{version}.exe.part"));
    if let Err(e) = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &path)) {
        let _ = std::fs::remove_file(&part);
        return Response::err(format!("couldn't save the Setup: {e}"));
    }
    // From here the file can't be changed or swapped until the Setup runs:
    // check what is on disk through the locked handle, not what was downloaded.
    let Some(file) = crate::scan::engine::lock_for_read(&path, 3) else {
        return Response::err("the downloaded Setup couldn't be locked for checking");
    };
    let mut on_disk = Vec::new();
    if (&file).read_to_end(&mut on_disk).is_err() || sha256_hex(&on_disk) != sha256 {
        return Response::err("the saved Setup does not match the signed checksum, so GridLock did not start it");
    }
    let started = start_setup(&path);
    drop(file);
    match started {
        Ok(()) => Response::ok(
            format!("Installing GridLock {version}. GridLock closes now and starts again when the update is in."),
            json!({ "quit_for_update": true }),
        ),
        Err(e) => Response::err(e),
    }
}

/// Start the Setup silently; it asks Windows for admin rights itself.
#[cfg(windows)]
fn start_setup(path: &std::path::Path) -> Result<(), String> {
    use ::windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use ::windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use ::windows::core::PCWSTR;
    let (file, verb, params) = (crate::windows::wide(path), crate::windows::wide("open"), crate::windows::wide("/S /RELAUNCH"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string outlives the call; hProcess is closed below.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
            "you answered No to Windows' question, so the update was not installed".into()
        } else {
            format!("the Setup couldn't be started: {e}")
        });
    }
    if !info.hProcess.is_invalid() {
        // SAFETY: a valid process handle because of SEE_MASK_NOCLOSEPROCESS.
        let _ = unsafe { CloseHandle(info.hProcess) };
    }
    Ok(())
}

// ── Linux: the helper downloads, checks and installs ────────

/// What the release archive holds and where install.sh puts it:
/// (file in the archive, destination, mode, required).
#[cfg(target_os = "linux")]
const LINUX_FILES: &[(&str, &str, u32, bool)] = &[
    ("gridlock", "/usr/bin/gridlock", 0o755, true),
    ("gridlock-helper", "/usr/libexec/gridlock/gridlock-helper", 0o755, true),
    ("io.github.highimartist.gridlock.policy", "/usr/share/polkit-1/actions/io.github.highimartist.gridlock.policy", 0o644, true),
    ("gridlock.desktop", "/usr/share/applications/gridlock.desktop", 0o644, true),
    ("LICENSE", "/usr/share/doc/gridlock/LICENSE", 0o644, false),
    ("THIRD-PARTY-NOTICES.txt", "/usr/share/doc/gridlock/THIRD-PARTY-NOTICES.txt", 0o644, false),
];

/// Runs in the helper (root). Takes only the version; fetches, checks and
/// installs everything itself.
#[cfg(target_os = "linux")]
pub fn install_linux(version: &str) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    if !crate::linux::io::is_root() {
        return Response::err("installing an update needs the helper (root)");
    }
    match install_linux_inner(version) {
        Ok(()) => Response::ok(
            format!("GridLock {version} is installed. Restart GridLock to use it."),
            json!({ "restart_for_update": true, "version": version }),
        ),
        Err(e) => Response::err(e),
    }
}

#[cfg(target_os = "linux")]
fn install_linux_inner(version: &str) -> Result<(), String> {
    let (asset, bytes) = download(version)?;
    install_linux_archive(&asset.name, &bytes)
}

/// Unpack a checked release archive in a root-only folder and put its files
/// in place. Only [`install_linux`] calls this with a download; the live test
/// calls it with an archive built in the same run.
#[cfg(target_os = "linux")]
pub fn install_linux_archive(name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    if !valid_name(name) {
        return Err("invalid archive name".into());
    }
    // A fresh root-only work folder; nothing in it comes from the caller.
    let base = Path::new("/var/lib/gridlock");
    if std::fs::symlink_metadata(base).is_ok_and(|m| !m.is_dir()) {
        return Err("/var/lib/gridlock is not a folder".into());
    }
    let work = base.join("update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("couldn't make {}: {e}", work.display()))?;
    std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let result = (|| {
        let archive = work.join(name);
        std::fs::write(&archive, bytes).map_err(|e| format!("couldn't save the download: {e}"))?;
        let tar = ["/usr/bin/tar", "/bin/tar"].into_iter().find(|t| Path::new(t).exists()).ok_or("tar is not installed")?;
        let (a, w) = (archive.to_string_lossy().into_owned(), work.to_string_lossy().into_owned());
        crate::linux::actions::tool_out(tar, &["--no-same-owner", "--no-same-permissions", "-xzf", &a, "-C", &w], false)
            .map_err(|e| format!("couldn't unpack the update: {e}"))?;
        let src = work.join("gridlock-linux-x86_64");
        for (name, _, _, required) in LINUX_FILES {
            let ok = std::fs::symlink_metadata(src.join(name)).is_ok_and(|m| m.is_file());
            if *required && !ok {
                return Err(format!("the update has no {name}"));
            }
        }
        for (name, dest, mode, _) in LINUX_FILES {
            let from = src.join(name);
            if !std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let dest = Path::new(dest);
            if let Some(dir) = dest.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
            }
            // Copy next to the target, then rename over it: a running
            // GridLock or helper keeps its old file until it exits.
            let tmp = dest.with_file_name(format!(".{name}.gridlock-update"));
            let _ = std::fs::remove_file(&tmp);
            std::fs::copy(&from, &tmp).map_err(|e| format!("couldn't write {}: {e}", tmp.display()))?;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(*mode)).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, dest).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("couldn't replace {}: {e}", dest.display())
            })?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.3.0"), Some((1, 3, 0)));
        for bad in ["", "1.3", "1.3.0.1", "1.3.x", "+1.3.0", "1.-3.0", " 1.3.0", "v1.3.0", "1..0", "1234567.0.0"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
        assert!(is_newer("1.3.1", "1.3.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(!is_newer("1.3.0", "1.3.0"));
        assert!(!is_newer("1.2.9", "1.3.0"));
        assert!(!is_newer("junk", "1.0.0"));
        assert!(version_allowed("999.0.0").is_ok());
        assert!(version_allowed(current()).is_err());
        assert!(version_allowed("0.0.1").is_err());
        assert!(version_allowed("9.9.9 --x").is_err());
    }

    #[test]
    fn the_built_in_key_is_32_bytes() {
        assert_eq!(public_key().len(), 32);
    }

    /// A key pair made for this test only (never the release key).
    fn test_key() -> (ring::signature::Ed25519KeyPair, Vec<u8>) {
        use ring::signature::KeyPair;
        let seed = [7u8; 32];
        let kp = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
        let pk = kp.public_key().as_ref().to_vec();
        (kp, pk)
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn manifest(version: &str, name: &str) -> Vec<u8> {
        json!({
            "product": "gridlock",
            "version": version,
            "files": { "linux-x86_64": { "name": name, "sha256": "ab".repeat(32), "size": 1234 } }
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn signature_must_match_the_exact_bytes() {
        let (kp, pk) = test_key();
        let body = manifest("9.0.0", "gridlock-linux-x86_64.tar.gz");
        let sig = hex(kp.sign(&body).as_ref());
        let m = verify_with(&pk, &body, &sig).unwrap();
        assert_eq!(m.version, "9.0.0");
        assert_eq!(m.files["linux-x86_64"].size, 1234);
        // Trailing whitespace in the .sig file is fine.
        assert!(verify_with(&pk, &body, &format!("{sig}\n")).is_ok());
        // One changed byte, a different key, a cut or garbled signature: refused.
        let mut changed = body.clone();
        changed[20] ^= 1;
        assert!(verify_with(&pk, &changed, &sig).is_err());
        assert!(verify_with(&public_key(), &body, &sig).is_err());
        assert!(verify_with(&pk, &body, &sig[..100]).is_err());
        assert!(verify_with(&pk, &body, &"zz".repeat(64)).is_err());
        assert!(verify_with(&pk, &body, "").is_err());
    }

    #[test]
    fn a_signed_manifest_with_bad_fields_is_still_refused() {
        let (kp, pk) = test_key();
        for body in [
            manifest("9.0", "gridlock-linux-x86_64.tar.gz"),
            manifest("9.0.0", "../evil.tar.gz"),
            manifest("9.0.0", "a/b.tar.gz"),
            manifest("9.0.0", ".hidden"),
            json!({ "product": "other", "version": "9.0.0", "files": {} }).to_string().into_bytes(),
            json!({ "product": "gridlock", "version": "9.0.0", "files": { "x": { "name": "a", "sha256": "nothex", "size": 1 } } })
                .to_string()
                .into_bytes(),
            json!({ "product": "gridlock", "version": "9.0.0", "files": { "x": { "name": "a", "sha256": "ab".repeat(32), "size": 0 } } })
                .to_string()
                .into_bytes(),
        ] {
            let sig = hex(kp.sign(&body).as_ref());
            assert!(verify_with(&pk, &body, &sig).is_err(), "{}", String::from_utf8_lossy(&body));
        }
    }

    /// `GRIDLOCK_SIGNED=<folder>`: a gridlock-update.json that
    /// packaging/sign-update.sh signed (the release workflow's command)
    /// checks out with the key built into GridLock.
    #[test]
    #[ignore]
    fn a_file_signed_by_the_release_script_checks_out() {
        let Some(dir) = std::env::var_os("GRIDLOCK_SIGNED").map(std::path::PathBuf::from) else { return };
        let body = std::fs::read(dir.join(MANIFEST)).unwrap();
        let sig = std::fs::read_to_string(dir.join(format!("{MANIFEST}.sig"))).unwrap();
        let m = verify_manifest(&body, &sig).unwrap();
        assert!(m.files.contains_key("windows-x86_64") && m.files.contains_key("linux-x86_64"));
        let mut changed = body.clone();
        changed[5] ^= 1;
        assert!(verify_manifest(&changed, &sig).is_err());
        println!("signed manifest for {} checks out", m.version);
    }

    #[test]
    fn hex_and_hash() {
        assert_eq!(hex_decode("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(hex_decode("0"), None);
        assert_eq!(hex_decode("zz"), None);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn simulated_status_makes_no_request() {
        let t = tempfile::tempdir().unwrap();
        let p = crate::Platform::simulated(t.path().to_path_buf());
        let v = status(&p);
        assert_eq!(v["available"], false);
        assert_eq!(v["simulated"], true);
    }
}
