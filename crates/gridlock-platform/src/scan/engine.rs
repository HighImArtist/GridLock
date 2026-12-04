//! The OS half of the verdict: antivirus engine, file origin, signature and a
//! locked open. Windows code is the legacy implementation (Defender MpCmdRun,
//! AMSI, WinVerifyTrust, Mark-of-the-Web); Linux uses ClamAV when installed,
//! the XDG origin attributes and a no-follow open.

use super::verdict::*;
use std::path::Path;

/// Name of the antivirus engine the verdict reports.
#[cfg(windows)]
pub const ENGINE_NAME: &str = "Microsoft Defender";
#[cfg(not(windows))]
pub const ENGINE_NAME: &str = "ClamAV";

/// Who vouches for the file: signature verdict, signer subject and the
/// publisher name the file claims (VERSIONINFO, Windows only).
pub struct Identity {
    pub sig: SigVerdict,
    pub signer: String,
    pub company: String,
}

#[cfg(windows)]
pub use win::{amsi_scan as script_scan, defender_remediate as av_remediate, lock_deny_write as lock_for_read};

/// Engine verdict, report-only. `allow_slow` lets a manual scan start a
/// stand-alone engine (ClamAV without its daemon loads for ~20 s).
#[cfg(windows)]
pub fn av_inspect(path: &Path, _allow_slow: bool) -> Engine {
    win::defender_inspect(path)
}

#[cfg(windows)]
pub fn read_origin(path: &Path, _file: &std::fs::File) -> Option<Motw> {
    win::read_motw(path)
}

/// Native Authenticode on the locked handle; PowerShell resolves catalog
/// signatures and the claimed publisher for anything that can run.
#[cfg(windows)]
pub fn identity(path: &Path, file: &std::fs::File, head: &[u8], ext: &str) -> Identity {
    let native = win::verify_authenticode(path, file);
    let executable_like =
        head.starts_with(b"MZ") || matches!(kind_of(ext), Kind::Program | Kind::Installer) || ext == "ps1" || ext == "psm1";
    if !executable_like {
        return Identity { sig: native, signer: String::new(), company: String::new() };
    }
    let ps = win::ps_signature(path);
    let ps_valid = ps.status.eq_ignore_ascii_case("valid");
    let sig = match native {
        SigVerdict::Unsigned | SigVerdict::NotSignable if ps_valid => SigVerdict::Valid, // catalog-signed
        other => other,
    };
    let signer = if sig == SigVerdict::Valid { ps.subject } else { String::new() };
    let _ = ps.product;
    Identity { sig, signer, company: ps.company }
}

#[cfg(windows)]
mod win {
    use super::super::verdict::*;
    use std::io::Read;
    use std::path::Path;

    pub fn read_motw(path: &Path) -> Option<Motw> {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        let mut f = std::fs::File::open(&ads).ok()?;
        let mut buf = Vec::new();
        f.by_ref().take(16 * 1024).read_to_end(&mut buf).ok()?;
        parse_zone_identifier(&decode_text(&buf))
    }

