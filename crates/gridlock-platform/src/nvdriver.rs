//! NVIDIA graphics driver: what is installed, what the newest one is, and the
//! update itself.
//!
//! NVIDIA's own download page uses two public look-ups: the list of cards
//! (name → series id and card id) and "the newest driver for this card on
//! this system". GridLock asks them only when the user presses Check, and
//! sends nothing but those ids and the id of the operating system.
//!
//! Windows: the installer is downloaded from NVIDIA's download servers. Before
//! it is opened, Windows has to trust its signature and the signer has to be
//! NVIDIA Corporation. NVIDIA's installer then asks its own questions.
//!
//! Linux: the driver belongs to the distribution's packages, with kernel
//! modules that match the kernel and are signed for Secure Boot. GridLock
//! upgrades exactly those packages with apt. It never runs NVIDIA's own
//! `.run` installer: that one overwrites packaged files and stops working at
//! the next kernel update.

use crate::Platform;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const PRODUCTS_URL: &str = "https://www.nvidia.com/Download/API/lookupValueSearch.aspx?TypeID=3";
const LOOKUP_URL: &str =
    "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php?func=DriverManualLookup";

/// NVIDIA's ids for the systems GridLock runs on.
pub const OS_WINDOWS_11: u32 = 135;
pub const OS_WINDOWS_10: u32 = 57;
pub const OS_LINUX: u32 = 12;

/// The largest installer GridLock will fetch (NVIDIA's are about 1 GB).
const MAX_DOWNLOAD: u64 = 4 * 1024 * 1024 * 1024;

/// One line of NVIDIA's card list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    /// Series id.
    pub psid: u32,
    /// Card id.
    pub pfid: u32,
    pub name: String,
}

/// The driver NVIDIA offers for a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Offer {
    pub version: String,
    pub date: String,
    pub url: String,
    pub size: String,
    pub details: String,
    pub name: String,
}

// ── Reading NVIDIA's answers (no network) ───────────────────

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let a = s.find(open)? + open.len();
    let b = s[a..].find(close)? + a;
    Some(&s[a..b])
}

/// NVIDIA's card list: `<LookupValue ParentID="131"><Name>…</Name><Value>1076</Value>`.
pub fn products(xml: &str) -> Vec<Product> {
    xml.split("<LookupValue ")
        .skip(1)
        .filter_map(|chunk| {
            let psid = between(chunk, "ParentID=\"", "\"")?.trim().parse().ok()?;
            let pfid = between(chunk, "<Value>", "</Value>")?.trim().parse().ok()?;
            let name = between(chunk, "<Name>", "</Name>")?.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">");
            Some(Product { psid, pfid, name: name.trim().to_string() })
        })
        .collect()
}

/// A card's name the way both sides can be compared: `NVIDIA GeForce RTX 5060
/// Ti` (driver), `GB206 [GeForce RTX 5060 Ti]` (PCI database) and `GeForce RTX
/// 5060 Ti` (NVIDIA's list) all become `geforce rtx 5060 ti`.
pub fn card_key(name: &str) -> String {
    let inner = match (name.rfind('['), name.rfind(']')) {
        (Some(a), Some(b)) if a < b => &name[a + 1..b],
        _ => name,
    };
    let lower = inner.to_lowercase();
    let mut words: Vec<&str> = lower.split_whitespace().collect();
    if words.first() == Some(&"nvidia") {
        words.remove(0);
    }
    words.join(" ")
}

/// The entries of NVIDIA's list for this card. Only the exact name counts: a
/// near miss could be a different card with a different driver. The one
/// exception is what a driver adds to a name and the list leaves out: the
/// memory size (`GeForce GTX 1060 6GB`) and `with Max-Q Design`.
pub fn find_products(list: &[Product], gpu_name: &str) -> Vec<Product> {
    let full = card_key(gpu_name);
    let plain = full.strip_suffix(" with max-q design").unwrap_or(&full);
    let plain = match plain.rsplit_once(' ') {
        Some((head, last))
            if last.strip_suffix("gb").is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|c| c.is_ascii_digit())) =>
        {
            head
        }
        _ => plain,
    };
    for want in [full.as_str(), plain] {
        let mut out: Vec<Product> = Vec::new();
        for p in list.iter().filter(|p| !want.is_empty() && card_key(&p.name) == want) {
            if !out.iter().any(|o| o.psid == p.psid && o.pfid == p.pfid) {
                out.push(p.clone());
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

/// `%20` → space. NVIDIA's answer is URL-encoded field by field.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h * 16 + l);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `620.85.02` → `[620, 85, 2]`. Empty when it is not a version number.
pub fn version_key(v: &str) -> Vec<u32> {
    let v = v.trim();
    if v.is_empty() || v.len() > 24 {
        return Vec::new();
    }
    v.split('.').map(|p| if p.len() <= 6 { p.parse::<u32>().ok() } else { None }).collect::<Option<Vec<u32>>>().unwrap_or_default()
}

/// Is `offered` newer than `installed`? `None` when one of them can't be read.
pub fn is_newer(offered: &str, installed: &str) -> Option<bool> {
    let (a, b) = (version_key(offered), version_key(installed));
    (!a.is_empty() && !b.is_empty()).then(|| a > b)
}

/// Windows writes NVIDIA's `621.47` as `32.0.16.2147` in Device Manager. This
/// gives NVIDIA's own number for either form.
pub fn nvidia_version(v: &str) -> String {
    let parts: Vec<&str> = v.trim().split('.').collect();
    if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())) {
        let digits = format!("{}{:0>4}", parts[2].chars().last().unwrap_or('0'), parts[3]);
        if digits.len() == 5 {
            return format!("{}.{}", &digits[..3], &digits[3..]);
        }
    }
    v.trim().to_string()
}

/// A download GridLock is willing to fetch: https, one of NVIDIA's download
/// servers, a plain path, the expected kind of file.
pub fn download_allowed(url: &str, ext: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let Some((host, path)) = rest.split_once('/') else { return false };
    let host_ok = host.ends_with(".download.nvidia.com") && host.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-');
    let path_ok = !path.is_empty()
        && !path.contains("..")
        && path.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'-' | b'_'))
        && path.to_ascii_lowercase().ends_with(ext);
    host_ok && path_ok
}

