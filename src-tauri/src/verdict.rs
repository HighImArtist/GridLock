// ════════════════════════════════════════════════════════════
// VERDICT ENGINE — one layered, defensive verdict for a file
// ════════════════════════════════════════════════════════════
// Shared by the real-time interceptor and the manual "scan a file" button so
// both always agree. No single check catches everything, so the verdict stacks
// independent signals and explains every one of them:
//
//   1. Antivirus engine   Defender's own scanner (MpCmdRun, report-only, also
//                         looks inside archives) and, for scripts, AMSI — the
//                         same interface Windows uses to scan script content.
//   2. Origin             Mark-of-the-Web: did it come from the internet, and
//                         from which site.
//   3. Identity           Authenticode (WinVerifyTrust) + publisher, and whether
//                         the file claims a big vendor's name it isn't signed by.
//   4. Disguise           Double extensions (photo.jpg.exe), right-to-left
//                         override characters, padding, a program hiding behind
//                         a document extension, rarely-legitimate file types.
//   5. Structure          Packer section names, entropy, archive contents
//                         (password-protected archives hiding programs).
//   6. Reputation         VirusTotal hash lookup when the user added a key.
//
// Policy: an engine detection is Malicious. An UNSIGNED program from the
// internet that nobody vouches for is never reported as safe — it is at least
// Suspicious, because that is how most malware arrives. Nothing here runs,
// unpacks or executes the file.
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Clean,
    Caution,
    Suspicious,
    Malicious,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Clean => "clean",
            Level::Caution => "caution",
            Level::Suspicious => "suspicious",
            Level::Malicious => "malicious",
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Reason {
    /// bad | warn | good | info
    pub tone: &'static str,
    pub text: String,
}

fn reason(tone: &'static str, text: impl Into<String>) -> Reason {
    Reason { tone, text: text.into() }
}

// ── File kinds ───────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Program,   // exe, dll, sys, scr, com, pif, cpl
    Installer, // msi, msix, appx …
    Script,    // bat, cmd, ps1, vbs, js, hta …
    Shortcut,  // lnk, url
    DiskImage, // iso, img, vhd
    Archive,   // zip, rar, 7z, cab
    Java,      // jar
    Other,
}

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.trim().to_ascii_lowercase()).unwrap_or_default()
}

pub fn kind_of(ext: &str) -> Kind {
    match ext {
        "exe" | "dll" | "sys" | "scr" | "com" | "pif" | "cpl" | "ocx" => Kind::Program,
        "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" => Kind::Installer,
        "bat" | "cmd" | "ps1" | "psm1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "hta"
        | "reg" => Kind::Script,
        "lnk" | "url" => Kind::Shortcut,
        "iso" | "img" | "vhd" | "vhdx" => Kind::DiskImage,
        "zip" | "rar" | "7z" | "cab" | "gz" | "tar" => Kind::Archive,
        "jar" => Kind::Java,
        _ => Kind::Other,
    }
}

/// Extensions the interceptor watches. Everything a download can use to run
/// code on double-click, plus the containers that commonly carry it.
pub const WATCHED_EXTS: &[&str] = &[
    "exe", "dll", "scr", "com", "pif", "cpl", "msi", "msix", "msixbundle", "appx", "appxbundle",
    "appinstaller", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta",
    "reg", "lnk", "url", "iso", "img", "vhd", "vhdx", "zip", "rar", "7z", "cab", "jar",
];

/// Types that legitimate downloads almost never use; seeing one from the
/// internet is itself a warning sign.
fn rarely_legit(ext: &str) -> bool {
    matches!(ext, "scr" | "pif" | "com" | "cpl" | "hta" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "lnk")
}

fn is_runnable(ext: &str) -> bool {
    matches!(kind_of(ext), Kind::Program | Kind::Installer | Kind::Script | Kind::Shortcut | Kind::Java)
}

// Extensions a disguised program pretends to be.
const DECOY_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "csv", "jpg", "jpeg", "png",
    "gif", "bmp", "webp", "mp3", "mp4", "mkv", "avi", "mov", "wav", "zip", "rar", "7z", "html",
];

// ── Disguise checks on the file NAME ────────────────────────
// Bidi controls let "invoice<U+202E>fdp.exe" render as "invoiceexe.pdf".
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// (score, reasons) for the name alone.
pub fn name_flags(name: &str, content_is_pe: bool) -> (i32, Vec<Reason>) {
    let mut score = 0;
    let mut out = Vec::new();
    let ext = ext_of(name);

    if name.chars().any(is_bidi) {
        score += 70;
        out.push(reason("bad", "File name contains hidden right-to-left characters that disguise its real extension"));
    }

    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() >= 3 && is_runnable(&ext) {
        let inner = parts[parts.len() - 2].trim().to_ascii_lowercase();
        if DECOY_EXTS.contains(&inner.as_str()) {
            score += 60;
            out.push(reason("bad", format!(
                "Double extension: looks like a .{inner} but is really a .{ext} that runs code"
            )));
        }
    }

    // "document.pdf              .exe" pushes the real extension out of view.
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    if stem.contains("    ") || stem.ends_with("  ") || stem.contains("___________") {
        score += 30;
        out.push(reason("warn", "File name is padded to push the real extension out of view"));
    }

    // A Windows program wearing a non-program extension.
    if content_is_pe && !matches!(kind_of(&ext), Kind::Program | Kind::Installer) {
        if DECOY_EXTS.contains(&ext.as_str()) {
            score += 55;
            out.push(reason("bad", format!("This is a Windows program disguised with a .{ext} extension")));
        } else {
            score += 20;
            out.push(reason("warn", "This is a Windows program with an unusual extension"));
        }
    }
    (score, out)
}