    // Native Authenticode validation via WinVerifyTrust on the locked handle.
    // WTD_UI_NONE + no online revocation fetch: fast and offline-safe.
    pub fn verify_authenticode(path: &Path, file: &std::fs::File) -> SigVerdict {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::{
            CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOKED, CERT_E_UNTRUSTEDROOT, HANDLE, HWND, TRUST_E_BAD_DIGEST,
            TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN,
            TRUST_E_SUBJECT_NOT_TRUSTED,
        };
        use windows::Win32::Security::WinTrust::{
            WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
            WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WinVerifyTrust,
        };
        use windows::core::PCWSTR;

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let file_info = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide.as_ptr()),
            // The locked handle — WinVerifyTrust reads the same bytes we hashed.
            hFile: HANDLE(file.as_raw_handle()),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &file_info as *const _ as *mut _ },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            ..Default::default()
        };
        let hwnd = HWND(std::ptr::null_mut());
        let status = unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };
        // Always release the provider's verification state.
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };

        let hr = windows::core::HRESULT(status);
        if hr.is_ok() {
            SigVerdict::Valid
        } else if hr == TRUST_E_NOSIGNATURE {
            SigVerdict::Unsigned
        } else if hr == TRUST_E_SUBJECT_FORM_UNKNOWN || hr == TRUST_E_PROVIDER_UNKNOWN {
            SigVerdict::NotSignable
        } else if hr == TRUST_E_BAD_DIGEST {
            SigVerdict::Tampered
        } else if hr == TRUST_E_EXPLICIT_DISTRUST || hr == CERT_E_REVOKED {
            SigVerdict::Revoked
        } else if hr == CERT_E_UNTRUSTEDROOT || hr == CERT_E_CHAINING {
            SigVerdict::Untrusted("self-signed or untrusted certificate chain")
        } else if hr == CERT_E_EXPIRED {
            SigVerdict::Untrusted("expired certificate")
        } else if hr == TRUST_E_SUBJECT_NOT_TRUSTED {
            SigVerdict::Untrusted("publisher not trusted")
        } else {
            SigVerdict::Failed(format!("0x{:08X}", status as u32))
        }
    }

    /// Signer subject + VERSIONINFO via one hidden PowerShell. Also resolves
    /// catalog-signed files (system binaries) that WinVerifyTrust-on-file reports
    /// as unsigned. The path only reaches the script as $env:GL_PATH.
    pub struct PsSig {
        pub status: String,
        pub subject: String,
        pub company: String,
        pub product: String,
    }

    pub fn ps_signature(path: &Path) -> PsSig {
        let p = path.to_string_lossy();
        let (out, _, _) = crate::windows::compat::ps_env(
            "$p = $env:GL_PATH; $s = Get-AuthenticodeSignature -LiteralPath $p; \
             $v = (Get-Item -LiteralPath $p -ErrorAction SilentlyContinue).VersionInfo; \
             \"$($s.Status)\"; \"$($s.SignerCertificate.Subject)\"; \"$($v.CompanyName)\"; \"$($v.ProductName)\"",
            &[("GL_PATH", p.as_ref())],
        );
        let mut l = out.lines().map(|s| s.trim().to_string());
        PsSig {
            status: l.next().unwrap_or_default(),
            subject: l.next().unwrap_or_default(),
            company: l.next().unwrap_or_default(),
            product: l.next().unwrap_or_default(),
        }
    }

    // ── Antivirus engines ────────────────────────────────────────
    pub fn mpcmdrun_exe() -> Option<std::path::PathBuf> {
        // Prefer the newest Platform build (the one the live engine actually uses).
        let platform = crate::windows::compat::program_data().join("Microsoft\\Windows Defender\\Platform");
        if let Ok(rd) = std::fs::read_dir(platform) {
            let mut dirs: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort(); // version-named folders; lexicographic ≈ version order
            for dir in dirs.iter().rev() {
                let exe = dir.join("MpCmdRun.exe");
                if exe.exists() {
                    return Some(exe);
                }
            }
        }
        let legacy = Path::new("C:\\Program Files\\Windows Defender\\MpCmdRun.exe");
        legacy.exists().then(|| legacy.to_path_buf())
    }

    fn run_mpcmdrun(path: &Path, remediate: bool) -> Result<(i32, String), String> {
        let exe = mpcmdrun_exe().ok_or("Microsoft Defender's scanner (MpCmdRun) was not found")?;
        let mut c = crate::windows::clean_command(exe);
        c.args(["-Scan", "-ScanType", "3", "-File"]).arg(path);
        if !remediate {
            // Report-only: Defender lists detections and also opens archives, but
            // leaves the file for GridLock to quarantine (or the user to decide).
            c.arg("-DisableRemediation");
        }
        let out = c.output().map_err(|e| e.to_string())?;
        Ok((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
    }

    /// Defender engine verdict for one file without letting Defender act on it.
    pub fn defender_inspect(path: &Path) -> Engine {
        match run_mpcmdrun(path, false) {
            Ok((0, _)) => Engine::Clean,
            Ok((2, out)) => {
                let mut threats = parse_mpcmdrun_threats(&out);
                if threats.is_empty() {
                    threats.push("threat detected".into());
                }
                Engine::Detected { threats }
            }
            Ok((code, out)) => {
                let first = out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
                Engine::Unavailable {
                    error: format!("Defender returned code {code}{}", if first.is_empty() { String::new() } else { format!(" — {first}") }),
                }
            }
            Err(e) => Engine::Unavailable { error: e },
        }
    }

    /// Let Defender remove a file it detected (into Defender's own quarantine,
    /// restorable from Windows Security → Protection history). True if it's gone.
    pub fn defender_remediate(path: &Path) -> bool {
        let _ = run_mpcmdrun(path, true);
        !path.exists()
    }

    /// AMSI scan of script text — the same interface PowerShell and the Windows
    /// Script Host use, answered by the registered antivirus (Defender by default).
    pub fn amsi_scan(text: &str, content_name: &str) -> Engine {
        use windows::Win32::System::Antimalware::{AmsiCloseSession, AmsiInitialize, AmsiOpenSession, AmsiScanString, AmsiUninitialize};
        use windows::core::PCWSTR;
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().filter(|&u| u != 0).chain(std::iter::once(0)).collect() };
        let app = wide("GridLock");
        let body = wide(text);
        let name = wide(content_name);
        unsafe {
            let ctx = match AmsiInitialize(PCWSTR(app.as_ptr())) {
                Ok(c) => c,
                Err(e) => return Engine::Unavailable { error: format!("AMSI unavailable ({})", e.message()) },
            };
            let session = AmsiOpenSession(ctx).ok();
            let res = AmsiScanString(ctx, PCWSTR(body.as_ptr()), PCWSTR(name.as_ptr()), session);
            if let Some(s) = session {
                AmsiCloseSession(ctx, s);
            }
            AmsiUninitialize(ctx);
            match res {
                // AMSI_RESULT_DETECTED = 32768; anything at or above is malware.
                Ok(r) if r.0 >= 32768 => Engine::Detected { threats: vec!["Script content flagged by the antivirus (AMSI)".into()] },
                Ok(_) => Engine::Clean,
                Err(e) => Engine::Unavailable { error: format!("AMSI scan failed ({})", e.message()) },
            }
        }
    }

    /// Open for reading while denying writers (TOCTOU guard), retrying while a
    /// browser still holds its own write handle. Refuses reparse points so a
    /// planted symlink can't redirect the analysis (or a later quarantine).
    pub fn lock_deny_write(path: &Path, attempts: u32) -> Option<std::fs::File> {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        for i in 0..attempts.max(1) {
            if let Ok(m) = std::fs::symlink_metadata(path)
                && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !m.is_file())
            {
                return None;
            }
            match std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path) {
                Ok(f) => return Some(f),
                Err(_) => {
                    if !path.exists() || i + 1 == attempts {
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1000));
                }
            }
        }
        None
    }
}