/// Text from NVIDIA that is only shown: printable, one line, not long.
fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect::<String>().trim().to_string()
}

/// The `downloadInfo` of NVIDIA's first answer.
pub fn parse_offer(v: &Value) -> Result<Offer, String> {
    let info = &v["IDS"][0]["downloadInfo"];
    if !info.is_object() {
        return Err("NVIDIA lists no driver for this card on this system".into());
    }
    let field = |k: &str| percent_decode(info[k].as_str().unwrap_or_default()).trim().to_string();
    let url = field("DownloadURL");
    let mut version = field("Version");
    // Linux: "620.85" as the version, "620.85.02" in the file name.
    let longer = format!("{version}.");
    if let Some(full) =
        url.split(['/', '-']).map(|t| t.trim_end_matches(".run")).find(|t| t.starts_with(&longer) && !version_key(t).is_empty())
    {
        version = full.to_string();
    }
    if version_key(&version).is_empty() {
        return Err("NVIDIA's answer has no version number in it".into());
    }
    let details = field("DetailsURL");
    Ok(Offer {
        version,
        date: shown(&field("ReleaseDateTime")),
        url,
        size: shown(&field("DownloadURLFileSize")),
        details: if details.starts_with("https://www.nvidia.com/") { shown(&details) } else { String::new() },
        name: shown(&field("Name")),
    })
}

// ── Asking NVIDIA ───────────────────────────────────────────

fn get_text(agent: &ureq::Agent, url: &str, what: &str) -> Result<String, String> {
    let mut resp = agent.get(url).call().map_err(|e| format!("couldn't reach NVIDIA for {what}: {e}"))?;
    if resp.status().as_u16() != 200 {
        return Err(format!("NVIDIA answered {} for {what}", resp.status().as_u16()));
    }
    resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string().map_err(|e| format!("NVIDIA's {what} couldn't be read: {e}"))
}

/// NVIDIA's newest driver for the card with this name. Uses the network.
pub fn lookup(gpu_name: &str, os_id: u32) -> Result<Offer, String> {
    let agent = crate::scan::vt::https_agent(Duration::from_secs(30));
    let list = products(&get_text(&agent, PRODUCTS_URL, "the list of cards")?);
    if list.is_empty() {
        return Err("NVIDIA's list of cards came back empty".into());
    }
    let found = find_products(&list, gpu_name);
    if found.is_empty() {
        return Err(format!(
            "\"{gpu_name}\" is not on NVIDIA's list of cards, so GridLock can't tell which driver fits. Pick it by hand on nvidia.com/drivers."
        ));
    }
    let mut best: Option<Offer> = None;
    let mut last_err = String::new();
    for p in found.iter().take(3) {
        let url = if os_id == OS_LINUX {
            format!("{LOOKUP_URL}&psid={}&pfid={}&osID={os_id}&languageCode=1033&numberOfResults=1", p.psid, p.pfid)
        } else {
            // Game Ready (not Studio), finished (not beta), tested by Microsoft, the modern "DCH" kind.
            format!(
                "{LOOKUP_URL}&psid={}&pfid={}&osID={os_id}&languageCode=1033&dch=1&upCRD=0&isWHQL=1&beta=0&numberOfResults=1",
                p.psid, p.pfid
            )
        };
        let offer = get_text(&agent, &url, "the newest driver")
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|_| "NVIDIA's answer was not readable".to_string()))
            .and_then(|v| parse_offer(&v));
        match offer {
            Ok(o) if best.as_ref().is_none_or(|b| is_newer(&o.version, &b.version) == Some(true)) => best = Some(o),
            Ok(_) => {}
            Err(e) => last_err = e,
        }
    }
    best.ok_or(last_err)
}

/// NVIDIA's id for this system.
pub fn this_os() -> u32 {
    #[cfg(windows)]
    {
        if crate::windows::amd::os_build().0 >= 22000 { OS_WINDOWS_11 } else { OS_WINDOWS_10 }
    }
    #[cfg(not(windows))]
    {
        OS_LINUX
    }
}

/// The NVIDIA card in this PC: its name and the driver version in use.
pub fn card(p: &Platform) -> Option<(String, Option<String>)> {
    p.gpus()
        .into_iter()
        .find(|g| g.vendor == gridlock_gpu::Vendor::Nvidia)
        .map(|g| (g.name, g.driver_version.map(|v| nvidia_version(&v)).filter(|v| !version_key(v).is_empty())))
}