// ── Mark-of-the-Web ──────────────────────────────────────────
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Motw {
    pub zone: u32,
    pub host_url: Option<String>,
    pub referrer_url: Option<String>,
}

pub fn parse_zone_identifier(text: &str) -> Option<Motw> {
    let mut m = Motw::default();
    let mut has_zone = false;
    let clip = |s: &str| -> Option<String> {
        let s = s.trim();
        if s.is_empty() { None } else { Some(s.chars().take(512).collect()) }
    };
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if let Some((k, v)) = line.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "zoneid" => {
                    if let Ok(z) = v.trim().parse() {
                        m.zone = z;
                        has_zone = true;
                    }
                }
                "hosturl" => m.host_url = clip(v),
                "referrerurl" => m.referrer_url = clip(v),
                _ => {}
            }
        }
    }
    has_zone.then_some(m)
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u);
    }
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(b).into_owned()
}

pub fn read_motw(path: &Path) -> Option<Motw> {
    let mut ads = path.as_os_str().to_owned();
    ads.push(":Zone.Identifier");
    let mut f = std::fs::File::open(&ads).ok()?;
    let mut buf = Vec::new();
    f.by_ref().take(16 * 1024).read_to_end(&mut buf).ok()?;
    parse_zone_identifier(&decode_text(&buf))
}

fn zone_name(z: u32) -> &'static str {
    match z {
        0 => "this computer",
        1 => "local network",
        2 => "trusted sites",
        3 => "the internet",
        4 => "a restricted site",
        _ => "unknown zone",
    }
}

// ── PE structure ─────────────────────────────────────────────
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct PeInfo {
    pub dll: bool,
    pub dotnet: bool,
    pub sections: Vec<String>,
    pub packer: Option<String>,
}

const PACKERS: &[(&str, &str)] = &[
    ("upx", "UPX"),
    (".vmp", "VMProtect"),
    (".themida", "Themida"),
    (".winlice", "WinLicense"),
    (".enigma", "Enigma Protector"),
    (".aspack", "ASPack"),
    (".adata", "ASPack"),
    (".mpress", "MPRESS"),
    ("pec2", "PECompact"),
    (".petite", "Petite"),
    (".nsp", "NsPack"),
    (".packed", "unknown packer"),
];

