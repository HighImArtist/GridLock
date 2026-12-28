//! The layered verdict for one file, ported from the legacy `verdict.rs`.
//! Shared by the EXE Interceptor and the manual file scan so both agree. No
//! single check catches everything, so the verdict stacks independent signals
//! and explains each one:
//!
//!   1. Antivirus engine  Defender (MpCmdRun, report-only) plus AMSI for
//!      scripts on Windows; ClamAV on Linux when installed.
//!   2. Origin            Mark-of-the-Web on Windows; the `user.xdg.origin.url`
//!      attribute browsers and KIO write on Linux.
//!   3. Identity          Authenticode + publisher on Windows; on both, a
//!      SHA-256 match against the publisher's checksum.
//!   4. Disguise          Double extensions, right-to-left override characters,
//!      padding, a program behind a document extension.
//!   5. Structure         PE packers, entropy, ZIP contents (nothing extracted).
//!   6. Reputation        VirusTotal hash lookup when the user added a key.
//!
//! Policy: an engine detection is Malicious. Code that nobody vouches for
//! (unsigned, no matching checksum, no clean reputation) from the internet is
//! never reported as safe. Nothing here runs, unpacks or executes the file.
use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};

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

// File kinds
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

pub(crate) fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.trim().to_ascii_lowercase()).unwrap_or_default()
}

pub fn kind_of(ext: &str) -> Kind {
    match ext {
        "exe" | "dll" | "sys" | "scr" | "com" | "pif" | "cpl" | "ocx" => Kind::Program,
        "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" => Kind::Installer,
        "bat" | "cmd" | "ps1" | "psm1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "hta" | "reg" => Kind::Script,
        "appimage" | "run" => Kind::Program,
        "deb" | "rpm" | "flatpakref" | "flatpak" | "snap" => Kind::Installer,
        "sh" | "bash" => Kind::Script,
        "lnk" | "url" | "desktop" => Kind::Shortcut,
        "iso" | "img" | "vhd" | "vhdx" => Kind::DiskImage,
        "zip" | "rar" | "7z" | "cab" | "gz" | "tar" | "tgz" | "xz" | "bz2" | "zst" => Kind::Archive,
        "jar" => Kind::Java,
        _ => Kind::Other,
    }
}

/// Extensions the interceptor watches. Everything a download can use to run
/// code on double-click, plus the containers that commonly carry it.
#[cfg(windows)]
pub const WATCHED_EXTS: &[&str] = &[
    "exe",
    "dll",
    "scr",
    "com",
    "pif",
    "cpl",
    "msi",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "reg",
    "lnk",
    "url",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "zip",
    "rar",
    "7z",
    "cab",
    "jar",
];
/// Linux: what a download can run (AppImages, installers, scripts, desktop
/// entries) plus Windows programs meant for Wine, and the usual containers.
/// Extension-less ELF files are caught by their magic bytes instead.
#[cfg(not(windows))]
pub const WATCHED_EXTS: &[&str] = &[
    "appimage",
    "run",
    "sh",
    "bash",
    "deb",
    "rpm",
    "flatpakref",
    "desktop",
    "jar",
    "exe",
    "msi",
    "bat",
    "cmd",
    "ps1",
    "lnk",
    "iso",
    "img",
    "zip",
    "rar",
    "7z",
    "tar",
    "gz",
    "tgz",
    "xz",
    "bz2",
    "zst",
];

/// Types that legitimate downloads almost never use; seeing one from the
/// internet is itself a warning sign.
fn rarely_legit(ext: &str) -> bool {
    matches!(ext, "scr" | "pif" | "com" | "cpl" | "hta" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "lnk" | "desktop")
}

pub(crate) fn is_runnable(ext: &str) -> bool {
    matches!(kind_of(ext), Kind::Program | Kind::Installer | Kind::Script | Kind::Shortcut | Kind::Java)
}

// Extensions a disguised program pretends to be.
const DECOY_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "csv", "jpg", "jpeg", "png", "gif", "bmp", "webp", "mp3", "mp4",
    "mkv", "avi", "mov", "wav", "zip", "rar", "7z", "html",
];