/// What the Drivers page shows. `online` also asks NVIDIA for its newest.
pub fn status(p: &Platform, online: bool) -> Value {
    if p.is_simulated() {
        return simulated(online);
    }
    let Some((gpu, installed)) = card(p) else {
        return json!({ "ok": false, "error": "No NVIDIA graphics card was found in this PC." });
    };
    let mut v = json!({ "ok": true, "gpu": gpu, "installed": installed, "online": online });
    #[cfg(target_os = "linux")]
    {
        v["linux"] = linux::local();
    }
    if online {
        match lookup(&gpu, this_os()) {
            Ok(o) => {
                v["update"] = json!(installed.as_deref().and_then(|i| is_newer(&o.version, i)));
                v["latest"] = serde_json::to_value(o).unwrap_or(Value::Null);
            }
            Err(e) => v["latest_error"] = json!(e),
        }
    }
    v
}

fn simulated(online: bool) -> Value {
    let mut v = json!({ "ok": true, "gpu": "NVIDIA GeForce RTX 4070", "installed": "620.73.04", "online": online, "simulated": true });
    if cfg!(not(windows)) {
        v["linux"] = json!({
            "managed": true, "series": "nvidia-driver-620-open", "version": "620.73.04", "candidate": "620.85.02", "packages": 14,
            "upgrades": [{ "name": "nvidia-driver-620-open", "from": "620.73.04", "to": "620.85.02" }],
            "lists_age_hours": 6, "recommended": "nvidia-driver-620-open",
        });
    }
    if online {
        v["update"] = json!(true);
        v["latest"] = json!({
            "version": if cfg!(windows) { "621.47" } else { "620.85.02" },
            "date": "Tue Dec 01, 2026", "size": if cfg!(windows) { "1.04 GB" } else { "549.85 MB" },
            "name": if cfg!(windows) { "GeForce Game Ready Driver" } else { "Linux x64 (AMD64/EM64T) Display Driver" },
            "url": "", "details": "",
        });
    }
    v
}

// ── Download progress, for the page to show ─────────────────

static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);

/// (bytes so far, bytes in total) while a download runs.
pub fn progress() -> Option<(u64, u64)> {
    let total = TOTAL.load(Ordering::Relaxed);
    (total > 0).then(|| (DONE.load(Ordering::Relaxed), total))
}

/// `312 MB` / `1.04 GB`.
pub fn human(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB { format!("{:.2} GB", b / (1024.0 * MB)) } else { format!("{:.0} MB", b / MB) }
}

/// Fetch NVIDIA's installer into `dir`. The caller checks the signature; a
/// file that is already there is handed back for that same check.
pub fn download(offer: &Offer, dir: &std::path::Path, ext: &str) -> Result<std::path::PathBuf, String> {
    use std::io::{Read, Write};
    if !download_allowed(&offer.url, ext) {
        return Err("NVIDIA's answer points to a download that is not on NVIDIA's download servers. GridLock did not fetch it.".into());
    }
    let name = offer.url.rsplit('/').next().unwrap_or_default().to_string();
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make the folder {}: {e}", dir.display()))?;
    let (dest, part) = (dir.join(&name), dir.join(format!("{name}.part")));
    // Earlier downloads are a gigabyte each: keep only the one asked for.
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let path = e.path();
            let old = path != dest && path.extension().is_some_and(|x| x == "part" || format!(".{}", x.to_string_lossy()) == ext);
            if old && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    if std::fs::symlink_metadata(&dest).is_ok_and(|m| m.is_file()) {
        return Ok(dest);
    }
    let agent = crate::scan::vt::https_agent(Duration::from_secs(3 * 3600));
    let mut resp = agent.get(&offer.url).call().map_err(|e| format!("couldn't start the download from NVIDIA: {e}"))?;
    if resp.status().as_u16() != 200 {
        return Err(format!("NVIDIA's download server answered {}", resp.status().as_u16()));
    }
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    if total > MAX_DOWNLOAD {
        return Err("the download is larger than any NVIDIA driver; GridLock stopped".into());
    }
    DONE.store(0, Ordering::Relaxed);
    TOTAL.store(total.max(1), Ordering::Relaxed);
    let result = (|| {
        let mut reader = resp.body_mut().with_config().limit(MAX_DOWNLOAD).reader();
        let mut file = std::fs::File::create(&part).map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("the download stopped: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
            done += n as u64;
            DONE.store(done, Ordering::Relaxed);
        }
        file.sync_all().map_err(|e| format!("couldn't finish writing {}: {e}", part.display()))?;
        if total > 0 && done != total {
            return Err(format!("the download was cut off at {} of {}", human(done), human(total)));
        }
        std::fs::rename(&part, &dest).map_err(|e| format!("couldn't finish the download: {e}"))
    })();
    TOTAL.store(0, Ordering::Relaxed);
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| dest)
}

// ── Windows: check the signature, open the installer ────────

/// The organisation in a certificate subject (`CN=…, O=NVIDIA Corporation, …`).
pub fn signer_org(subject: &str) -> Option<&str> {
    subject.split(',').map(str::trim).find_map(|part| part.strip_prefix("O=")).map(|o| o.trim_matches('"'))
}

/// Open the file so nobody can change it, and check that Windows trusts its
/// signature and that NVIDIA signed it. The open handle is handed back: keep
/// it until the installer runs.
#[cfg(windows)]
pub fn verify_nvidia(path: &std::path::Path) -> Result<std::fs::File, String> {
    use crate::scan::verdict::SigVerdict;
    use std::io::Read;
    let file = crate::scan::engine::lock_for_read(path, 3).ok_or("the downloaded file couldn't be opened for checking")?;
    let mut head = [0u8; 2];
    let _ = (&file).read(&mut head);
    let id = crate::scan::engine::identity(path, &file, &head, "exe");
    if id.sig != SigVerdict::Valid {
        return Err(format!("Windows does not trust the signature of the downloaded file ({:?})", id.sig));
    }
    match signer_org(&id.signer) {
        Some("NVIDIA Corporation") => Ok(file),
        other => Err(format!("the downloaded file is signed by {}, not by NVIDIA Corporation", other.unwrap_or("someone unknown"))),
    }
}