// ── Linux ────────────────────────────────────────────────────

/// Open without following links and only if it's a regular file. Linux has no
/// share-mode lock, so the hash is taken from this one descriptor and the
/// quarantine re-hashes what it actually moves.
#[cfg(not(windows))]
pub fn lock_for_read(path: &Path, _attempts: u32) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    f.metadata().ok()?.is_file().then_some(f)
}

/// The download origin browsers (Chromium) and KDE's KIO record as extended
/// attributes. Read from the open descriptor, not the path.
#[cfg(not(windows))]
pub fn read_origin(_path: &Path, file: &std::fs::File) -> Option<Motw> {
    let host_url = xattr(file, c"user.xdg.origin.url");
    let referrer_url = xattr(file, c"user.xdg.referrer.url");
    (host_url.is_some() || referrer_url.is_some()).then_some(Motw { zone: 3, host_url, referrer_url })
}

#[cfg(not(windows))]
fn xattr(file: &std::fs::File, name: &std::ffi::CStr) -> Option<String> {
    use std::os::fd::AsRawFd;
    let mut buf = vec![0u8; 2048];
    // SAFETY: the descriptor is open for the call's duration and the buffer
    // length passed is the buffer's real length.
    let n = unsafe { libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    let s: String = String::from_utf8_lossy(&buf).chars().filter(|c| !c.is_control()).take(512).collect();
    (!s.trim().is_empty()).then_some(s)
}

/// Linux has no Authenticode. Windows programs (for Wine) and native
/// programs are "unchecked": only a publisher checksum or reputation vouches.
#[cfg(not(windows))]
pub fn identity(_path: &Path, _file: &std::fs::File, head: &[u8], ext: &str) -> Identity {
    let runs = head.starts_with(b"MZ") || head.starts_with(b"\x7fELF") || matches!(kind_of(ext), Kind::Program | Kind::Installer);
    Identity { sig: if runs { SigVerdict::Unchecked } else { SigVerdict::NotSignable }, signer: String::new(), company: String::new() }
}

#[cfg(not(windows))]
fn clam_bin(name: &str) -> Option<std::path::PathBuf> {
    ["/usr/bin", "/usr/local/bin", "/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

/// "path: Eicar-Signature FOUND" lines → threat names.
pub fn parse_clam_threats(stdout: &str) -> Vec<String> {
    let mut v: Vec<String> = stdout
        .lines()
        .filter_map(|l| l.trim_end().strip_suffix(" FOUND"))
        .filter_map(|l| l.rsplit_once(": ").map(|(_, t)| t.trim().to_string()))
        .filter(|t| !t.is_empty())
        .collect();
    v.dedup();
    v
}

/// ClamAV, report-only: the daemon client first (fast, shares the loaded
/// signatures), the stand-alone scanner only for manual scans.
#[cfg(not(windows))]
pub fn av_inspect(path: &Path, allow_slow: bool) -> Engine {
    if !path.is_absolute() {
        return Engine::Unavailable { error: "path must be absolute".into() };
    }
    let run = |exe: std::path::PathBuf, args: &[&str]| -> Option<(i32, String)> {
        let out = std::process::Command::new(exe).args(args).arg(path).stdin(std::process::Stdio::null()).output().ok()?;
        Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
    };
    let judge = |code: i32, out: &str| match code {
        0 => Some(Engine::Clean),
        1 => {
            let mut threats = parse_clam_threats(out);
            if threats.is_empty() {
                threats.push("threat detected".into());
            }
            Some(Engine::Detected { threats })
        }
        _ => None,
    };
    let daemon = clam_bin("clamdscan");
    if let Some(exe) = daemon.clone()
        && let Some((code, out)) = run(exe, &["--no-summary", "--fdpass"])
        && let Some(e) = judge(code, &out)
    {
        return e;
    }
    match clam_bin("clamscan") {
        Some(exe) if allow_slow => match run(exe, &["--no-summary", "--stdout"]) {
            Some((code, out)) => judge(code, &out).unwrap_or_else(|| Engine::Unavailable {
                error: format!("ClamAV returned code {code}{}", out.lines().next().map(|l| format!(" — {l}")).unwrap_or_default()),
            }),
            None => Engine::Unavailable { error: "ClamAV could not be started".into() },
        },
        Some(_) => Engine::Unavailable { error: "the ClamAV daemon (clamd) isn't running; the manual scan uses the slower scanner".into() },
        None if daemon.is_some() => Engine::Unavailable { error: "the ClamAV daemon (clamd) isn't running".into() },
        None => Engine::Unavailable { error: "no antivirus engine installed (ClamAV: packages clamav and clamav-daemon)".into() },
    }
}

/// ClamAV, report-only, over a whole folder (recursive). Lists what it found;
/// nothing is removed.
#[cfg(not(windows))]
pub fn scan_folder(dir: &Path) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    if !dir.is_absolute() || !dir.is_dir() {
        return Response::err("folder not found");
    }
    let daemon = clam_bin("clamdscan").and_then(|exe| {
        let out = std::process::Command::new(exe)
            .args(["--no-summary", "--fdpass", "--multiscan"])
            .arg(dir)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        let code = out.status.code().unwrap_or(-1);
        (code == 0 || code == 1).then(|| (code, String::from_utf8_lossy(&out.stdout).into_owned()))
    });
    let result = daemon.or_else(|| {
        let exe = clam_bin("clamscan")?;
        let out = std::process::Command::new(exe)
            .args(["-r", "--no-summary", "--infected", "--stdout"])
            .arg(dir)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
    });
    match result {
        Some((0, _)) => Response::ok(format!("ClamAV: no threats in {}", dir.display()), serde_json::json!({ "threats": [] })),
        Some((1, out)) => {
            let found: Vec<serde_json::Value> = out
                .lines()
                .filter_map(|l| l.trim_end().strip_suffix(" FOUND"))
                .filter_map(|l| l.rsplit_once(": "))
                .map(|(path, name)| serde_json::json!({ "path": path, "name": name }))
                .collect();
            let mut r = Response::ok(
                format!("ClamAV found {} threat(s) in {}", found.len(), dir.display()),
                serde_json::json!({ "threats": found }),
            );
            r.ok = found.is_empty();
            r
        }
        Some((code, out)) => {
            Response::err(format!("ClamAV returned code {code}{}", out.lines().next().map(|l| format!(" — {l}")).unwrap_or_default()))
        }
        None => Response::err("ClamAV isn't installed (packages clamav and clamav-daemon)"),
    }
}

/// What the Linux engine looks like right now, for the Virus scan card.
#[cfg(not(windows))]
pub fn status() -> serde_json::Value {
    let scanner = clam_bin("clamscan").is_some();
    let client = clam_bin("clamdscan").is_some();
    let daemon = ["/run/clamav/clamd.ctl", "/var/run/clamav/clamd.ctl", "/run/clamd.scan/clamd.sock"].iter().any(|s| Path::new(s).exists());
    let db_age_days = ["/var/lib/clamav/daily.cld", "/var/lib/clamav/daily.cvd"]
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok()?.modified().ok()?.elapsed().ok())
        .map(|d| d.as_secs() / 86_400)
        .min();
    serde_json::json!({ "ok": true, "installed": scanner || client, "scanner": scanner, "daemon_client": client, "daemon_running": daemon, "db_age_days": db_age_days })
}

/// Linux has no AMSI; ClamAV already read scripts as files.
#[cfg(not(windows))]
pub fn script_scan(_text: &str, _name: &str) -> Engine {
    Engine::Skipped
}

/// No engine-side removal on Linux; GridLock's quarantine handles it.
#[cfg(not(windows))]
pub fn av_remediate(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clam_output_parses() {
        let out = "/home/u/Downloads/eicar.com: Win.Test.EICAR_HDB-1 FOUND\n/home/u/Downloads/a: OK\n";
        assert_eq!(parse_clam_threats(out), vec!["Win.Test.EICAR_HDB-1".to_string()]);
        assert!(parse_clam_threats("/x: OK\n").is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn locked_open_refuses_links_and_dirs() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.sh");
        std::fs::write(&f, b"#!/bin/sh\n").unwrap();
        let l = d.path().join("link.sh");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        assert!(lock_for_read(&f, 1).is_some());
        assert!(lock_for_read(&l, 1).is_none());
        assert!(lock_for_read(d.path(), 1).is_none());
        let file = lock_for_read(&f, 1).unwrap();
        assert!(read_origin(&f, &file).is_none());
    }
}