// Disguise checks on the file NAME
// Bidi controls let "invoice<U+202E>fdp.exe" render as "invoiceexe.pdf".
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// (score, reasons) for the name alone.
pub fn name_flags(name: &str, content_is_exe: bool) -> (i32, Vec<Reason>) {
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
            out.push(reason("bad", format!("Double extension: looks like a .{inner} but is really a .{ext} that runs code")));
        }
    }

    // "document.pdf              .exe" pushes the real extension out of view.
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    if stem.contains("    ") || stem.ends_with("  ") || stem.contains("___________") {
        score += 30;
        out.push(reason("warn", "File name is padded to push the real extension out of view"));
    }

    // A program wearing a non-program extension (an ELF without any extension
    // is normal on Linux and doesn't count).
    if content_is_exe && !ext.is_empty() && !matches!(kind_of(&ext), Kind::Program | Kind::Installer) {
        if DECOY_EXTS.contains(&ext.as_str()) {
            score += 55;
            out.push(reason("bad", format!("This is a program disguised with a .{ext} extension")));
        } else {
            score += 20;
            out.push(reason("warn", "This is a program with an unusual extension"));
        }
    }
    (score, out)
}

// Mark-of-the-Web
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

pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&u);
    }
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(b).into_owned()
}

pub fn zone_name(z: u32) -> &'static str {
    match z {
        0 => "this computer",
        1 => "local network",
        2 => "trusted sites",
        3 => "the internet",
        4 => "a restricted site",
        _ => "unknown zone",
    }
}

// PE structure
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