fn u16le(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32le(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Parse the PE headers out of the first bytes of a file. None if not a PE.
pub fn parse_pe(head: &[u8]) -> Option<PeInfo> {
    if head.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32le(head, 0x3C)? as usize;
    if head.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let coff = pe + 4;
    let nsec = u16le(head, coff + 2)? as usize;
    let opt_size = u16le(head, coff + 16)? as usize;
    let chars = u16le(head, coff + 18)?;
    let opt = coff + 20;
    let magic = u16le(head, opt).unwrap_or(0);
    let dirs = match magic {
        0x10b => opt + 96,
        0x20b => opt + 112,
        _ => 0,
    };
    // Data directory 14 = CLR runtime header → .NET assembly.
    let dotnet = dirs != 0 && u32le(head, dirs + 14 * 8).unwrap_or(0) != 0;
    let mut sections = Vec::new();
    let table = opt + opt_size;
    for i in 0..nsec.min(96) {
        let Some(raw) = head.get(table + i * 40..table + i * 40 + 8) else { break };
        let name: String = raw.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect();
        sections.push(name);
    }
    let packer = sections.iter().find_map(|s| {
        let l = s.to_ascii_lowercase();
        PACKERS.iter().find(|(p, _)| l.starts_with(p)).map(|(_, n)| n.to_string())
    });
    Some(PeInfo { dll: chars & 0x2000 != 0, dotnet, sections, packer })
}

// ── ZIP index (central directory only — nothing is extracted) ─
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct ArchiveInfo {
    pub entries: u32,
    pub runnable: u32,
    pub encrypted: u32,
    pub encrypted_runnable: u32,
    /// Entry names worth showing (disguised or rarely-legitimate types).
    pub flagged: Vec<String>,
    pub nested: u32,
    pub truncated: bool,
}

/// Reads the ZIP central directory through `f`. None if it isn't a ZIP we can index.
pub fn zip_index<R: Read + Seek>(f: &mut R, size: u64) -> Option<ArchiveInfo> {
    if size < 22 {
        return None;
    }
    let tail_len = size.min(22 + 65535);
    f.seek(SeekFrom::Start(size - tail_len)).ok()?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).ok()?;
    let eocd = (0..=tail.len() - 22).rev().find(|&i| tail[i..i + 4] == [0x50, 0x4B, 0x05, 0x06])?;
    let total = u16le(&tail, eocd + 10)? as u32;
    let cd_size = u32le(&tail, eocd + 12)? as u64;
    let cd_off = u32le(&tail, eocd + 16)? as u64;
    if cd_off == 0xFFFF_FFFF || cd_size == 0xFFFF_FFFF || cd_off + cd_size > size {
        return None; // ZIP64 or damaged — leave it to the AV engine
    }
    let read = cd_size.min(8 * 1024 * 1024);
    f.seek(SeekFrom::Start(cd_off)).ok()?;
    let mut cd = vec![0u8; read as usize];
    f.read_exact(&mut cd).ok()?;

    let mut info = ArchiveInfo { truncated: read < cd_size, ..Default::default() };
    let mut p = 0usize;
    while p + 46 <= cd.len() && info.entries < total.max(1).min(100_000) {
        if cd[p..p + 4] != [0x50, 0x4B, 0x01, 0x02] {
            break;
        }
        let flags = u16le(&cd, p + 8)?;
        let nlen = u16le(&cd, p + 28)? as usize;
        let elen = u16le(&cd, p + 30)? as usize;
        let clen = u16le(&cd, p + 32)? as usize;
        let Some(raw) = cd.get(p + 46..p + 46 + nlen) else { break };
        let name = String::from_utf8_lossy(raw).into_owned();
        p += 46 + nlen + elen + clen;
        if name.ends_with('/') {
            continue; // directory
        }
        info.entries += 1;
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
        let ext = ext_of(&base);
        let encrypted = flags & 1 != 0;
        if encrypted {
            info.encrypted += 1;
        }
        if matches!(kind_of(&ext), Kind::Archive | Kind::DiskImage) {
            info.nested += 1;
        }
        if is_runnable(&ext) {
            info.runnable += 1;
            if encrypted {
                info.encrypted_runnable += 1;
            }
            let (s, _) = name_flags(&base, false);
            if (s > 0 || rarely_legit(&ext)) && info.flagged.len() < 8 {
                info.flagged.push(base);
            }
        }
    }
    Some(info)
}

// ── Signature (shared by interceptor + manual scan) ──────────
#[derive(Clone, Debug, PartialEq)]
pub enum SigVerdict {
    Valid,
    Unsigned,
    NotSignable, // SIP can't parse it — malformed/truncated PE or unknown format
    Tampered,
    Revoked,
    Untrusted(&'static str),
    Failed(String),
}

// Native Authenticode validation via WinVerifyTrust on the locked handle.
// WTD_UI_NONE + no online revocation fetch: fast and offline-safe.
pub fn verify_authenticode(path: &Path, file: &std::fs::File) -> SigVerdict {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CERT_E_CHAINING, CERT_E_EXPIRED, CERT_E_REVOKED, CERT_E_UNTRUSTEDROOT, HANDLE, HWND,
        TRUST_E_BAD_DIGEST, TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
        TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN, TRUST_E_SUBJECT_NOT_TRUSTED,
    };
    use windows::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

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

// Publishers whose valid signature is strong evidence. Matched against the
// certificate's CN (prefix), not a loose substring of the whole subject.
const TRUSTED_SIGNERS: &[&str] = &[
    "microsoft corporation", "microsoft windows", "google llc", "google inc", "apple inc",
    "amazon.com services", "mozilla corporation", "intel corporation", "nvidia corporation",
    "advanced micro devices", "valve corp", "adobe inc", "adobe systems", "oracle america",
    "dell inc", "hp inc", "lenovo", "canonical", "discord inc", "epic games", "riot games",
    "blizzard entertainment", "electronic arts", "ubisoft", "spotify", "zoom video",
    "logitech", "razer usa", "corsair memory", "steelseries", "asustek computer",
    "micro-star international", "gigabyte technology", "realtek semiconductor",
    "qualcomm", "github", "jetbrains", "docker inc", "obs project", "videolan",
    "notepad++", "7-zip", "brave software", "opera norway", "proton ag", "bitwarden inc",
];

// Vendors malware most often pretends to be (VERSIONINFO CompanyName).
const IMPERSONATED: &[&str] = &[
    "microsoft", "google", "nvidia", "advanced micro devices", "amd", "intel", "valve",
    "steam", "discord", "mozilla", "apple", "adobe", "epic games", "riot games", "roblox",
    "electronic arts", "ubisoft", "spotify", "zoom", "logitech", "razer", "realtek",
];

pub fn signer_cn(subject: &str) -> String {
    subject
        .split(',')
        .find_map(|p| p.trim().strip_prefix("CN="))
        .unwrap_or(subject)
        .trim()
        .trim_matches('"')
        .to_string()
}

pub fn is_trusted_signer(subject: &str) -> bool {
    let cn = signer_cn(subject).to_ascii_lowercase();
    !cn.is_empty() && TRUSTED_SIGNERS.iter().any(|s| cn.starts_with(s))
}

fn claimed_vendor(company: &str) -> Option<&'static str> {
    let c = company.to_ascii_lowercase();
    IMPERSONATED.iter().copied().find(|v| {
        // Whole-word match so "amd" doesn't hit "Hamdan Ltd".
        c.split(|ch: char| !ch.is_ascii_alphanumeric())
            .collect::<Vec<_>>()
            .windows(v.split(' ').count())
            .any(|w| w.join(" ") == *v)
    })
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
    let (out, _, _) = crate::util::ps_env(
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
    let platform = crate::watchdog::program_data().join("Microsoft\\Windows Defender\\Platform");
    if let Ok(rd) = std::fs::read_dir(platform) {
        let mut dirs: Vec<std::path::PathBuf> =
            rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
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

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Engine {
    Clean,
    Detected { threats: Vec<String> },
    Unavailable { error: String },
    Skipped,
}

/// Threat names from MpCmdRun's console listing ("Threat   : Trojan:Win32/…").
pub fn parse_mpcmdrun_threats(stdout: &str) -> Vec<String> {
    let mut v: Vec<String> = stdout
        .lines()
        .filter_map(|l| {
            let (k, val) = l.split_once(':')?;
            (k.trim().eq_ignore_ascii_case("threat")).then(|| val.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .collect();
    v.dedup();
    v
}

fn run_mpcmdrun(path: &Path, remediate: bool) -> Result<(i32, String), String> {
    let exe = mpcmdrun_exe().ok_or("Microsoft Defender's scanner (MpCmdRun) was not found")?;
    let mut c = std::process::Command::new(exe);
    c.args(["-Scan", "-ScanType", "3", "-File"]).arg(path);
    if !remediate {
        // Report-only: Defender lists detections and also opens archives, but
        // leaves the file for GridLock to quarantine (or the user to decide).
        c.arg("-DisableRemediation");
    }
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(crate::util::NO_WINDOW);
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

fn is_script_ext(ext: &str) -> bool {
    matches!(ext, "bat" | "cmd" | "ps1" | "psm1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "hta")
}

/// AMSI scan of script text — the same interface PowerShell and the Windows
/// Script Host use, answered by the registered antivirus (Defender by default).
pub fn amsi_scan(text: &str, content_name: &str) -> Engine {
    use windows::core::PCWSTR;
    use windows::Win32::System::Antimalware::{
        AmsiCloseSession, AmsiInitialize, AmsiOpenSession, AmsiScanString, AmsiUninitialize,
    };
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

// ── Locked read ──────────────────────────────────────────────
/// Everything we need from the file's bytes, read once through a handle the
/// caller has locked against writes.
pub struct Bytes {
    pub sha256: String,
    pub entropy: f64,
    pub size: u64,
    pub head: Vec<u8>,
    pub tail: Vec<u8>,
    pub script: Option<String>,
    pub archive: Option<ArchiveInfo>,
}

const HEAD_LEN: usize = 64 * 1024;
const TAIL_LEN: usize = 4096;
const SCRIPT_MAX: u64 = 4 * 1024 * 1024;

pub fn read_locked(file: &mut std::fs::File, ext: &str) -> Bytes {
    use sha2::{Digest, Sha256};
    let _ = file.seek(SeekFrom::Start(0));
    let mut hasher = Sha256::new();
    let mut counts = [0u64; 256];
    let mut entropy_seen = 0usize;
    let mut head = Vec::with_capacity(HEAD_LEN);
    let mut tail: Vec<u8> = Vec::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; 65536];
    let want_script = is_script_ext(ext);
    let mut script_bytes: Vec<u8> = Vec::new();
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let chunk = &buf[..n];
        hasher.update(chunk);
        if head.len() < HEAD_LEN {
            let take = (HEAD_LEN - head.len()).min(n);
            head.extend_from_slice(&chunk[..take]);
        }
        if entropy_seen < 1_000_000 {
            let take = n.min(1_000_000 - entropy_seen);
            for &b in &chunk[..take] {
                counts[b as usize] += 1;
            }
            entropy_seen += take;
        }
        if want_script && (script_bytes.len() as u64) < SCRIPT_MAX {
            let room = (SCRIPT_MAX as usize - script_bytes.len()).min(n);
            script_bytes.extend_from_slice(&chunk[..room]);
        }
        tail.extend_from_slice(chunk);
        if tail.len() > TAIL_LEN * 2 {
            tail.drain(..tail.len() - TAIL_LEN);
        }
        total += n as u64;
    }
    if tail.len() > TAIL_LEN {
        tail.drain(..tail.len() - TAIL_LEN);
    }
    let mut entropy = 0.0;
    if entropy_seen > 0 {
        for &c in &counts {
            if c > 0 {
                let p = c as f64 / entropy_seen as f64;
                entropy -= p * p.log2();
            }
        }
    }
    let archive = if head.starts_with(b"PK\x03\x04") || ext == "zip" {
        zip_index(file, total)
    } else {
        None
    };
    Bytes {
        sha256: format!("{:x}", hasher.finalize()),
        entropy,
        size: total,
        head,
        tail,
        script: want_script.then(|| decode_text(&script_bytes)),
        archive,
    }
}

// ── The verdict ──────────────────────────────────────────────
#[derive(Serialize, Clone, Debug)]
pub struct Verdict {
    pub ok: bool,
    pub level: Level,
    pub score: i32,
    pub headline: String,
    pub reasons: Vec<Reason>,
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub sha256: String,
    pub entropy: f64,
    pub signature: String,
    pub signer: String,
    pub signed: bool,
    pub trusted_signer: bool,
    pub defender: Engine,
    pub amsi: Engine,
    pub motw: Option<Motw>,
    pub internet: bool,
    pub vt_status: &'static str,
    pub vt_malicious: u32,
    pub vt_total: u32,
    pub pe: Option<PeInfo>,
    pub archive: Option<ArchiveInfo>,
}

/// Inputs gathered by the caller; `assess` is pure so the policy is testable.
pub struct Facts {
    pub path: String,
    pub name: String,
    pub bytes: Bytes,
    pub sig: SigVerdict,
    pub signer: String,
    pub company: String,
    pub defender: Engine,
    pub amsi: Engine,
    pub motw: Option<Motw>,
    /// Arrived in a watched download folder (counts as internet even before
    /// the browser has written its Mark-of-the-Web).
    pub in_downloads: bool,
    pub vt: crate::scanner::VtResult,
    pub whitelisted: bool,
}

pub fn assess(f: Facts) -> Verdict {
    use crate::scanner::VtResult;
    let ext = ext_of(&f.name);
    let kind = kind_of(&ext);
    let pe = parse_pe(&f.bytes.head);
    let is_pe = pe.is_some();
    let executable = is_pe || matches!(kind, Kind::Program | Kind::Installer);
    let mut score = 0i32;
    let mut reasons: Vec<Reason> = Vec::new();
    let mut hard_malicious = false;

    // 1. Engines
    match &f.defender {
        Engine::Detected { threats } => {
            hard_malicious = true;
            reasons.push(reason("bad", format!("Microsoft Defender detected: {}", threats.join(", "))));
        }
        Engine::Clean => reasons.push(reason("good", if kind == Kind::Archive {
            "Microsoft Defender: no threats (archive contents included)"
        } else {
            "Microsoft Defender: no known threats"
        })),
        Engine::Unavailable { error } => {
            if executable || is_runnable(&ext) {
                score += 10;
            }
            reasons.push(reason("warn", format!("Antivirus scan unavailable — {error}. This verdict relies on the other checks only.")));
        }
        Engine::Skipped => {}
    }
    match &f.amsi {
        Engine::Detected { threats } => {
            hard_malicious = true;
            reasons.push(reason("bad", threats.join(", ")));
        }
        Engine::Clean => reasons.push(reason("good", "Script content passed the antivirus script scan (AMSI)")),
        _ => {}
    }

    // 2. Origin
    let motw_internet = f.motw.as_ref().is_some_and(|m| m.zone >= 3);
    let internet = motw_internet || f.in_downloads;
    if let Some(m) = &f.motw {
        let from = m.host_url.as_deref().or(m.referrer_url.as_deref());
        let text = match from {
            Some(u) => format!("Downloaded from {} ({})", zone_name(m.zone), u),
            None => format!("Marked as coming from {}", zone_name(m.zone)),
        };
        if m.zone == 4 {
            score += 25;
            reasons.push(reason("warn", text + " — a site Windows treats as restricted"));
        } else {
            reasons.push(reason("info", text));
        }
    } else if f.in_downloads {
        reasons.push(reason("info", "New file in your downloads"));
    }

    // 3. Identity
    let signed = f.sig == SigVerdict::Valid;
    let trusted_signer = signed && is_trusted_signer(&f.signer);
    let cn = signer_cn(&f.signer);
    match &f.sig {
        SigVerdict::Valid => {
            if trusted_signer {
                score -= 50;
                reasons.push(reason("good", format!("Signed by {cn}, a well-known publisher")));
            } else {
                score -= 25;
                reasons.push(reason("good", format!("Validly signed by {}", if cn.is_empty() { "a verified publisher" } else { &cn })));
            }
        }
        SigVerdict::Tampered => {
            hard_malicious = true;
            reasons.push(reason("bad", "Its digital signature is broken — the file was modified after it was signed"));
        }
        SigVerdict::Revoked => {
            hard_malicious = true;
            reasons.push(reason("bad", "Signed with a certificate that has been revoked or explicitly distrusted"));
        }
        SigVerdict::Untrusted(why) => {
            score += 30;
            reasons.push(reason("warn", format!("Signature is not trustworthy ({why})")));
        }
        SigVerdict::Unsigned | SigVerdict::NotSignable | SigVerdict::Failed(_) if executable => {
            score += 25;
            reasons.push(reason("warn", "Not digitally signed — nobody vouches for who made it"));
        }
        _ => {}
    }
    if executable && !f.company.trim().is_empty() {
        if let Some(v) = claimed_vendor(&f.company) {
            let signer_lc = cn.to_ascii_lowercase();
            let first = v.split(' ').next().unwrap_or(v);
            if !signed {
                score += 45;
                reasons.push(reason("bad", format!("Claims to be made by \"{}\" but is not signed by them", f.company.trim())));
            } else if !signer_lc.contains(first) && !(v == "steam" && signer_lc.contains("valve")) && !(v == "amd" && signer_lc.contains("advanced micro")) {
                score += 30;
                reasons.push(reason("warn", format!("Claims to be made by \"{}\" but is signed by {cn}", f.company.trim())));
            }
        }
    }

    // 4. Disguise
    let (ns, nr) = name_flags(&f.name, is_pe);
    score += ns;
    reasons.extend(nr);
    if rarely_legit(&ext) {
        score += if internet { 35 } else { 15 };
        reasons.push(reason("warn", format!(".{ext} files run code and are rarely used by legitimate downloads")));
    } else if matches!(ext.as_str(), "bat" | "cmd" | "ps1" | "psm1" | "reg") && internet {
        score += 15;
        reasons.push(reason("warn", format!("Downloaded .{ext} script — it can change your system when opened")));
    }
    if matches!(ext.as_str(), "vbe" | "jse") {
        score += 20;
        reasons.push(reason("warn", "Encoded script — its contents are deliberately hidden"));
    }
    if kind == Kind::DiskImage && internet {
        score += 10;
        reasons.push(reason("warn", "Disk image from the internet — files inside may not carry the download warning. Scan what's inside before running it."));
    }

    // 5. Structure
    if let Some(p) = &pe {
        if let Some(packer) = &p.packer {
            if !signed {
                score += 20;
                reasons.push(reason("warn", format!("Packed with {packer} — hides its code from inspection")));
            } else {
                reasons.push(reason("info", format!("Packed with {packer}")));
            }
        } else if f.bytes.entropy > 7.2 && !signed && !matches!(kind, Kind::Installer) {
            score += 10;
            reasons.push(reason("info", format!("Very high entropy ({:.2}) — compressed or encrypted contents", f.bytes.entropy)));
        }
        if f.bytes.tail.windows(8).any(|w| w == b"MEI\x0C\x0B\x0A\x0B\x0E") {
            reasons.push(reason("info", "Python program bundled with PyInstaller"));
        }
        if p.dll && f.in_downloads {
            score += 5;
            reasons.push(reason("info", "A DLL in your downloads — these normally ship inside installers"));
        }
    }
    if let Some(a) = &f.bytes.archive {
        if a.encrypted_runnable > 0 {
            score += 40;
            reasons.push(reason("bad", format!(
                "Password-protected archive with {} program/script file(s) — antivirus can't see inside; a classic way to smuggle malware",
                a.encrypted_runnable
            )));
        } else if a.encrypted > 0 {
            score += 10;
            reasons.push(reason("warn", "Password-protected archive — antivirus can't check its contents"));
        }
        if !a.flagged.is_empty() {
            score += 40;
            reasons.push(reason("bad", format!("Archive contains disguised or risky files: {}", a.flagged.join(", "))));
        }
        if a.runnable > 0 && a.flagged.is_empty() && a.encrypted_runnable == 0 {
            reasons.push(reason("info", format!("Archive holds {} of {} file(s) that can run code", a.runnable, a.entries)));
        }
        if a.nested > 0 {
            reasons.push(reason("info", format!("{} nested archive(s)/disk image(s) inside", a.nested)));
        }
    }

    // 6. Reputation
    let (mut vt_status, mut vt_malicious, mut vt_total) = ("unavailable", 0u32, 0u32);
    let mut vt_clean = false;
    match f.vt {
        VtResult::Found { malicious, suspicious, total } => {
            vt_status = "found";
            vt_malicious = malicious + suspicious;
            vt_total = total;
            if malicious >= 3 {
                hard_malicious = true;
                reasons.push(reason("bad", format!("VirusTotal: {malicious} of {total} engines say it is malicious")));
            } else if vt_malicious > 0 {
                score += 40;
                reasons.push(reason("warn", format!("VirusTotal: {vt_malicious} of {total} engines flagged it")));
            } else if total >= 40 {
                vt_clean = true;
                score -= 15;
                reasons.push(reason("good", format!("VirusTotal: known file, clean on {total} engines")));
            }
        }
        VtResult::NotFound => {
            vt_status = "unknown";
            if executable && !signed {
                score += 10;
            }
            reasons.push(reason("info", "VirusTotal has never seen this file"));
        }
        VtResult::RateLimited => {
            vt_status = "rate_limited";
            reasons.push(reason("info", "VirusTotal skipped (free-tier limit of 4 lookups/min)"));
        }
        VtResult::Unavailable => {}
    }
    if f.whitelisted {
        score -= 100;
        reasons.push(reason("good", "On your trusted-files list"));
    }

    // ── Level ──
    let mut level = if hard_malicious {
        Level::Malicious
    } else if score >= 50 {
        Level::Suspicious
    } else if score >= 20 {
        Level::Caution
    } else {
        Level::Clean
    };
    // A disguised name is deception, whoever signed it.
    if !hard_malicious && ns >= 55 && level < Level::Suspicious {
        level = Level::Suspicious;
    }
    if !hard_malicious && !f.whitelisted {
        let runs_code = executable || rarely_legit(&ext);
        if runs_code && !signed && !vt_clean {
            // The floor: unsigned code nobody vouches for is never "safe".
            let floor = if internet { Level::Suspicious } else { Level::Caution };
            if level < floor {
                level = floor;
                if internet {
                    reasons.push(reason("warn", "Unsigned program from the internet with no reputation — this is how most malware arrives. Only run it if you fully trust where it came from."));
                }
            }
        }
    }
    let score = match level {
        Level::Malicious => score.max(90),
        Level::Suspicious => score.clamp(50, 89),
        Level::Caution => score.clamp(20, 49),
        Level::Clean => score.clamp(0, 19),
    };
    let headline = match level {
        Level::Malicious => "Malicious — do not open this file",
        Level::Suspicious => "Suspicious — don't open it unless you trust the source",
        Level::Caution => "Use caution",
        Level::Clean => "No threats found",
    }
    .to_string();
    // Bad first, then warn, good, info — the UI shows them in this order.
    let rank = |t: &str| match t { "bad" => 0, "warn" => 1, "good" => 2, _ => 3 };
    reasons.sort_by_key(|r| rank(r.tone));

    Verdict {
        ok: true,
        level,
        score,
        headline,
        reasons,
        path: f.path,
        name: f.name,
        kind,
        size: f.bytes.size,
        sha256: f.bytes.sha256,
        entropy: (f.bytes.entropy * 100.0).round() / 100.0,
        signature: match &f.sig {
            SigVerdict::Valid => "valid".into(),
            SigVerdict::Unsigned => "unsigned".into(),
            SigVerdict::NotSignable => "not signable".into(),
            SigVerdict::Tampered => "tampered".into(),
            SigVerdict::Revoked => "revoked".into(),
            SigVerdict::Untrusted(w) => format!("untrusted ({w})"),
            SigVerdict::Failed(c) => format!("check failed ({c})"),
        },
        signer: cn,
        signed,
        trusted_signer,
        defender: f.defender,
        amsi: f.amsi,
        motw: f.motw,
        internet,
        vt_status,
        vt_malicious,
        vt_total,
        pe,
        archive: f.bytes.archive,
    }
}

/// Full pipeline for one path: lock → read → signature → (unlock) → engines,
/// origin, reputation → verdict. `in_downloads` is set by the interceptor.
/// Returns Err if the file is gone or can't be opened.
pub fn inspect(path: &Path, in_downloads: bool, lock: impl FnOnce(&Path) -> Option<std::fs::File>) -> Result<Verdict, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let ext = ext_of(&name);
    let mut file = lock(path).ok_or_else(|| {
        if path.exists() { "File is in use by another program".to_string() } else { "File not found".to_string() }
    })?;
    let bytes = read_locked(&mut file, &ext);
    let native = verify_authenticode(path, &file);
    // Hash, structure and signature come from the locked bytes; release the
    // lock before the slow steps (Defender, VirusTotal) so a browser's final
    // rename isn't refused while we wait.
    drop(file);

    let executable_like = bytes.head.starts_with(b"MZ") || matches!(kind_of(&ext), Kind::Program | Kind::Installer) || ext == "ps1" || ext == "psm1";
    let (sig, signer, company) = if executable_like {
        let ps = ps_signature(path);
        let ps_valid = ps.status.eq_ignore_ascii_case("valid");
        let sig = match native {
            SigVerdict::Unsigned | SigVerdict::NotSignable if ps_valid => SigVerdict::Valid, // catalog-signed
            other => other,
        };
        let signer = if sig == SigVerdict::Valid { ps.subject } else { String::new() };
        let _ = ps.product;
        (sig, signer, ps.company)
    } else {
        (native, String::new(), String::new())
    };

    let defender = defender_inspect(path);
    let amsi = match &bytes.script {
        Some(text) if !text.trim().is_empty() => amsi_scan(text, &path.to_string_lossy()),
        _ => Engine::Skipped,
    };
    let motw = read_motw(path);
    let whitelisted = crate::scanner::is_whitelisted(&bytes.sha256);
    let vt = if bytes.sha256.is_empty() { crate::scanner::VtResult::Unavailable } else { crate::scanner::vt_lookup(&bytes.sha256) };

    Ok(assess(Facts {
        path: path.display().to_string(),
        name,
        bytes,
        sig,
        signer,
        company,
        defender,
        amsi,
        motw,
        in_downloads,
        vt,
        whitelisted,
    }))
}

/// Open for reading while denying writers (TOCTOU guard), retrying while a
/// browser still holds its own write handle. Refuses reparse points so a
/// planted symlink can't redirect the analysis (or a later quarantine).
pub fn lock_deny_write(path: &Path, attempts: u32) -> Option<std::fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    for i in 0..attempts.max(1) {
        if let Ok(m) = std::fs::symlink_metadata(path) {
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !m.is_file() {
                return None;
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::VtResult;

    fn bytes(head: &[u8]) -> Bytes {
        Bytes { sha256: "ab".into(), entropy: 5.0, size: head.len() as u64, head: head.to_vec(), tail: vec![], script: None, archive: None }
    }

    fn facts(name: &str, head: &[u8], sig: SigVerdict) -> Facts {
        Facts {
            path: format!("C:\\Users\\x\\Downloads\\{name}"),
            name: name.into(),
            bytes: bytes(head),
            sig,
            signer: String::new(),
            company: String::new(),
            defender: Engine::Clean,
            amsi: Engine::Skipped,
            motw: None,
            in_downloads: false,
            vt: VtResult::Unavailable,
            whitelisted: false,
        }
    }

    // Minimal valid PE header with one named section.
    fn pe(section: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3C] = 0x80;
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        b[coff + 2] = 1; // 1 section
        b[coff + 16] = 0xF0; // optional header size 240 (PE32+)
        b[coff + 20] = 0x0b;
        b[coff + 21] = 0x02; // 0x20b
        let table = coff + 20 + 0xF0;
        b[table..table + section.len()].copy_from_slice(section.as_bytes());
        b
    }

    #[test]
    fn engine_detection_is_malicious_even_if_signed() {
        let mut f = facts("tool.exe", &pe(".text"), SigVerdict::Valid);
        f.signer = "CN=Microsoft Corporation, O=Microsoft Corporation".into();
        f.defender = Engine::Detected { threats: vec!["Trojan:Win32/Test".into()] };
        let v = assess(f);
        assert_eq!(v.level, Level::Malicious);
        assert!(v.score >= 90);
    }

    #[test]
    fn unsigned_internet_program_is_never_clean() {
        let mut f = facts("free-robux.exe", &pe(".text"), SigVerdict::Unsigned);
        f.motw = Some(Motw { zone: 3, host_url: Some("https://example.test/x.exe".into()), referrer_url: None });
        let v = assess(f);
        assert_eq!(v.level, Level::Suspicious);
        // Same file found locally (no origin) is at least Caution.
        let v2 = assess(facts("tool.exe", &pe(".text"), SigVerdict::Unsigned));
        assert_eq!(v2.level, Level::Caution);
    }

    #[test]
    fn trusted_signed_program_is_clean() {
        let mut f = facts("setup.exe", &pe(".text"), SigVerdict::Valid);
        f.signer = "CN=Valve Corp., O=Valve Corp., L=Bellevue".into();
        f.in_downloads = true;
        assert_eq!(assess(f).level, Level::Clean);
    }

    #[test]
    fn disguised_names_are_flagged() {
        assert!(name_flags("invoice.pdf.exe", true).0 >= 60);
        assert!(name_flags("photo\u{202E}gpj.exe", true).0 >= 70);
        assert!(name_flags("document.pdf      .scr", true).0 >= 30);
        assert!(name_flags("report.pdf", true).0 >= 55); // MZ content behind .pdf
        assert_eq!(name_flags("setup-1.2.3.exe", true).0, 0);
        let v = assess(facts("song.mp3.exe", &pe(".text"), SigVerdict::Valid));
        assert!(v.level >= Level::Suspicious);
    }

    #[test]
    fn impersonation_and_packers() {
        let mut f = facts("NvidiaUpdate.exe", &pe("UPX0"), SigVerdict::Unsigned);
        f.company = "NVIDIA Corporation".into();
        let v = assess(f);
        assert_eq!(v.pe.as_ref().and_then(|p| p.packer.clone()).as_deref(), Some("UPX"));
        assert!(v.level >= Level::Suspicious);
        assert!(v.reasons.iter().any(|r| r.text.contains("Claims to be made by")));
        assert_eq!(claimed_vendor("Hamdan Trading"), None);
        assert_eq!(claimed_vendor("Advanced Micro Devices, Inc."), Some("advanced micro devices"));
    }

    #[test]
    fn signer_matching_uses_cn_prefix() {
        assert!(is_trusted_signer("CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond"));
        assert!(!is_trusted_signer("CN=Totally Legit LLC, O=Microsoft Corporation"));
        assert!(!is_trusted_signer(""));
    }

    #[test]
    fn zone_identifier_parses() {
        let m = parse_zone_identifier("[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://a.test/\r\nHostUrl=https://a.test/f.exe\r\n").unwrap();
        assert_eq!(m.zone, 3);
        assert_eq!(m.host_url.as_deref(), Some("https://a.test/f.exe"));
        assert!(parse_zone_identifier("[ZoneTransfer]\r\n").is_none());
    }

    #[test]
    fn mpcmdrun_threat_listing_parses() {
        let out = "Scan starting...\r\nScan finished.\r\n----- Threat information -----\r\nThreat                  : Virus:DOS/EICAR_Test_File\r\nResources               : 1 total\r\n";
        assert_eq!(parse_mpcmdrun_threats(out), vec!["Virus:DOS/EICAR_Test_File".to_string()]);
    }

    // Build a tiny stored ZIP with the given (name, encrypted) entries.
    fn zip(entries: &[(&str, bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, enc) in entries {
            let off = out.len() as u32;
            out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04]);
            out.extend_from_slice(&[0u8; 22]);
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            let mut h = vec![0x50, 0x4B, 0x01, 0x02, 0, 0, 0, 0];
            h.extend_from_slice(&(if *enc { 1u16 } else { 0 }).to_le_bytes());
            h.extend_from_slice(&[0u8; 18]);
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&[0u8; 12]);
            h.extend_from_slice(&off.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            cd.extend_from_slice(&h);
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn zip_index_flags_hidden_programs() {
        let z = zip(&[("readme.txt", false), ("docs/", false), ("payload.exe", true), ("Invoice.pdf.lnk", false)]);
        let len = z.len() as u64;
        let a = zip_index(&mut std::io::Cursor::new(z), len).unwrap();
        assert_eq!(a.entries, 3);
        assert_eq!(a.runnable, 2);
        assert_eq!(a.encrypted_runnable, 1);
        assert_eq!(a.flagged, vec!["Invoice.pdf.lnk".to_string()]);

        let mut f = facts("files.zip", b"PK\x03\x04", SigVerdict::NotSignable);
        f.bytes.archive = Some(a);
        assert!(assess(f).level >= Level::Suspicious);

        let clean = zip(&[("a.txt", false), ("b.png", false)]);
        let len = clean.len() as u64;
        let a = zip_index(&mut std::io::Cursor::new(clean), len).unwrap();
        let mut f = facts("pics.zip", b"PK\x03\x04", SigVerdict::NotSignable);
        f.bytes.archive = Some(a);
        assert_eq!(assess(f).level, Level::Clean);
    }

    #[test]
    fn scripts_from_the_internet_warn() {
        let mut f = facts("update.vbs", b"WScript.Echo 1", SigVerdict::NotSignable);
        f.in_downloads = true;
        assert!(assess(f).level >= Level::Suspicious);
        let mut f = facts("x.ps1", b"Write-Host hi", SigVerdict::Unsigned);
        f.amsi = Engine::Detected { threats: vec!["flagged".into()] };
        assert_eq!(assess(f).level, Level::Malicious);
    }
}