/// Start a program the way a double click does. Windows shows its own
/// "allow changes" question when the program asks for administrator rights.
#[cfg(windows)]
pub fn start_program(path: &std::path::Path) -> Result<u32, String> {
    use ::windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use ::windows::Win32::System::Threading::GetProcessId;
    use ::windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use ::windows::core::PCWSTR;
    let (file, verb) = (crate::windows::wide(path), crate::windows::wide("open"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: both strings outlive the call; hProcess is closed below.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
            "you answered No to Windows' question, so nothing was installed".into()
        } else {
            format!("the installer couldn't be started: {e}")
        });
    }
    if info.hProcess.is_invalid() {
        return Ok(0);
    }
    // SAFETY: hProcess is a valid process handle because of SEE_MASK_NOCLOSEPROCESS.
    unsafe {
        let pid = GetProcessId(info.hProcess);
        let _ = CloseHandle(info.hProcess);
        Ok(pid)
    }
}

/// Where the installer is kept: `%LOCALAPPDATA%\GridLock\drivers`.
#[cfg(windows)]
pub fn download_dir() -> Result<std::path::PathBuf, String> {
    crate::user_data_dir().map(|d| d.join("drivers")).ok_or_else(|| "no per-user data folder".to_string())
}

/// The whole Windows update: look up, download, check, open.
#[cfg(windows)]
pub fn install_windows(p: &Platform) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    let Some((gpu, installed)) = card(p) else { return Response::err("No NVIDIA graphics card was found in this PC.") };
    let offer = match lookup(&gpu, this_os()) {
        Ok(o) => o,
        Err(e) => return Response::err(e),
    };
    if installed.as_deref().and_then(|i| is_newer(&offer.version, i)) == Some(false) {
        return Response::ok(
            format!("You already have NVIDIA's newest driver for this card ({}). Nothing was downloaded.", offer.version),
            json!({ "version": offer.version, "installed": installed }),
        );
    }
    let dir = match download_dir() {
        Ok(d) => d,
        Err(e) => return Response::err(e),
    };
    let path = match download(&offer, &dir, ".exe") {
        Ok(f) => f,
        Err(e) => return Response::err(e),
    };
    let lock = match verify_nvidia(&path) {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            return Response::err(format!("{e}. GridLock deleted it and did not open it."));
        }
    };
    let started = start_program(&path);
    drop(lock);
    match started {
        Ok(_) => Response::ok(
            format!(
                "NVIDIA's installer for driver {} is open. Follow its steps: the screen can go black for a few seconds while it works. Restart the PC if it asks.",
                offer.version
            ),
            json!({ "version": offer.version, "file": path.display().to_string() }),
        ),
        Err(e) => Response::err(format!("{e}. The checked download is kept at {}.", path.display())),
    }
}

// ── Linux: the distribution's packages ──────────────────────

/// One installed package: name (with `:i386` where it applies), version,
/// source package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkg {
    pub name: String,
    pub version: String,
    pub source: String,
}