// ZIP index (central directory only — nothing is extracted)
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
    while p + 46 <= cd.len() && info.entries < total.clamp(1, 100_000) {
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

// Signature (shared by interceptor + manual scan)
#[derive(Clone, Debug, PartialEq)]
pub enum SigVerdict {
    Valid,
    Unsigned,
    NotSignable, // SIP can't parse it — malformed/truncated PE or unknown format
    Tampered,
    Revoked,
    Untrusted(&'static str),
    /// Windows signatures can't be verified on this OS.
    #[cfg_attr(windows, allow(dead_code))]
    Unchecked,
    Failed(String),
}

const TRUSTED_SIGNERS: &[&str] = &[
    "microsoft corporation",
    "microsoft windows",
    "google llc",
    "google inc",
    "apple inc",
    "amazon.com services",
    "mozilla corporation",
    "intel corporation",
    "nvidia corporation",
    "advanced micro devices",
    "valve corp",
    "adobe inc",
    "adobe systems",
    "oracle america",
    "dell inc",
    "hp inc",
    "lenovo",
    "canonical",
    "discord inc",
    "epic games",
    "riot games",
    "blizzard entertainment",
    "electronic arts",
    "ubisoft",
    "spotify",
    "zoom video",
    "logitech",
    "razer usa",
    "corsair memory",
    "steelseries",
    "asustek computer",
    "micro-star international",
    "gigabyte technology",
    "realtek semiconductor",
    "qualcomm",
    "github",
    "jetbrains",
    "docker inc",
    "obs project",
    "videolan",
    "notepad++",
    "7-zip",
    "brave software",
    "opera norway",
    "proton ag",
    "bitwarden inc",
];

// Vendors malware most often pretends to be (VERSIONINFO CompanyName).
const IMPERSONATED: &[&str] = &[
    "microsoft",
    "google",
    "nvidia",
    "advanced micro devices",
    "amd",
    "intel",
    "valve",
    "steam",
    "discord",
    "mozilla",
    "apple",
    "adobe",
    "epic games",
    "riot games",
    "roblox",
    "electronic arts",
    "ubisoft",
    "spotify",
    "zoom",
    "logitech",
    "razer",
    "realtek",
];

pub fn signer_cn(subject: &str) -> String {
    subject.split(',').find_map(|p| p.trim().strip_prefix("CN=")).unwrap_or(subject).trim().trim_matches('"').to_string()
}

pub fn is_trusted_signer(subject: &str) -> bool {
    let cn = signer_cn(subject).to_ascii_lowercase();
    !cn.is_empty() && TRUSTED_SIGNERS.iter().any(|s| cn.starts_with(s))
}

fn claimed_vendor(company: &str) -> Option<&'static str> {
    let c = company.to_ascii_lowercase();
    IMPERSONATED.iter().copied().find(|v| {
        // Whole-word match so "amd" doesn't hit "Hamdan Ltd".
        c.split(|ch: char| !ch.is_ascii_alphanumeric()).collect::<Vec<_>>().windows(v.split(' ').count()).any(|w| w.join(" ") == *v)
    })
}

// Antivirus engine results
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

pub(crate) fn is_script_ext(ext: &str) -> bool {
    matches!(ext, "bat" | "cmd" | "ps1" | "psm1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "hta")
}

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
    let archive = if head.starts_with(b"PK\x03\x04") || ext == "zip" { zip_index(file, total) } else { None };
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

// The verdict
/// VirusTotal answer for one hash (see `vt.rs`).
pub enum VtResult {
    Found { malicious: u32, suspicious: u32, total: u32 },
    NotFound,
    RateLimited,
    Unavailable,
}

// Publisher checksum
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Checksum {
    None,
    Match { source: String },
    Mismatch { source: String },
}

/// A SHA-256 as 64 hex characters (lowercased), or None.
pub fn parse_sha256(s: &str) -> Option<String> {
    let t = s.trim();
    let t = t.strip_prefix("sha256:").or_else(|| t.strip_prefix("SHA256:")).unwrap_or(t).trim();
    (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_ascii_lowercase())
}

/// The hash a checksum list gives for `name`: `<hash>  name`, `<hash> *name`,
/// BSD style `SHA256 (name) = <hash>`, or a single bare hash when the list is
/// named after the file itself (`name.sha256`).
pub fn sha256_from_list(text: &str, name: &str, single_file: bool) -> Option<String> {
    let mut bare = Vec::new();
    for line in text.lines().take(10_000) {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("SHA256 (")
            && let Some((n, h)) = rest.split_once(") = ")
        {
            if n == name {
                return parse_sha256(h);
            }
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let (Some(h), rest) = (parts.next(), parts.next()) else { continue };
        let Some(h) = parse_sha256(h) else { continue };
        match rest.map(|r| r.trim().trim_start_matches('*')) {
            Some(n) if !n.is_empty() => {
                if n == name || n.rsplit('/').next() == Some(name) {
                    return Some(h);
                }
            }
            _ => bare.push(h),
        }
    }
    (single_file && bare.len() == 1).then(|| bare.remove(0))
}

/// Compare the file's hash with the one the user pasted, else with a checksum
/// file the publisher shipped next to it (`name.sha256`, `SHA256SUMS`).
pub fn check_sum(path: &std::path::Path, sha256: &str, expected: Option<&str>) -> Checksum {
    if sha256.is_empty() {
        return Checksum::None;
    }
    let verdict = |want: &str, source: String| {
        if want.eq_ignore_ascii_case(sha256) { Checksum::Match { source } } else { Checksum::Mismatch { source } }
    };
    if let Some(e) = expected.and_then(parse_sha256) {
        return verdict(&e, "the checksum you entered".into());
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return Checksum::None };
    let own = [format!("{name}.sha256"), format!("{name}.sha256sum"), format!("{name}.sha256.txt")];
    let lists = ["SHA256SUMS", "SHA256SUMS.txt", "sha256sums.txt", "sha256sum.txt", "CHECKSUMS.sha256"];
    for (file, single) in own.iter().map(|f| (f.as_str(), true)).chain(lists.iter().map(|f| (*f, false))) {
        let p = dir.join(file);
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if !m.is_file() || m.len() > 1024 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        if let Some(h) = sha256_from_list(&text, name, single) {
            return verdict(&h, format!("{file} next to it"));
        }
    }
    Checksum::None
}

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
    /// Antivirus engine name shown with the result ("Microsoft Defender", "ClamAV").
    pub engine_name: &'static str,
    pub defender: Engine,
    pub amsi: Engine,
    pub checksum: Checksum,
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
    pub engine_name: &'static str,
    pub defender: Engine,
    pub amsi: Engine,
    pub checksum: Checksum,
    pub motw: Option<Motw>,
    /// Arrived in a watched download folder (counts as internet even before
    /// the browser has written its Mark-of-the-Web).
    pub in_downloads: bool,
    pub vt: VtResult,
    pub whitelisted: bool,
}

pub fn assess(f: Facts) -> Verdict {
    let ext = ext_of(&f.name);
    let kind = kind_of(&ext);
    let pe = parse_pe(&f.bytes.head);
    let is_pe = pe.is_some();
    let is_elf = f.bytes.head.starts_with(b"\x7fELF");
    let executable = is_pe || is_elf || matches!(kind, Kind::Program | Kind::Installer);
    let signed = f.sig == SigVerdict::Valid;
    let file = Subject {
        internet: f.motw.as_ref().is_some_and(|m| m.zone >= 3) || f.in_downloads,
        checksum_ok: matches!(f.checksum, Checksum::Match { .. }),
        signer: signer_cn(&f.signer),
        ext,
        kind,
        is_pe,
        is_elf,
        executable,
        signed,
    };
    let mut t = Tally::default();
    engines(&mut t, &f, &file);
    origin(&mut t, &f);
    checksum(&mut t, &f);
    signature(&mut t, &f, &file);
    claimed_company(&mut t, &f, &file);
    let (name_score, name_reasons) = name_flags(&f.name, file.is_pe || file.is_elf);
    t.score += name_score;
    t.reasons.extend(name_reasons);
    disguise(&mut t, &file);
    structure(&mut t, &f, &file, pe.as_ref());
    let vt = reputation(&mut t, &f, &file);
    if f.whitelisted {
        t.score -= 100;
        t.reasons.push(reason("good", "On your trusted-files list"));
    }

    let level = level_of(&mut t, &file, &vt, name_score, f.whitelisted);
    let score = match level {
        Level::Malicious => t.score.max(90),
        Level::Suspicious => t.score.clamp(50, 89),
        Level::Caution => t.score.clamp(20, 49),
        Level::Clean => t.score.clamp(0, 19),
    };
    let headline = match level {
        Level::Malicious => "Malicious — do not open this file",
        Level::Suspicious => "Suspicious — don't open it unless you trust the source",
        Level::Caution => "Use caution",
        Level::Clean => "No threats found",
    }
    .to_string();
    // Bad first, then warn, good, info — the UI shows them in this order.
    let rank = |t: &str| match t {
        "bad" => 0,
        "warn" => 1,
        "good" => 2,
        _ => 3,
    };
    t.reasons.sort_by_key(|r| rank(r.tone));

    Verdict {
        ok: true,
        level,
        score,
        headline,
        reasons: t.reasons,
        path: f.path,
        name: f.name,
        kind: file.kind,
        size: f.bytes.size,
        sha256: f.bytes.sha256,
        entropy: (f.bytes.entropy * 100.0).round() / 100.0,
        signature: signature_label(&f.sig),
        trusted_signer: file.signed && is_trusted_signer(&f.signer),
        signer: file.signer,
        signed: file.signed,
        engine_name: f.engine_name,
        defender: f.defender,
        amsi: f.amsi,
        checksum: f.checksum,
        motw: f.motw,
        internet: file.internet,
        vt_status: vt.status,
        vt_malicious: vt.malicious,
        vt_total: vt.total,
        pe,
        archive: f.bytes.archive,
    }
}
/// The running score and why, as the checks add to them.
#[derive(Default)]
struct Tally {
    score: i32,
    reasons: Vec<Reason>,
    hard_malicious: bool,
}

/// What is known about the file before any check weighs in.
struct Subject {
    ext: String,
    kind: Kind,
    is_pe: bool,
    is_elf: bool,
    executable: bool,
    signed: bool,
    checksum_ok: bool,
    /// Marked as downloaded, or sitting in the downloads folder.
    internet: bool,
    signer: String,
}

fn engines(t: &mut Tally, f: &Facts, file: &Subject) {
    let engine = f.engine_name;
    match &f.defender {
        Engine::Detected { threats } => {
            t.hard_malicious = true;
            t.reasons.push(reason("bad", format!("{engine} detected: {}", threats.join(", "))));
        }
        Engine::Clean => t.reasons.push(reason(
            "good",
            if file.kind == Kind::Archive {
                format!("{engine}: no threats (archive contents included)")
            } else {
                format!("{engine}: no known threats")
            },
        )),
        Engine::Unavailable { error } => {
            if file.executable || is_runnable(&file.ext) {
                t.score += 10;
            }
            t.reasons.push(reason("warn", format!("Antivirus scan unavailable — {error}. This verdict relies on the other checks only.")));
        }
        Engine::Skipped => {}
    }
    match &f.amsi {
        Engine::Detected { threats } => {
            t.hard_malicious = true;
            t.reasons.push(reason("bad", threats.join(", ")));
        }
        Engine::Clean => t.reasons.push(reason("good", "Script content passed the antivirus script scan (AMSI)")),
        _ => {}
    }
}

fn origin(t: &mut Tally, f: &Facts) {
    if let Some(m) = &f.motw {
        let from = m.host_url.as_deref().or(m.referrer_url.as_deref());
        let text = match from {
            Some(u) => format!("Downloaded from {} ({})", zone_name(m.zone), u),
            None => format!("Marked as coming from {}", zone_name(m.zone)),
        };
        if m.zone == 4 {
            t.score += 25;
            t.reasons.push(reason("warn", text + " — a site the system treats as restricted"));
        } else {
            t.reasons.push(reason("info", text));
        }
    } else if f.in_downloads {
        t.reasons.push(reason("info", "New file in your downloads"));
    }
}

fn checksum(t: &mut Tally, f: &Facts) {
    match &f.checksum {
        Checksum::Match { source } => {
            t.score -= 25;
            t.reasons.push(reason("good", format!("SHA-256 matches the publisher's checksum ({source})")));
        }
        Checksum::Mismatch { source } => {
            t.score += 60;
            t.reasons.push(reason(
                "bad",
                format!("SHA-256 does NOT match the publisher's checksum ({source}) — the file is damaged or not the one they released"),
            ));
        }
        Checksum::None => {}
    }
}

fn signature(t: &mut Tally, f: &Facts, file: &Subject) {
    let cn = &file.signer;
    match &f.sig {
        SigVerdict::Valid => {
            if is_trusted_signer(&f.signer) {
                t.score -= 50;
                t.reasons.push(reason("good", format!("Signed by {cn}, a well-known publisher")));
            } else {
                t.score -= 25;
                t.reasons.push(reason("good", format!("Validly signed by {}", if cn.is_empty() { "a verified publisher" } else { cn })));
            }
        }
        SigVerdict::Tampered => {
            t.hard_malicious = true;
            t.reasons.push(reason("bad", "Its digital signature is broken — the file was modified after it was signed"));
        }
        SigVerdict::Revoked => {
            t.hard_malicious = true;
            t.reasons.push(reason("bad", "Signed with a certificate that has been revoked or explicitly distrusted"));
        }
        SigVerdict::Untrusted(why) => {
            t.score += 30;
            t.reasons.push(reason("warn", format!("Signature is not trustworthy ({why})")));
        }
        SigVerdict::Unsigned | SigVerdict::NotSignable | SigVerdict::Failed(_) if file.executable && !file.checksum_ok => {
            t.score += 25;
            t.reasons.push(reason("warn", "Not digitally signed — nobody vouches for who made it"));
        }
        SigVerdict::Unchecked if file.executable && !file.checksum_ok => {
            t.score += 25;
            t.reasons.push(reason("warn", if file.is_pe {
                "Windows signature can't be checked on Linux, and no publisher checksum was found — nobody vouches for who made it"
            } else {
                "No signature or publisher checksum — nobody vouches for who made it. Paste the checksum from the download page to verify it."
            }));
        }
        _ => {}
    }
}

/// A company name in the file that its signature does not back up.
fn claimed_company(t: &mut Tally, f: &Facts, file: &Subject) {
    if file.executable
        && !f.company.trim().is_empty()
        && let Some(v) = claimed_vendor(&f.company)
    {
        let signer_lc = file.signer.to_ascii_lowercase();
        let first = v.split(' ').next().unwrap_or(v);
        if !file.signed {
            t.score += 45;
            t.reasons.push(reason("bad", format!("Claims to be made by \"{}\" but is not signed by them", f.company.trim())));
        } else if !signer_lc.contains(first)
            && !(v == "steam" && signer_lc.contains("valve"))
            && !(v == "amd" && signer_lc.contains("advanced micro"))
        {
            t.score += 30;
            t.reasons.push(reason("warn", format!("Claims to be made by \"{}\" but is signed by {}", f.company.trim(), file.signer)));
        }
    }
}

fn disguise(t: &mut Tally, file: &Subject) {
    if rarely_legit(&file.ext) {
        t.score += if file.internet { 35 } else { 15 };
        t.reasons.push(reason("warn", format!(".{} files run code and are rarely used by legitimate downloads", file.ext)));
    } else if matches!(file.ext.as_str(), "bat" | "cmd" | "ps1" | "psm1" | "reg") && file.internet {
        t.score += 15;
        t.reasons.push(reason("warn", format!("Downloaded .{} script — it can change your system when opened", file.ext)));
    }
    if matches!(file.ext.as_str(), "vbe" | "jse") {
        t.score += 20;
        t.reasons.push(reason("warn", "Encoded script — its contents are deliberately hidden"));
    }
    if file.kind == Kind::DiskImage && file.internet {
        t.score += 10;
        t.reasons.push(reason(
            "warn",
            "Disk image from the internet — files inside may not carry the download warning. Scan what's inside before running it.",
        ));
    }
}

fn structure(t: &mut Tally, f: &Facts, file: &Subject, pe: Option<&PeInfo>) {
    if let Some(p) = pe {
        if let Some(packer) = &p.packer {
            if !file.signed {
                t.score += 20;
                t.reasons.push(reason("warn", format!("Packed with {packer} — hides its code from inspection")));
            } else {
                t.reasons.push(reason("info", format!("Packed with {packer}")));
            }
        } else if f.bytes.entropy > 7.2 && !file.signed && !matches!(file.kind, Kind::Installer) {
            t.score += 10;
            t.reasons.push(reason("info", format!("Very high entropy ({:.2}) — compressed or encrypted contents", f.bytes.entropy)));
        }
        if f.bytes.tail.windows(8).any(|w| w == b"MEI\x0C\x0B\x0A\x0B\x0E") {
            t.reasons.push(reason("info", "Python program bundled with PyInstaller"));
        }
        if p.dll && f.in_downloads {
            t.score += 5;
            t.reasons.push(reason("info", "A DLL in your downloads — these normally ship inside installers"));
        }
    }
    if let Some(a) = &f.bytes.archive {
        if a.encrypted_runnable > 0 {
            t.score += 40;
            t.reasons.push(reason("bad", format!(
                "Password-protected archive with {} program/script file(s) — antivirus can't see inside; a classic way to smuggle malware",
                a.encrypted_runnable
            )));
        } else if a.encrypted > 0 {
            t.score += 10;
            t.reasons.push(reason("warn", "Password-protected archive — antivirus can't check its contents"));
        }
        if !a.flagged.is_empty() {
            t.score += 40;
            t.reasons.push(reason("bad", format!("Archive contains disguised or risky files: {}", a.flagged.join(", "))));
        }
        if a.runnable > 0 && a.flagged.is_empty() && a.encrypted_runnable == 0 {
            t.reasons.push(reason("info", format!("Archive holds {} of {} file(s) that can run code", a.runnable, a.entries)));
        }
        if a.nested > 0 {
            t.reasons.push(reason("info", format!("{} nested archive(s)/disk image(s) inside", a.nested)));
        }
    }
}

#[derive(Default)]
struct Reputation {
    status: &'static str,
    malicious: u32,
    total: u32,
    clean: bool,
}

/// What VirusTotal knows about the file.
fn reputation(t: &mut Tally, f: &Facts, file: &Subject) -> Reputation {
    let mut vt = Reputation { status: "unavailable", ..Reputation::default() };
    match f.vt {
        VtResult::Found { malicious, suspicious, total } => {
            vt.status = "found";
            vt.malicious = malicious + suspicious;
            vt.total = total;
            if malicious >= 3 {
                t.hard_malicious = true;
                t.reasons.push(reason("bad", format!("VirusTotal: {malicious} of {total} engines say it is malicious")));
            } else if vt.malicious > 0 {
                t.score += 40;
                t.reasons.push(reason("warn", format!("VirusTotal: {} of {total} engines flagged it", vt.malicious)));
            } else if total >= 40 {
                vt.clean = true;
                t.score -= 15;
                t.reasons.push(reason("good", format!("VirusTotal: known file, clean on {total} engines")));
            }
        }
        VtResult::NotFound => {
            vt.status = "unknown";
            if file.executable && !file.signed {
                t.score += 10;
            }
            t.reasons.push(reason("info", "VirusTotal has never seen this file"));
        }
        VtResult::RateLimited => {
            vt.status = "rate_limited";
            t.reasons.push(reason("info", "VirusTotal skipped (free-tier limit of 4 lookups/min)"));
        }
        VtResult::Unavailable => {}
    }
    vt
}

/// The score thresholds, and the floors no score can talk its way under.
fn level_of(t: &mut Tally, file: &Subject, vt: &Reputation, name_score: i32, whitelisted: bool) -> Level {
    let mut level = if t.hard_malicious {
        Level::Malicious
    } else if t.score >= 50 {
        Level::Suspicious
    } else if t.score >= 20 {
        Level::Caution
    } else {
        Level::Clean
    };
    // A disguised name is deception, whoever signed it.
    if !t.hard_malicious && name_score >= 55 && level < Level::Suspicious {
        level = Level::Suspicious;
    }
    if !t.hard_malicious && !whitelisted {
        let runs_code = file.executable || rarely_legit(&file.ext);
        if runs_code && !file.signed && !file.checksum_ok && !vt.clean {
            // The floor: unsigned code nobody vouches for is never "safe".
            let floor = if file.internet { Level::Suspicious } else { Level::Caution };
            if level < floor {
                level = floor;
                if file.internet {
                    t.reasons.push(reason("warn", "Unsigned program from the internet with no reputation — this is how most malware arrives. Only run it if you fully trust where it came from."));
                }
            }
        }
    }
    level
}

fn signature_label(sig: &SigVerdict) -> String {
    match sig {
        SigVerdict::Valid => "valid".into(),
        SigVerdict::Unsigned => "unsigned".into(),
        SigVerdict::NotSignable => "not signable".into(),
        SigVerdict::Tampered => "tampered".into(),
        SigVerdict::Revoked => "revoked".into(),
        SigVerdict::Untrusted(w) => format!("untrusted ({w})"),
        SigVerdict::Failed(c) => format!("check failed ({c})"),
        SigVerdict::Unchecked => "not checked on this system".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            engine_name: "Microsoft Defender",
            defender: Engine::Clean,
            amsi: Engine::Skipped,
            checksum: Checksum::None,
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
        let m =
            parse_zone_identifier("[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://a.test/\r\nHostUrl=https://a.test/f.exe\r\n").unwrap();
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

    #[test]
    fn linux_programs_and_checksums() {
        // An AppImage from the internet with no checksum is Suspicious; the
        // publisher's checksum vouches for it; a mismatch is flagged.
        let elf = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
        let mut f = facts("tool.AppImage", &elf, SigVerdict::Unchecked);
        f.engine_name = "ClamAV";
        f.in_downloads = true;
        assert_eq!(assess(f).level, Level::Suspicious);
        let mut f = facts("tool.AppImage", &elf, SigVerdict::Unchecked);
        f.in_downloads = true;
        f.checksum = Checksum::Match { source: "SHA256SUMS next to it".into() };
        assert_eq!(assess(f).level, Level::Clean);
        let mut f = facts("tool.AppImage", &elf, SigVerdict::Unchecked);
        f.checksum = Checksum::Mismatch { source: "the checksum you entered".into() };
        assert!(assess(f).level >= Level::Suspicious);
        // An extension-less ELF is normal; an ELF behind .pdf is a disguise.
        assert_eq!(name_flags("mytool", true).0, 0);
        assert!(name_flags("invoice.pdf", true).0 >= 55);
        let mut f = facts("open-me.desktop", b"[Desktop Entry]", SigVerdict::NotSignable);
        f.in_downloads = true;
        assert!(assess(f).level >= Level::Suspicious);
    }

    #[test]
    fn checksum_lists_parse() {
        let h = "a".repeat(64);
        assert_eq!(sha256_from_list(&format!("{h}  tool.AppImage\n"), "tool.AppImage", false), Some(h.clone()));
        assert_eq!(sha256_from_list(&format!("{h} *dist/tool.AppImage\n"), "tool.AppImage", false), Some(h.clone()));
        assert_eq!(sha256_from_list(&format!("SHA256 (tool.AppImage) = {h}\n"), "tool.AppImage", false), Some(h.clone()));
        assert_eq!(sha256_from_list(&format!("{h}\n"), "tool.AppImage", true), Some(h.clone()));
        assert_eq!(sha256_from_list(&format!("{h}\n"), "tool.AppImage", false), None);
        assert_eq!(sha256_from_list(&format!("{h}  other.bin\n"), "tool.AppImage", false), None);
        assert_eq!(parse_sha256(&format!("sha256:{}", "B".repeat(64))), Some("b".repeat(64)));
        assert_eq!(parse_sha256("xyz"), None);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.bin");
        std::fs::write(&file, b"x").unwrap();
        std::fs::write(dir.path().join("SHA256SUMS"), format!("{h}  t.bin\n")).unwrap();
        assert_eq!(check_sum(&file, &h, None), Checksum::Match { source: "SHA256SUMS next to it".into() });
        assert!(matches!(check_sum(&file, &"b".repeat(64), None), Checksum::Mismatch { .. }));
        assert!(matches!(check_sum(&file, &h, Some(&"c".repeat(64))), Checksum::Mismatch { .. }));
    }
}