/// The installed packages that make up the NVIDIA driver, from
/// `dpkg-query -W -f='${db:Status-Abbrev}\t${binary:Package}\t${Version}\t${source:Package}\n'`:
/// everything built from NVIDIA's driver source, plus the ready-made kernel
/// modules for it.
pub fn driver_packages(dpkg: &str) -> Vec<Pkg> {
    let mut out: Vec<Pkg> = dpkg
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t').map(str::trim);
            let (status, name, version, source) = (f.next()?, f.next()?, f.next()?, f.next()?);
            let ours =
                source.starts_with("nvidia-graphics-drivers") || (source.starts_with("linux-restricted-") && name.contains("nvidia"));
            let safe =
                |s: &str| !s.is_empty() && !s.starts_with('-') && s.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-:~".contains(&c));
            (status == "ii" && ours && safe(name) && safe(version)).then(|| Pkg {
                name: name.to_string(),
                version: version.to_string(),
                source: source.to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// `1:620.73.04-0ubuntu0.26.04.1` → `620.73.04`.
pub fn upstream_version(v: &str) -> &str {
    let v = v.split_once(':').map_or(v, |(_, rest)| rest);
    v.rsplit_once('-').map_or(v, |(up, _)| up)
}

/// The driver version a set of packages stands for: the newest among the
/// packages built from NVIDIA's source.
pub fn set_version(pkgs: &[Pkg]) -> Option<String> {
    pkgs.iter()
        .filter(|p| p.source.starts_with("nvidia-graphics-drivers"))
        .map(|p| upstream_version(&p.version))
        .filter(|v| !version_key(v).is_empty())
        .max_by_key(|v| version_key(v))
        .map(str::to_string)
}

/// The installed driver "series" package (`nvidia-driver-620-open`), the one
/// with the newest version when an older series was left behind.
pub fn series(pkgs: &[Pkg]) -> Option<String> {
    pkgs.iter().filter(|p| is_series_name(&p.name)).max_by_key(|p| version_key(upstream_version(&p.version))).map(|p| p.name.clone())
}

/// `nvidia-driver-620`, `nvidia-driver-620-open`, `nvidia-driver-595-server-open`.
pub fn is_series_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("nvidia-driver-") else { return false };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    (2..=4).contains(&digits) && matches!(&rest[digits..], "" | "-open" | "-server" | "-server-open")
}

/// What an upgrade did: the driver version before and after, read from the
/// packages whose version changed, and how many changed. A package left
/// behind by another version (its version is part of its name) does not
/// count.
pub fn upgraded(before: &[Pkg], after: &[Pkg]) -> Option<(String, String, usize)> {
    let changed: Vec<(&Pkg, &Pkg)> =
        after.iter().filter_map(|a| before.iter().find(|b| b.name == a.name && b.version != a.version).map(|b| (b, a))).collect();
    let newest = |versions: Vec<&str>| {
        versions.into_iter().filter(|v| !version_key(v).is_empty()).max_by_key(|v| version_key(v)).unwrap_or_default().to_string()
    };
    let drivers = || changed.iter().filter(|c| c.0.source.starts_with("nvidia-graphics-drivers"));
    let from = newest(drivers().map(|c| upstream_version(&c.0.version)).collect());
    let to = newest(drivers().map(|c| upstream_version(&c.1.version)).collect());
    (!changed.is_empty()).then_some((from, to, changed.len()))
}

/// One line of apt's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub name: String,
    /// Empty for a package that is not installed yet.
    pub from: String,
    pub to: String,
}

/// What `apt-get -s install …` says it would do: `Inst name [old] (new …)`
/// lines, and how many packages it would remove.
pub fn apt_plan(out: &str) -> (Vec<Change>, usize) {
    let mut changes = Vec::new();
    let mut removed = 0;
    for l in out.lines() {
        if l.starts_with("Remv ") {
            removed += 1;
        }
        let Some(rest) = l.strip_prefix("Inst ") else { continue };
        let Some((name, rest)) = rest.split_once(' ') else { continue };
        let from = if rest.starts_with('[') { between(rest, "[", "]").unwrap_or_default() } else { "" };
        let Some(to) = between(rest, "(", ")").and_then(|t| t.split_whitespace().next()) else { continue };
        changes.push(Change { name: name.to_string(), from: upstream_version(from).to_string(), to: upstream_version(to).to_string() });
    }
    (changes, removed)
}

/// The driver Ubuntu's `ubuntu-drivers devices` recommends for the card.
pub fn recommended(out: &str) -> Option<String> {
    out.lines()
        .filter(|l| l.trim_start().starts_with("driver") && l.trim_end().ends_with("recommended"))
        .filter_map(|l| l.split_once(':')?.1.split_whitespace().next())
        .find(|n| is_series_name(n))
        .map(str::to_string)
}

#[cfg(target_os = "linux")]
pub mod linux {
    use super::*;
    use crate::linux::actions::{tool, tool_out};

    const APT: &str = "/usr/bin/apt-get";
    const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
    const FORMAT: &str = "-f=${db:Status-Abbrev}\\t${binary:Package}\\t${Version}\\t${source:Package}\\n";

    /// The NVIDIA driver packages installed here. `None`: this is not an apt
    /// system, so the driver is not GridLock's to update.
    pub fn installed() -> Option<Vec<Pkg>> {
        if !std::path::Path::new(APT).exists() {
            return None;
        }
        tool_out(DPKG_QUERY, &["-W", FORMAT], false).ok().map(|o| driver_packages(&o))
    }

    fn upgrade_args<'a>(first: &[&'a str], pkgs: &'a [Pkg]) -> Vec<&'a str> {
        first.iter().copied().chain(pkgs.iter().map(|p| p.name.as_str())).collect()
    }

    /// Hours since the package lists were last refreshed.
    fn lists_age_hours() -> Option<u64> {
        ["/var/lib/apt/periodic/update-success-stamp", "/var/lib/apt/lists/partial", "/var/lib/apt/lists"]
            .iter()
            .find_map(|p| std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok())
            .map(|d| d.as_secs() / 3600)
    }

    /// What is installed and what the distribution offers, read without
    /// administrator rights and without the network.
    pub fn local() -> Value {
        let Some(pkgs) = installed() else { return json!({ "managed": false, "reason": "no-apt" }) };
        if pkgs.is_empty() {
            return json!({ "managed": false, "reason": "no-packages" });
        }
        // A dry run: apt works out what the upgrade would do and changes nothing.
        let plan = tool_out(APT, &upgrade_args(&["-s", "install", "--only-upgrade", "--no-remove"], &pkgs), false);
        let (changes, _) = plan.as_deref().map(apt_plan).unwrap_or_default();
        let candidate = changes
            .iter()
            .filter(|c| pkgs.iter().any(|p| p.name == c.name && p.source.starts_with("nvidia-graphics-drivers")))
            .map(|c| c.to.clone())
            .filter(|v| !version_key(v).is_empty())
            .max_by_key(|v| version_key(v));
        let rec = std::path::Path::new("/usr/bin/ubuntu-drivers")
            .exists()
            .then(|| tool_out("/usr/bin/ubuntu-drivers", &["devices"], false).ok().and_then(|o| recommended(&o)))
            .flatten();
        json!({
            "managed": true,
            "series": series(&pkgs),
            "version": set_version(&pkgs),
            "packages": pkgs.len(),
            "upgrades": changes,
            "candidate": candidate,
            "plan_error": plan.err(),
            "lists_age_hours": lists_age_hours(),
            "recommended": rec,
        })
    }

    /// The update itself, as root in the helper: refresh the package lists,
    /// then upgrade the installed NVIDIA driver packages and nothing else.
    pub fn update() -> Result<String, String> {
        let before = installed().ok_or("this system has no apt, so its NVIDIA driver is not installed from packages GridLock can update. Use your distribution's own updater.")?;
        if before.is_empty() {
            return Err("no NVIDIA driver package from your distribution is installed, so there is nothing to update. On Ubuntu the driver is installed with \"Additional Drivers\".".into());
        }
        let refreshed = tool(APT, &["update"], false).is_ok();
        // Upgrading by name marks a package as "installed by hand". Remember
        // which ones came in on their own, and put that back afterwards.
        let auto = tool_out("/usr/bin/apt-mark", &upgrade_args(&["showauto"], &before), false).unwrap_or_default();
        let auto: Vec<&str> =
            auto.lines().map(str::trim).filter(|l| before.iter().any(|p| p.name == *l || p.name.split(':').next() == Some(l))).collect();
        // --no-remove: stop instead of taking anything away.
        let run = tool(APT, &upgrade_args(&["install", "--only-upgrade", "--no-remove", "-y"], &before), false);
        if !auto.is_empty() {
            let mut args = vec!["auto"];
            args.extend(auto.iter().copied());
            let _ = tool("/usr/bin/apt-mark", &args, false);
        }
        run.map_err(|e| format!("apt could not upgrade the driver packages: {e}"))?;
        let after = installed().unwrap_or_default();
        let lists =
            if refreshed { "" } else { " The package lists could not be refreshed (no network?), so this is as of the last refresh." };
        Ok(match upgraded(&before, &after) {
            None => format!(
                "The NVIDIA driver is already the newest your distribution offers ({}). Nothing was changed.{lists}",
                set_version(&after).unwrap_or_default()
            ),
            Some((from, to, n)) => format!(
                "NVIDIA driver updated from {from} to {to} ({n} package{}). Restart the PC now: until you do, games and other programs that use the graphics card can fail to start.{lists}",
                if n == 1 { "" } else { "s" }
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?><LookupValueSearch><LookupValues><LookupValue ParentID="1"><Name>GeForce 8800 Ultra</Name><Value>8</Value></LookupValue><LookupValue ParentID="129"><Name>GeForce RTX 4070 Laptop GPU</Name><Value>1006</Value></LookupValue><LookupValue ParentID="127"><Name>GeForce RTX 4070</Name><Value>1015</Value></LookupValue><LookupValue ParentID="131"><Name>NVIDIA GeForce RTX 5060 Ti</Name><Value>1076</Value></LookupValue><LookupValue ParentID="131"><Name>NVIDIA GeForce RTX 5060</Name><Value>1078</Value></LookupValue><LookupValue ParentID="101"><Name>GeForce GTX 1060</Name><Value>817</Value></LookupValue><LookupValue ParentID="119"><Name>RTX A2000 12GB</Name><Value>1057</Value></LookupValue><LookupValue ParentID="119"><Name>RTX A2000</Name><Value>1058</Value></LookupValue><LookupValue ParentID="115"><Name>GeForce GTX 1650</Name><Value>898</Value></LookupValue><LookupValue ParentID="11"><Name>NVS 510</Name><Value>656</Value></LookupValue><LookupValue ParentID="77"><Name>NVS 510</Name><Value>655</Value></LookupValue></LookupValues></LookupValueSearch>"#;

    #[test]
    fn a_card_is_found_by_its_exact_name_only() {
        let list = products(LIST);
        assert_eq!(list.len(), 11);
        let ids = |name: &str| find_products(&list, name).iter().map(|p| (p.psid, p.pfid)).collect::<Vec<_>>();
        assert_eq!(ids("NVIDIA GeForce RTX 5060 Ti"), [(131, 1076)]);
        assert_eq!(ids("GB206 [GeForce RTX 5060 Ti]"), [(131, 1076)]);
        assert_eq!(ids("  nvidia  geforce rtx 5060 "), [(131, 1078)]);
        // The laptop card is a different product with a different driver.
        assert_eq!(ids("NVIDIA GeForce RTX 4070"), [(127, 1015)]);
        assert_eq!(ids("NVIDIA GeForce RTX 4070 Laptop GPU"), [(129, 1006)]);
        // Listed twice: both are asked.
        assert_eq!(ids("NVIDIA NVS 510"), [(11, 656), (77, 655)]);
        // The driver adds the memory size; the list has it only where it tells two cards apart.
        assert_eq!(ids("NVIDIA GeForce GTX 1060 6GB"), [(101, 817)]);
        assert_eq!(ids("NVIDIA GeForce GTX 1650 with Max-Q Design"), [(115, 898)]);
        assert_eq!(ids("NVIDIA RTX A2000 12GB"), [(119, 1057)]);
        assert_eq!(ids("NVIDIA RTX A2000"), [(119, 1058)]);
        assert!(ids("NVIDIA GeForce RTX 5060 Ti SUPER").is_empty());
        assert!(ids("Microsoft Basic Display Adapter").is_empty());
        assert!(ids("").is_empty());
    }

    #[test]
    fn nvidias_answer_becomes_an_offer() {
        let win: Value = serde_json::from_str(
            r#"{"Success":"1","IDS":[{"downloadInfo":{"Version":"621.47","ReleaseDateTime":"Tue%20Dec%2001%2C%202026","DownloadURL":"https%3A%2F%2Fus.download.nvidia.com%2FWindows%2F621.47%2F621.47-desktop-win10-win11-64bit-international-dch-whql.exe","DownloadURLFileSize":"1.04%20GB","DetailsURL":"https%3A%2F%2Fwww.nvidia.com%2Fen-us%2Fdrivers%2Fdetails%2F288950%2F","Name":"GeForce%20Game%20Ready%20Driver"}}]}"#,
        )
        .unwrap();
        let o = parse_offer(&win).unwrap();
        assert_eq!(o.version, "621.47");
        assert_eq!(o.date, "Tue Dec 01, 2026");
        assert_eq!(o.size, "1.04 GB");
        assert_eq!(o.name, "GeForce Game Ready Driver");
        assert_eq!(o.url, "https://us.download.nvidia.com/Windows/621.47/621.47-desktop-win10-win11-64bit-international-dch-whql.exe");
        assert!(download_allowed(&o.url, ".exe"));
        assert!(!download_allowed(&o.url, ".run"));

        // Linux: the short version in the field, the full one in the file name.
        let linux: Value = serde_json::from_str(
            r#"{"IDS":[{"downloadInfo":{"Version":"620.85","DownloadURL":"https://us.download.nvidia.com/XFree86/Linux-x86_64/620.85.02/NVIDIA-Linux-x86_64-620.85.02.run"}}]}"#,
        )
        .unwrap();
        assert_eq!(parse_offer(&linux).unwrap().version, "620.85.02");

        assert!(parse_offer(&serde_json::json!({ "Success": "0", "IDS": [] })).is_err());
        assert!(parse_offer(&serde_json::json!({ "IDS": [{ "downloadInfo": { "Version": "newest", "DownloadURL": "" } }] })).is_err());
    }

    #[test]
    fn only_nvidias_download_servers_are_fetched_from() {
        for bad in [
            "http://us.download.nvidia.com/Windows/621.47/a.exe",
            "https://download.nvidia.com.example.org/a.exe",
            "https://us.download.nvidia.com.example.org/a.exe",
            "https://example.org/us.download.nvidia.com/a.exe",
            "https://user@us.download.nvidia.com/a.exe",
            "https://us.download.nvidia.com:8443/a.exe",
            "https://us.download.nvidia.com/Windows/../a.exe",
            "https://us.download.nvidia.com/a.exe?x=.exe",
            "https://us.download.nvidia.com/a.msi",
            "https://us.download.nvidia.com/",
            "https://us.download.nvidia.com",
            "",
        ] {
            assert!(!download_allowed(bad, ".exe"), "{bad}");
        }
        assert!(download_allowed("https://international-gfe.download.nvidia.com/Windows/621.47/x_y-z.EXE", ".exe"));
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(is_newer("621.47", "620.73"), Some(true));
        assert_eq!(is_newer("621.47", "621.47"), Some(false));
        assert_eq!(is_newer("620.85.02", "620.73.04"), Some(true));
        assert_eq!(is_newer("620.9", "620.10"), Some(false));
        assert_eq!(is_newer("620.73.04", "620.85.02"), Some(false));
        assert_eq!(is_newer("621.47", ""), None);
        assert_eq!(is_newer("beta", "621.47"), None);
        // Device Manager's way of writing the same driver.
        assert_eq!(nvidia_version("32.0.16.2147"), "621.47");
        assert_eq!(nvidia_version("32.0.15.6094"), "560.94");
        assert_eq!(nvidia_version("31.0.15.3623"), "536.23");
        assert_eq!(nvidia_version("621.47"), "621.47");
        assert_eq!(nvidia_version(" 620.73.04 "), "620.73.04");
    }

    #[test]
    fn percent_decoding_leaves_broken_escapes_alone() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
        assert_eq!(percent_decode(""), "");
    }

    #[test]
    fn the_signer_is_the_organisation_in_the_certificate() {
        assert_eq!(
            signer_org("CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US"),
            Some("NVIDIA Corporation")
        );
        assert_eq!(signer_org("CN=NVIDIA Corporation, O=Someone Else Ltd, C=US"), Some("Someone Else Ltd"));
        assert_eq!(signer_org("CN=NVIDIA Corporation"), None);
        assert_eq!(signer_org(""), None);
    }

    const DPKG: &str = "ii \tlibnvidia-gl-620\t620.73.04-0ubuntu0.26.04.1\tnvidia-graphics-drivers-620\n\
ii \tlibnvidia-gl-620:i386\t620.73.04-0ubuntu0.26.04.1\tnvidia-graphics-drivers-620\n\
ii \tnvidia-driver-620-open\t620.73.04-0ubuntu0.26.04.1\tnvidia-graphics-drivers-620\n\
ii \tnvidia-driver-615-open\t615.78.08-0ubuntu0.26.04.2\tnvidia-graphics-drivers-615\n\
rc \tlibnvidia-compute-595\t595.99.02-0ubuntu0.26.04.1\tnvidia-graphics-drivers-595\n\
ii \tlinux-modules-nvidia-620-open-generic\t7.0.0-44.44+1\tlinux-restricted-modules\n\
ii \tlinux-modules-nvidia-620-open-7.0.0-44-generic\t7.0.0-44.44+1\tlinux-restricted-signatures\n\
ii \tlinux-firmware-nvidia-graphics\t20260319.git217ca6e4-0ubuntu1.1\tlinux-firmware-nvidia-graphics\n\
ii \tlibxnvctrl0\t510.47.03-0ubuntu7\tnvidia-settings\n\
ii \tlibnvidia-egl-wayland1\t1:1.1.21-1\tegl-wayland\n\
ii \tbash\t5.2.37-2ubuntu5\tbash\n";

    #[test]
    fn the_driver_is_the_packages_built_from_nvidias_source_plus_its_kernel_modules() {
        let pkgs = driver_packages(DPKG);
        let names: Vec<&str> = pkgs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "libnvidia-gl-620",
                "libnvidia-gl-620:i386",
                "linux-modules-nvidia-620-open-7.0.0-44-generic",
                "linux-modules-nvidia-620-open-generic",
                "nvidia-driver-615-open",
                "nvidia-driver-620-open",
            ]
        );
        assert_eq!(set_version(&pkgs).as_deref(), Some("620.73.04"));
        assert_eq!(series(&pkgs).as_deref(), Some("nvidia-driver-620-open"));
        assert!(driver_packages("").is_empty());
        // A name that could be read as an option never reaches apt.
        assert!(driver_packages("ii \t--purge\t1\tnvidia-graphics-drivers-620\n").is_empty());
    }

    #[test]
    fn an_upgrade_is_reported_from_the_packages_that_changed() {
        let pkg =
            |name: &str, version: &str| Pkg { name: name.into(), version: version.into(), source: "nvidia-graphics-drivers-580".into() };
        // The firmware package of another version is still installed: its version is in its name.
        let left_over = pkg("nvidia-firmware-580-580.196.07", "580.196.07-0ubuntu0.26.04.1");
        let before = [pkg("nvidia-utils-580", "580.142-0ubuntu3"), pkg("libnvidia-compute-580", "580.142-0ubuntu3"), left_over.clone()];
        let after = [
            pkg("nvidia-utils-580", "580.196.07-0ubuntu0.26.04.1"),
            pkg("libnvidia-compute-580", "580.196.07-0ubuntu0.26.04.1"),
            left_over,
            pkg("nvidia-firmware-580-580.200", "580.200-0ubuntu1"),
        ];
        assert_eq!(upgraded(&before, &after), Some(("580.142".into(), "580.196.07".into(), 2)));
        assert_eq!(upgraded(&before, &before), None);
        assert_eq!(upgraded(&[], &[]), None);
    }

    #[test]
    fn package_versions_lose_their_packaging_part() {
        assert_eq!(upstream_version("620.73.04-0ubuntu0.26.04.1"), "620.73.04");
        assert_eq!(upstream_version("1:620.73.04-0ubuntu0.26.04.1"), "620.73.04");
        assert_eq!(upstream_version("580.142-0ubuntu3"), "580.142");
        assert_eq!(upstream_version("620.73.04"), "620.73.04");
        for (name, ok) in [
            ("nvidia-driver-620", true),
            ("nvidia-driver-620-open", true),
            ("nvidia-driver-595-server-open", true),
            ("nvidia-driver-620-open; reboot", false),
            ("nvidia-driver-", false),
            ("nvidia-driver-open", false),
            ("xserver-xorg-video-nouveau", false),
        ] {
            assert_eq!(is_series_name(name), ok, "{name}");
        }
    }

    #[test]
    fn apts_dry_run_lists_what_would_change() {
        let out = "NOTE: This is only a simulation!\nReading package lists...\nThe following NEW packages will be installed:\n  linux-image-7.0.0-45-generic\nInst libnvidia-gl-620 [620.73.04-0ubuntu0.26.04.1] (620.85.02-0ubuntu0.26.04.1 Ubuntu:26.04/resolute-updates [amd64])\nInst linux-image-7.0.0-45-generic (7.0.0-45.45 Ubuntu:26.04/resolute-updates [amd64])\nConf libnvidia-gl-620 (620.85.02-0ubuntu0.26.04.1 Ubuntu:26.04/resolute-updates [amd64])\n";
        let (changes, removed) = apt_plan(out);
        assert_eq!(removed, 0);
        assert_eq!(
            changes,
            [
                Change { name: "libnvidia-gl-620".into(), from: "620.73.04".into(), to: "620.85.02".into() },
                Change { name: "linux-image-7.0.0-45-generic".into(), from: String::new(), to: "7.0.0".into() },
            ]
        );
        assert_eq!(apt_plan("Remv nvidia-dkms-620 [620.73.04]\n").1, 1);
        assert_eq!(apt_plan("0 upgraded, 0 newly installed, 0 to remove and 3 not upgraded.\n"), (vec![], 0));
    }

    #[test]
    fn ubuntus_recommendation_is_read_from_its_own_tool() {
        let out = "== /sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0 ==\nmodalias : pci:v000010DEd00002D04sv00001043sd00008A11bc03sc00i00\nvendor   : NVIDIA Corporation\nmodel    : GB206 [GeForce RTX 5060 Ti]\ndriver   : nvidia-driver-595-open - distro non-free\ndriver   : nvidia-driver-620-open - distro non-free recommended\ndriver   : xserver-xorg-video-nouveau - distro free builtin\n";
        assert_eq!(recommended(out).as_deref(), Some("nvidia-driver-620-open"));
        assert_eq!(recommended("driver   : xserver-xorg-video-nouveau - distro free builtin\n"), None);
        assert_eq!(recommended(""), None);
    }

    #[test]
    fn sizes_read_like_a_download_page() {
        assert_eq!(human(1_035_605_192), "988 MB");
        assert_eq!(human(1_116_691_497), "1.04 GB");
        assert_eq!(human(0), "0 MB");
    }
}
