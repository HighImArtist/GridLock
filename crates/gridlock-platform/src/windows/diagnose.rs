//! Ported from the legacy `src-tauri/src/diagnose.rs` (Tauri command
//! attributes removed; behaviour unchanged). Windows only.
#![allow(dead_code, clippy::all)]
// Diagnose — a one-click, read-only health report. One PowerShell pass collects
// raw evidence (event logs, minidump folder, storage health, pending-reboot
// markers, Reliability Monitor), and the pure `build_findings` below turns it
// into plain-English findings: severity (ok / warn / danger), an explanation,
// and — only where a safe one exists — a "fix" the UI can offer (an allowlisted
// repair target, a Windows page, the Drivers tab, or the memory test).
//
// Nothing here writes anything. The only action is `diag_memory_test`, which
// opens Microsoft's Windows Memory Diagnostic scheduler (it asks the user
// itself whether to restart now or at next boot).
use super::drivers::{as_list, cm_error_meaning};
use serde_json::{Value, json};

// Stop codes
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cause {
    Memory,
    Driver,
    Gpu,
    Disk,
    System,
    Hardware,
    Power,
}

pub struct StopCode {
    pub code: u32,
    pub name: &'static str,
    pub cause: Cause,
    pub what: &'static str,
    pub next: &'static str,
}

const fn sc(code: u32, name: &'static str, cause: Cause, what: &'static str, next: &'static str) -> StopCode {
    StopCode { code, name, cause, what, next }
}

pub const STOP_CODES: &[StopCode] = &[
    sc(
        0x0A,
        "IRQL_NOT_LESS_OR_EQUAL",
        Cause::Driver,
        "A driver touched memory it was not allowed to. Usually a faulty or outdated driver, sometimes bad RAM.",
        "Update chipset, network and GPU drivers; if it continues, test your memory.",
    ),
    sc(
        0x19,
        "BAD_POOL_HEADER",
        Cause::Memory,
        "Kernel memory bookkeeping was corrupted — a buggy driver or failing RAM.",
        "Update drivers and run Windows Memory Diagnostic.",
    ),
    sc(
        0x1A,
        "MEMORY_MANAGEMENT",
        Cause::Memory,
        "Windows found its memory structures corrupted. Very often failing or overclocked RAM (XMP/EXPO).",
        "Run Windows Memory Diagnostic; try disabling XMP/EXPO in the BIOS.",
    ),
    sc(
        0x1E,
        "KMODE_EXCEPTION_NOT_HANDLED",
        Cause::Driver,
        "A driver crashed in kernel mode.",
        "Update drivers, especially recently installed ones; check Windows Update.",
    ),
    sc(
        0x24,
        "NTFS_FILE_SYSTEM",
        Cause::Disk,
        "The file system driver hit an error — disk corruption or a failing drive.",
        "Run CHKDSK and check the drive's health below; back up important files.",
    ),
    sc(
        0x3B,
        "SYSTEM_SERVICE_EXCEPTION",
        Cause::Driver,
        "A system call crashed inside a driver (graphics and anti-virus drivers are common culprits).",
        "Update the GPU driver; run SFC to rule out damaged system files.",
    ),
    sc(
        0x4E,
        "PFN_LIST_CORRUPT",
        Cause::Memory,
        "The list Windows uses to track physical memory pages was corrupted — usually RAM or a driver.",
        "Run Windows Memory Diagnostic and update drivers.",
    ),
    sc(
        0x50,
        "PAGE_FAULT_IN_NONPAGED_AREA",
        Cause::Memory,
        "Something referenced memory that does not exist — failing RAM, a bad driver or anti-virus.",
        "Run Windows Memory Diagnostic; update drivers; run SFC.",
    ),
    sc(
        0x7A,
        "KERNEL_DATA_INPAGE_ERROR",
        Cause::Disk,
        "Windows could not read data back from the page file — a disk, cable or controller problem.",
        "Check the drive's health below and run CHKDSK; reseat SATA cables.",
    ),
    sc(
        0x77,
        "KERNEL_STACK_INPAGE_ERROR",
        Cause::Disk,
        "Kernel data could not be read from the page file — a disk or controller problem.",
        "Check drive health and run CHKDSK.",
    ),
    sc(
        0x7E,
        "SYSTEM_THREAD_EXCEPTION_NOT_HANDLED",
        Cause::Driver,
        "A system thread crashed, almost always inside a driver.",
        "Update drivers; roll back any driver installed just before the crashes began.",
    ),
    sc(
        0x7F,
        "UNEXPECTED_KERNEL_MODE_TRAP",
        Cause::Hardware,
        "The CPU raised a trap the kernel did not expect — hardware faults, overclocking or a driver.",
        "Remove any overclock and test memory.",
    ),
    sc(
        0x9F,
        "DRIVER_POWER_STATE_FAILURE",
        Cause::Driver,
        "A driver did not respond while the PC was sleeping, waking or shutting down.",
        "Update network, GPU and chipset drivers; check Windows Update.",
    ),
    sc(
        0xA0,
        "INTERNAL_POWER_ERROR",
        Cause::Power,
        "The power manager hit a fatal error, often during sleep or hibernation.",
        "Update the chipset driver and BIOS; try turning off hibernation.",
    ),
    sc(
        0xC2,
        "BAD_POOL_CALLER",
        Cause::Driver,
        "A driver made an invalid memory request.",
        "Update drivers; run Windows Memory Diagnostic if it continues.",
    ),
    sc(
        0xD1,
        "DRIVER_IRQL_NOT_LESS_OR_EQUAL",
        Cause::Driver,
        "A driver accessed invalid memory — network and Wi-Fi drivers are frequent causes.",
        "Update network, Wi-Fi and GPU drivers.",
    ),
    sc(
        0xEF,
        "CRITICAL_PROCESS_DIED",
        Cause::System,
        "A process Windows cannot live without stopped — damaged system files or a failing disk.",
        "Run DISM RestoreHealth then SFC; check drive health.",
    ),
    sc(
        0xC000021A,
        "STATUS_SYSTEM_PROCESS_TERMINATED",
        Cause::System,
        "A core user-mode Windows process failed — damaged system files.",
        "Run DISM RestoreHealth then SFC.",
    ),
    sc(
        0x101,
        "CLOCK_WATCHDOG_TIMEOUT",
        Cause::Hardware,
        "A CPU core stopped responding — unstable CPU overclock/undervolt, BIOS or a hardware fault.",
        "Remove CPU overclocks/undervolts and update the BIOS.",
    ),
    sc(
        0x116,
        "VIDEO_TDR_FAILURE",
        Cause::Gpu,
        "The graphics driver stopped responding and could not be recovered.",
        "Do a clean install of the GPU driver; remove any GPU overclock; check GPU temperatures.",
    ),
    sc(
        0x117,
        "VIDEO_TDR_TIMEOUT_DETECTED",
        Cause::Gpu,
        "The graphics driver stopped responding and Windows reset it.",
        "Update the GPU driver and remove any GPU overclock.",
    ),
    sc(
        0x119,
        "VIDEO_SCHEDULER_INTERNAL_ERROR",
        Cause::Gpu,
        "The graphics scheduler hit a fatal error — usually the GPU driver.",
        "Clean-install the GPU driver.",
    ),
    sc(
        0x124,
        "WHEA_UNCORRECTABLE_ERROR",
        Cause::Hardware,
        "The hardware reported a fatal error (CPU, RAM or PCIe). Often unstable overclocks, XMP/EXPO, heat or power.",
        "Remove overclocks, test memory, check temperatures and update the BIOS.",
    ),
    sc(
        0x12B,
        "FAULTY_HARDWARE_CORRUPTED_PAGE",
        Cause::Memory,
        "Windows found a memory page corrupted by hardware — failing RAM.",
        "Run Windows Memory Diagnostic; reseat or replace RAM.",
    ),
    sc(
        0x133,
        "DPC_WATCHDOG_VIOLATION",
        Cause::Driver,
        "A driver took too long at high priority — storage (SSD firmware/controller) and older drivers are common causes.",
        "Update SSD firmware, chipset/storage drivers and the BIOS.",
    ),
    sc(
        0x139,
        "KERNEL_SECURITY_CHECK_FAILURE",
        Cause::Driver,
        "Kernel data structures were found corrupted — a driver, damaged system files or RAM.",
        "Update drivers, run SFC, then test memory.",
    ),
    sc(
        0x13A,
        "KERNEL_MODE_HEAP_CORRUPTION",
        Cause::Driver,
        "A driver corrupted kernel memory — frequently the GPU driver.",
        "Clean-install the GPU driver; update other drivers.",
    ),
    sc(
        0x141,
        "VIDEO_ENGINE_TIMEOUT_DETECTED",
        Cause::Gpu,
        "The GPU stopped responding and Windows recovered it.",
        "Update the GPU driver; remove GPU overclocks; check temperatures.",
    ),
    sc(
        0x154,
        "UNEXPECTED_STORE_EXCEPTION",
        Cause::Disk,
        "The memory compression store failed — often a failing SSD/HDD or its driver.",
        "Check drive health, update SSD firmware and storage drivers.",
    ),
    sc(
        0x1A8,
        "BUGCODE_USB3_DRIVER",
        Cause::Driver,
        "The USB 3 driver stack failed — often a misbehaving USB device or hub.",
        "Update chipset/USB drivers and unplug unusual USB devices.",
    ),
];

pub fn stop_code(code: u32) -> Option<&'static StopCode> {
    STOP_CODES.iter().find(|s| s.code == code)
}

fn hex_prefix(s: &str) -> Option<u64> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).take(16).collect();
    if digits.is_empty() { None } else { u64::from_str_radix(&digits, 16).ok() }
}

/// Stop code from a WER-SystemErrorReporting 1001 parameter ("0x0000009f (0x…)")
/// or its message ("… The bugcheck was: 0x0000009f (…)").
pub fn parse_bugcheck(text: &str) -> Option<u32> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("bugcheck was:").map(|i| i + 13).unwrap_or(0);
    let idx = lower[start..].find("0x")? + start + 2;
    hex_prefix(&lower[idx..]).and_then(|v| u32::try_from(v).ok())
}

/// "Problem: 0xA" in a Kernel-PnP 411 message → CM problem code.
pub fn parse_pnp_problem(msg: &str) -> Option<u32> {
    let lower = msg.to_ascii_lowercase();
    let i = lower.find("problem:")?;
    let rest = lower[i + 8..].trim_start();
    let rest = rest.strip_prefix("0x")?;
    hex_prefix(rest).and_then(|v| u32::try_from(v).ok())
}

/// First "0x…" hex code in a string (Windows Update error codes).
pub fn first_hex_code(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let i = lower.find("0x")?;
    let digits: String = lower[i + 2..].chars().take_while(|c| c.is_ascii_hexdigit()).take(8).collect();
    if digits.len() < 4 {
        return None;
    }
    Some(format!("0x{}", digits.to_ascii_uppercase()))
}

/// What a common Windows Update error code means, and which repair helps.
pub fn wu_error_hint(code: &str) -> (&'static str, Option<&'static str>) {
    match code.to_ascii_uppercase().trim_start_matches("0X") {
        "80070643" => {
            ("Generic install failure; for Defender/.NET updates it is usually harmless and retries on its own.", Some("wu_reset"))
        }
        "800F0922" => ("Could not finish — often a VPN blocking the connection or a too-small System Reserved partition.", None),
        "80073712" | "800F081F" | "800F0831" => ("Windows' component store is damaged or missing files.", Some("dism_restore")),
        "80070002" | "80070003" => ("Update files are missing or incomplete.", Some("wu_reset")),
        "80070005" => ("Access was denied — security software may be blocking the install.", None),
        "8024402C" | "80072EE2" | "80072EFD" | "80072F8F" | "8024401C" => {
            ("Windows Update could not reach Microsoft's servers (network, proxy or clock).", Some("net_reset"))
        }
        "80240034" | "8024A105" | "80246007" => ("The download failed or the update cache is in a bad state.", Some("wu_reset")),
        "800F0988" | "800F0823" => ("Servicing stack/component cleanup is needed before this update can install.", Some("dism_cleanup")),
        _ => ("Windows Update could not install this update.", Some("wu_reset")),
    }
}

/// Disk health text (cmdlet enums arrive as names or numbers depending on host).
pub fn disk_health_label(s: &str) -> &'static str {
    match s.trim().to_ascii_lowercase().as_str() {
        "healthy" | "0" => "healthy",
        "warning" | "1" => "warning",
        "unhealthy" | "2" => "unhealthy",
        _ => "unknown",
    }
}

// Findings
fn finding(id: &str, area: &str, severity: &str, title: String, detail: String, fix: Option<Value>) -> Value {
    json!({ "id": id, "area": area, "severity": severity, "title": title, "detail": detail, "fix": fix })
}
fn fix_repair(target: &str, label: &str) -> Option<Value> {
    Some(json!({ "kind": "repair", "target": target, "label": label }))
}
fn fix_page(page: &str, label: &str) -> Option<Value> {
    Some(json!({ "kind": "page", "page": page, "label": label }))
}
fn fix_drivers() -> Option<Value> {
    Some(json!({ "kind": "tab", "tab": "drivers", "label": "Open Drivers" }))
}
fn fix_memtest() -> Option<Value> {
    Some(json!({ "kind": "mdsched", "label": "Test memory" }))
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn severity_rank(sev: &str) -> u8 {
    match sev {
        "danger" => 0,
        "warn" => 1,
        _ => 2,
    }
}

/// Group (key → count, latest time) preserving first-seen order.
fn group(items: impl Iterator<Item = (String, String)>) -> Vec<(String, usize, String)> {
    let mut out: Vec<(String, usize, String)> = Vec::new();
    for (k, t) in items {
        if let Some(e) = out.iter_mut().find(|e| e.0 == k) {
            e.1 += 1;
            if t > e.2 {
                e.2 = t;
            }
        } else {
            out.push((k, 1, t));
        }
    }
    out
}

fn on_or_after(time: &str, now: &str) -> bool {
    // Times are "yyyy-MM-dd HH:mm"; `now` likewise. Lexicographic compare of the
    // date part against the 7-day cutoff computed by the script.
    time >= now
}

/// Pure: raw evidence (from DIAG_PS) → findings, worst first.
pub fn build_findings(raw: &Value) -> Vec<Value> {
    let mut f: Vec<Value> = Vec::new();

    let memory_suspect = blue_screens(raw, &mut f);
    hard_resets(raw, &mut f);
    driver_resets(raw, &mut f);
    hardware_errors(raw, &mut f, memory_suspect);
    minidumps(raw, &mut f);
    app_crashes(raw, &mut f);
    disks(raw, &mut f);
    system_drive_space(raw, &mut f);
    update_failures(raw, &mut f);
    pending_restart(raw, &mut f);
    devices(raw, &mut f);
    reliability(raw, &mut f);
    f.sort_by_key(|x| severity_rank(x["severity"].as_str().unwrap_or("ok")));
    f
}

/// Returns whether any stop code points at the memory.
fn blue_screens(raw: &Value, f: &mut Vec<Value>) -> bool {
    let cut7 = s(&raw["cut7"]);
    let mut memory_suspect = false;
    // Blue screens.
    let bcs: Vec<(String, String)> = as_list(&raw["bugchecks"])
        .iter()
        .filter_map(|b| parse_bugcheck(&s(&b["text"])).map(|c| (format!("0x{c:X}"), s(&b["time"]))))
        .collect();
    let grouped = group(bcs.into_iter());
    if grouped.is_empty() {
        f.push(finding(
            "bsod",
            "crashes",
            "ok",
            "No blue screens in the last 30 days".into(),
            "Windows has not recorded a bugcheck (stop error) recently.".into(),
            None,
        ));
    }
    for (hex, n, last) in &grouped {
        let code = u32::from_str_radix(hex.trim_start_matches("0x"), 16).unwrap_or(0);
        let sev = if *n >= 2 || on_or_after(last, &cut7) { "danger" } else { "warn" };
        let times = if *n == 1 { "once".to_string() } else { format!("{n} times") };
        let (title, detail, fix) = match stop_code(code) {
            Some(sc) => {
                if sc.cause == Cause::Memory || code == 0x124 {
                    memory_suspect = true;
                }
                let fix = match sc.cause {
                    Cause::Memory => fix_memtest(),
                    Cause::Driver | Cause::Gpu | Cause::Power => fix_drivers(),
                    Cause::Disk => fix_repair("chkdsk", "Run CHKDSK"),
                    Cause::System => fix_repair("sfc", "Run SFC"),
                    Cause::Hardware => fix_memtest(),
                };
                (format!("Blue screen {} ({hex}) — {times}, last {last}", sc.name), format!("{} Next: {}", sc.what, sc.next), fix)
            }
            None => (
                format!("Blue screen {hex} — {times}, last {last}"),
                "Windows crashed with this stop code. Search Microsoft's bug check reference for it, and update drivers first.".into(),
                fix_drivers(),
            ),
        };
        f.push(finding(&format!("bsod-{hex}"), "crashes", sev, title, detail, fix));
    }
    memory_suspect
}

fn hard_resets(raw: &Value, f: &mut Vec<Value>) {
    // Unexpected shutdowns without a blue screen (Kernel-Power 41, code 0).
    let hard: Vec<String> = as_list(&raw["kp41"]).iter().filter(|e| e["code"].as_i64().unwrap_or(0) == 0).map(|e| s(&e["time"])).collect();
    if !hard.is_empty() {
        let n = hard.len();
        f.push(finding("kp41", "crashes", if n >= 3 { "danger" } else { "warn" },
            format!("{n} unexpected shutdown{} without a blue screen (last 30 days)", if n == 1 { "" } else { "s" }),
            "The PC lost power or froze hard and was reset (Kernel-Power 41). Holding the power button counts too. Repeated cases point at the power supply, overheating or an unstable overclock/undervolt.".into(),
            fix_page("reliability", "Open Reliability Monitor")));
    }
}

fn driver_resets(raw: &Value, f: &mut Vec<Value>) {
    // GPU driver resets (LiveKernelEvent 117/141) — not blue screens, but the
    // classic "screen went black then came back" symptom.
    let lke = group(as_list(&raw["wer"]).iter().map(|w| (s(&w["p1"]).to_ascii_uppercase(), s(&w["time"]))));
    for (code, n, last) in lke {
        let c = u32::from_str_radix(code.trim_start_matches("0X"), 16).unwrap_or(0);
        if let Some(sc) = stop_code(c).filter(|sc| sc.cause == Cause::Gpu) {
            f.push(finding(
                &format!("lke-{code}"),
                "crashes",
                if n >= 3 { "danger" } else { "warn" },
                format!("Graphics driver reset {n} time{} this week ({}), last {last}", if n == 1 { "" } else { "s" }, sc.name),
                format!("{} Next: {}", sc.what, sc.next),
                fix_drivers(),
            ));
        }
    }
}

fn hardware_errors(raw: &Value, f: &mut Vec<Value>, mut memory_suspect: bool) {
    // WHEA hardware errors + memory test results.
    let whea = as_list(&raw["whea"]);
    let fatal = whea.iter().filter(|w| matches!(w["id"].as_i64(), Some(18) | Some(20) | Some(46))).count();
    let mem = whea.iter().filter(|w| w["id"].as_i64() == Some(47)).count();
    if fatal > 0 || mem > 0 {
        memory_suspect = true;
        f.push(finding("whea", "hardware", if fatal > 0 { "danger" } else { "warn" },
            format!("{} hardware error report{} (WHEA) in 30 days", whea.len(), if whea.len() == 1 { "" } else { "s" }),
            format!("{fatal} fatal and {mem} corrected memory errors were logged by the CPU/chipset. Usually unstable overclocks or XMP/EXPO memory profiles, heat, or failing RAM."),
            fix_memtest()));
    } else if !whea.is_empty() {
        f.push(finding("whea", "hardware", "warn",
            format!("{} corrected hardware error{} (WHEA) in 30 days", whea.len(), if whea.len() == 1 { "" } else { "s" }),
            "The hardware corrected these errors itself (often PCIe link errors). Harmless when rare; frequent ones suggest a loose card, BIOS or power-saving issue.".into(),
            None));
    }
    let memdiag = &raw["memdiag"];
    let memdiag_bad = matches!(memdiag["id"].as_i64(), Some(1102) | Some(1202));
    if memdiag_bad {
        f.push(finding("memdiag", "hardware", "danger",
            format!("Windows Memory Diagnostic found errors ({})", s(&memdiag["time"])),
            "The last memory test reported hardware errors. Disable XMP/EXPO, reseat the RAM sticks, and test one stick at a time to find the faulty one.".into(),
            None));
    } else if memory_suspect {
        let last = if memdiag.is_null() {
            "Memory has never been tested with Windows Memory Diagnostic.".to_string()
        } else {
            format!("The last test ({}) found no errors, but the crashes are newer or intermittent.", s(&memdiag["time"]))
        };
        f.push(finding(
            "memtest",
            "hardware",
            "warn",
            "Test your memory".into(),
            format!("The crashes above are typical of faulty or unstable RAM. {last} The test needs a restart and takes 10–20 minutes."),
            fix_memtest(),
        ));
    }
}

fn minidumps(raw: &Value, f: &mut Vec<Value>) {
    // Minidumps (just a note when present).
    let dumps = &raw["dumps"];
    if dumps["ok"].as_bool() == Some(false) {
        f.push(finding(
            "dumps",
            "crashes",
            "ok",
            "Crash dump folder not readable".into(),
            "Listing %SystemRoot%\\Minidump needs administrator rights.".into(),
            None,
        ));
    }
}

fn app_crashes(raw: &Value, f: &mut Vec<Value>) {
    // App crashes (7 days).
    let crashes = as_list(&raw["crashes"]);
    if !crashes.is_empty() {
        let g = group(crashes.iter().map(|c| (s(&c["app"]), s(&c["time"]))));
        let worst = g.iter().map(|x| x.1).max().unwrap_or(0);
        let top: Vec<String> = {
            let mut g2 = g.clone();
            g2.sort_by(|a, b| b.1.cmp(&a.1));
            g2.iter().take(3).map(|(a, n, _)| format!("{a} ×{n}")).collect()
        };
        f.push(finding("appcrash", "apps", if worst >= 5 { "warn" } else { "ok" },
            format!("{} app crash{} or hang{} this week", crashes.len(), if crashes.len() == 1 { "" } else { "es" }, if crashes.len() == 1 { "" } else { "s" }),
            format!("Most frequent: {}. Repeated crashes in one app usually mean that app needs an update or a reinstall; crashes across many apps point at Windows files or RAM.", top.join(", ")),
            fix_page("reliability", "Open Reliability Monitor")));
    } else {
        f.push(finding(
            "appcrash",
            "apps",
            "ok",
            "No app crashes this week".into(),
            "No Application Error or Application Hang events in the last 7 days.".into(),
            None,
        ));
    }
}

fn disks(raw: &Value, f: &mut Vec<Value>) {
    // Disks.
    for d in as_list(&raw["disks"]) {
        let name = s(&d["name"]);
        let health = disk_health_label(&s(&d["health"]));
        let ops: Vec<String> = as_list(&d["op"]).iter().map(s).collect();
        let op_ok = ops.is_empty() || ops.iter().all(|o| matches!(o.to_ascii_lowercase().as_str(), "ok" | "2" | "online"));
        let wear = d["wear"].as_f64();
        let temp = d["temp"].as_f64().filter(|t| *t > 0.0);
        let unc = d["read_unc"].as_f64().unwrap_or(0.0) + d["write_unc"].as_f64().unwrap_or(0.0);
        let mut notes: Vec<String> = Vec::new();
        let mut sev = "ok";
        if health == "unhealthy" || unc > 0.0 || wear.map(|w| w >= 90.0).unwrap_or(false) {
            sev = "danger";
        } else if health == "warning" || !op_ok || wear.map(|w| w >= 70.0).unwrap_or(false) || temp.map(|t| t >= 70.0).unwrap_or(false) {
            sev = "warn";
        }
        notes.push(format!("Health: {health}"));
        if !ops.is_empty() {
            notes.push(format!("status: {}", ops.join(", ")));
        }
        if d["rc"].as_bool() == Some(true) {
            if let Some(w) = wear {
                notes.push(format!("wear: {w:.0}% used"));
            }
            if let Some(t) = temp {
                notes.push(format!("temperature: {t:.0} °C"));
            }
            if unc > 0.0 {
                notes.push(format!("{unc:.0} uncorrectable read/write errors"));
            }
            if let Some(h) = d["hours"].as_f64() {
                notes.push(format!("{h:.0} power-on hours"));
            }
        } else {
            notes.push("wear and temperature not reported (needs administrator, or the drive does not expose them)".into());
        }
        let advice = match sev {
            "danger" => " Back up your files now — this drive is reporting failure signs.",
            "warn" => " Keep an eye on it and make sure you have a backup.",
            _ => "",
        };
        f.push(finding(
            &format!("disk-{name}"),
            "disk",
            sev,
            format!("{name} ({} {})", s(&d["bus"]), s(&d["media"])).replace(" )", ")").replace("( ", "("),
            format!("{}.{advice}", notes.join("; ")),
            if sev == "ok" { None } else { fix_repair("chkdsk", "Run CHKDSK") },
        ));
    }
}

fn system_drive_space(raw: &Value, f: &mut Vec<Value>) {
    // Free space on the system drive.
    let sd = &raw["sysdrive"];
    if let (Some(size), Some(free)) = (sd["size"].as_f64(), sd["free"].as_f64()) {
        if size > 0.0 {
            let gb = free / 1_073_741_824.0;
            let pct = free / size * 100.0;
            let sev = if gb < 5.0 || pct < 5.0 {
                "danger"
            } else if gb < 15.0 || pct < 10.0 {
                "warn"
            } else {
                "ok"
            };
            f.push(finding("space", "disk", sev,
                format!("{} has {gb:.1} GB free ({pct:.0}%)", s(&sd["drive"])),
                if sev == "ok" { "Enough free space for updates and the page file.".into() }
                else { "Low space on the Windows drive breaks updates, crash dumps and the page file. Clear temp files, then use Storage settings.".into() },
                if sev == "ok" { None } else { fix_repair("temp_clean", "Clear temp files") }));
        }
    }
}

fn update_failures(raw: &Value, f: &mut Vec<Value>) {
    // Windows Update failures (30 days).
    let wu = as_list(&raw["wu_fail"]);
    let wg = group(wu.iter().map(|w| {
        let code = first_hex_code(&s(&w["code"])).or_else(|| first_hex_code(&s(&w["msg"]))).unwrap_or_else(|| "unknown".into());
        let title = s(&w["title"]);
        (format!("{code}\t{title}"), s(&w["time"]))
    }));
    for (key, n, last) in wg.iter().take(5) {
        let (code, title) = key.split_once('\t').unwrap_or((key, ""));
        let (hint, repair) = wu_error_hint(code);
        let fix = match repair {
            Some("wu_reset") => fix_repair("wu_reset", "Reset Windows Update"),
            Some("dism_restore") => fix_repair("dism_restore", "Run DISM RestoreHealth"),
            Some("net_reset") => fix_repair("net_reset", "Reset network"),
            Some("dism_cleanup") => fix_repair("dism_cleanup", "Clean up components"),
            _ => fix_page("windows_update", "Open Windows Update"),
        };
        f.push(finding(
            &format!("wu-{code}"),
            "updates",
            "warn",
            format!("Update failed with {code}{} — last {last}", if *n > 1 { format!(" ({n} times)") } else { String::new() }),
            format!("{}{hint}", if title.is_empty() { String::new() } else { format!("{title}. ") }),
            fix,
        ));
    }
    if wg.is_empty() {
        f.push(finding("wu", "updates", "ok", "No failed Windows Updates in 30 days".into(), String::new(), None));
    }
}

fn pending_restart(raw: &Value, f: &mut Vec<Value>) {
    // Pending reboot.
    let rb = &raw["reboot"];
    let mut why: Vec<&str> = Vec::new();
    if rb["cbs"].as_bool() == Some(true) {
        why.push("Windows servicing (CBS)");
    }
    if rb["wu"].as_bool() == Some(true) {
        why.push("Windows Update");
    }
    if rb["pfro"].as_bool() == Some(true) {
        why.push("pending file replacements from an installer");
    }
    if !why.is_empty() {
        let strong = rb["cbs"].as_bool() == Some(true) || rb["wu"].as_bool() == Some(true);
        f.push(finding(
            "reboot",
            "updates",
            if strong { "warn" } else { "ok" },
            "A restart is pending".into(),
            format!("Waiting on: {}. Restart before running repairs or installing more updates.", why.join(", ")),
            None,
        ));
    }
}

fn devices(raw: &Value, f: &mut Vec<Value>) {
    // Devices and driver install failures.
    let probs = as_list(&raw["problems"]);
    if !probs.is_empty() {
        let names: Vec<String> = probs
            .iter()
            .take(4)
            .map(|p| {
                let c = p["code"].as_u64().unwrap_or(0) as u32;
                format!("{} — {}", s(&p["name"]), cm_error_meaning(c))
            })
            .collect();
        f.push(finding(
            "devices",
            "drivers",
            "warn",
            format!("{} device{} with a driver problem", probs.len(), if probs.len() == 1 { "" } else { "s" }),
            names.join(" "),
            fix_drivers(),
        ));
    } else {
        f.push(finding(
            "devices",
            "drivers",
            "ok",
            "All devices are working".into(),
            "Device Manager reports no problem devices.".into(),
            None,
        ));
    }
    let pnp = as_list(&raw["pnp_fail"]);
    if !pnp.is_empty() {
        let g = group(pnp.iter().map(|p| {
            let code = parse_pnp_problem(&s(&p["msg"]));
            (format!("{}{}", s(&p["device"]), code.map(|c| format!(" (problem {c})")).unwrap_or_default()), s(&p["time"]))
        }));
        let list: Vec<String> = g.iter().take(3).map(|(d, n, _)| if *n > 1 { format!("{d} ×{n}") } else { d.clone() }).collect();
        f.push(finding(
            "pnpfail",
            "drivers",
            "warn",
            format!("{} device start failure{} this week", pnp.len(), if pnp.len() == 1 { "" } else { "s" }),
            format!("Devices that failed to start or install a driver: {}.", list.join(", ")),
            fix_drivers(),
        ));
    }
}

fn reliability(raw: &Value, f: &mut Vec<Value>) {
    // Reliability.
    if let Some(v) = raw["stability"]["value"].as_f64() {
        let sev = if v < 3.0 {
            "danger"
        } else if v < 6.0 {
            "warn"
        } else {
            "ok"
        };
        f.push(finding(
            "stability",
            "reliability",
            sev,
            format!("Stability index {v:.1} / 10"),
            "Windows' own reliability score from the last 28 days of crashes, failed updates and hardware errors.".into(),
            if sev == "ok" { None } else { fix_page("reliability", "Open Reliability Monitor") },
        ));
    }
    if let Some(up) = raw["uptime_s"].as_i64() {
        let days = up / 86_400;
        if days >= 14 {
            f.push(finding("uptime", "reliability", "warn", format!("Not restarted for {days} days"),
                format!("Last boot {}. Shutting down with Fast Startup does not count as a restart — use Restart to clear leaked memory and finish updates.", s(&raw["boot"])),
                None));
        }
    }
}

// Collection script
const DIAG_PS: &str = r##"
$ErrorActionPreference = 'SilentlyContinue'
$now = Get-Date; $d30 = $now.AddDays(-30); $d7 = $now.AddDays(-7)
function Fmt($t) { if ($t) { ([datetime]$t).ToString('yyyy-MM-dd HH:mm') } else { '' } }
function Prop($e, $i) { try { [string]$e.Properties[$i].Value } catch { '' } }
function Ev($h, $n) { @(Get-WinEvent -FilterHashtable $h -MaxEvents $n -ErrorAction SilentlyContinue) }
$o = [ordered]@{}
$o.cut7 = Fmt $d7
$o.bugchecks = @(Ev @{ LogName='System'; ProviderName='Microsoft-Windows-WER-SystemErrorReporting'; Id=1001; StartTime=$d30 } 50 | ForEach-Object {
  $p = Prop $_ 0; [pscustomobject]@{ time = Fmt $_.TimeCreated; text = $(if ($p) { $p } else { [string]$_.Message }) } })
$o.kp41 = @(Ev @{ LogName='System'; ProviderName='Microsoft-Windows-Kernel-Power'; Id=41; StartTime=$d30 } 50 | ForEach-Object {
  [pscustomobject]@{ time = Fmt $_.TimeCreated; code = $(try { [int64]$_.Properties[0].Value } catch { 0 }) } })
$md = Join-Path $win 'Minidump'
if (-not (Test-Path -LiteralPath $md)) { $o.dumps = [pscustomobject]@{ ok = $true; items = @() } }
else {
  try { $o.dumps = [pscustomobject]@{ ok = $true; items = @(Get-ChildItem -LiteralPath $md -Filter *.dmp -File -ErrorAction Stop | Sort-Object LastWriteTime -Descending | Select-Object -First 20 | ForEach-Object { [pscustomobject]@{ name = $_.Name; time = Fmt $_.LastWriteTime; size = [int64]$_.Length } }) } }
  catch { $o.dumps = [pscustomobject]@{ ok = $false; items = @() } }
}
$o.crashes = @(Ev @{ LogName='Application'; ProviderName=@('Application Error','Application Hang'); Id=@(1000,1002); StartTime=$d7 } 500 | ForEach-Object {
  [pscustomobject]@{ app = Prop $_ 0; kind = $(if ($_.Id -eq 1002) { 'hang' } else { 'crash' }); time = Fmt $_.TimeCreated } })
$o.wer = @(Ev @{ LogName='Application'; ProviderName='Windows Error Reporting'; Id=1001; StartTime=$d7 } 300 | Where-Object { (Prop $_ 2) -eq 'LiveKernelEvent' } | ForEach-Object {
  [pscustomobject]@{ p1 = Prop $_ 5; time = Fmt $_.TimeCreated } })
$o.whea = @(Ev @{ LogName='System'; ProviderName='Microsoft-Windows-WHEA-Logger'; StartTime=$d30 } 200 | ForEach-Object { [pscustomobject]@{ id = [int]$_.Id; time = Fmt $_.TimeCreated } })
$m = @(Ev @{ LogName='System'; ProviderName='Microsoft-Windows-MemoryDiagnostics-Results' } 1)
$o.memdiag = $(if ($m.Count -gt 0) { [pscustomobject]@{ id = [int]$m[0].Id; time = Fmt $m[0].TimeCreated } } else { $null })
$o.disks = @(Get-PhysicalDisk | ForEach-Object {
  $rc = $null; try { $rc = $_ | Get-StorageReliabilityCounter -ErrorAction Stop } catch { }
  [pscustomobject]@{
    name = [string]$_.FriendlyName; media = [string]$_.MediaType; bus = [string]$_.BusType
    health = [string]$_.HealthStatus; op = @($_.OperationalStatus | ForEach-Object { [string]$_ }); size = [int64]$_.Size
    rc = [bool]$rc
    wear = $(if ($rc) { $rc.Wear }); temp = $(if ($rc) { $rc.Temperature }); temp_max = $(if ($rc) { $rc.TemperatureMax })
    read_unc = $(if ($rc) { $rc.ReadErrorsUncorrected }); write_unc = $(if ($rc) { $rc.WriteErrorsUncorrected }); hours = $(if ($rc) { $rc.PowerOnHours })
  } })
$ld = Get-CimInstance Win32_LogicalDisk | Where-Object { $_.DeviceID -eq (Split-Path $win -Qualifier) } | Select-Object -First 1
$o.sysdrive = $(if ($ld) { [pscustomobject]@{ drive = [string]$ld.DeviceID; size = [int64]$ld.Size; free = [int64]$ld.FreeSpace } } else { $null })
$o.wu_fail = @(Ev @{ LogName='System'; ProviderName='Microsoft-Windows-WindowsUpdateClient'; Id=20; StartTime=$d30 } 50 | ForEach-Object {
  [pscustomobject]@{ time = Fmt $_.TimeCreated; code = Prop $_ 0; title = Prop $_ 1; msg = [string]$_.Message } })
$o.reboot = [pscustomobject]@{
  cbs  = [bool](Test-Path -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending')
  wu   = [bool](Test-Path -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired')
  pfro = [bool]((Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -Name PendingFileRenameOperations).PendingFileRenameOperations)
}
$o.problems = @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.ConfigManagerErrorCode -and @(0,22,45) -notcontains [int]$_.ConfigManagerErrorCode } | ForEach-Object {
  [pscustomobject]@{ name = [string]$(if ($_.Name) { $_.Name } else { $_.DeviceID }); code = [int]$_.ConfigManagerErrorCode } })
$o.pnp_fail = @(Ev @{ LogName='Microsoft-Windows-Kernel-PnP/Configuration'; Id=411; StartTime=$d7 } 50 | ForEach-Object {
  [pscustomobject]@{ time = Fmt $_.TimeCreated; device = Prop $_ 0; msg = [string]$_.Message } })
$os = Get-CimInstance Win32_OperatingSystem
if ($os) { $o.boot = Fmt $os.LastBootUpTime; $o.uptime_s = [int64](($now - $os.LastBootUpTime).TotalSeconds) }
$st = Get-CimInstance Win32_ReliabilityStabilityMetrics | Sort-Object TimeGenerated -Descending | Select-Object -First 1
$o.stability = $(if ($st) { [pscustomobject]@{ value = [double]$st.SystemStabilityIndex; time = Fmt $st.TimeGenerated } } else { $null })
ConvertTo-Json -Compress -Depth 5 -InputObject ([pscustomobject]$o)
"##;
pub fn diag_report() -> Value {
    let (out, err, _) = super::compat::ps(DIAG_PS);
    let line = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    let Ok(raw) = serde_json::from_str::<Value>(line.trim()) else {
        return json!({ "ok": false, "error": if err.is_empty() { "The health check could not read system data.".to_string() } else { err } });
    };
    let findings = build_findings(&raw);
    let bugchecks: Vec<Value> = as_list(&raw["bugchecks"])
        .iter()
        .map(|b| {
            let code = parse_bugcheck(&s(&b["text"]));
            json!({
                "time": b["time"],
                "code": code.map(|c| format!("0x{c:X}")),
                "name": code.and_then(stop_code).map(|sc| sc.name),
            })
        })
        .collect();
    let crashes = {
        let list = as_list(&raw["crashes"]);
        let mut rows: Vec<(String, usize, usize, String)> = Vec::new();
        for c in &list {
            let app = s(&c["app"]);
            let hang = c["kind"] == "hang";
            let t = s(&c["time"]);
            if let Some(r) = rows.iter_mut().find(|r| r.0 == app) {
                if hang {
                    r.2 += 1
                } else {
                    r.1 += 1
                }
                if t > r.3 {
                    r.3 = t;
                }
            } else {
                rows.push((app, usize::from(!hang), usize::from(hang), t));
            }
        }
        rows.sort_by(|a, b| (b.1 + b.2).cmp(&(a.1 + a.2)));
        rows.into_iter().take(10).map(|(app, c, h, last)| json!({ "app": app, "crashes": c, "hangs": h, "last": last })).collect::<Vec<_>>()
    };
    json!({
        "ok": true,
        "elevated": super::compat::is_elevated(),
        "findings": findings,
        "bugchecks": bugchecks,
        "dumps": { "ok": raw["dumps"]["ok"].as_bool().unwrap_or(false), "items": as_list(&raw["dumps"]["items"]) },
        "crashes": crashes,
        "boot": raw["boot"],
        "uptime_s": raw["uptime_s"],
        "stability": raw["stability"],
    })
}

/// Open Windows Memory Diagnostic (MdSched.exe). It shows its own dialog to
/// restart now or test at next boot; nothing happens without that choice.
pub fn diag_memory_test() -> Value {
    if !super::compat::is_elevated() {
        return json!({ "ok": false, "needs_admin": true,
            "error": "Windows Memory Diagnostic needs administrator rights. Restart GridLock as administrator." });
    }
    match super::sys_command("MdSched.exe").spawn() {
        Ok(_) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_codes_unique_and_complete() {
        let mut codes: Vec<u32> = STOP_CODES.iter().map(|s| s.code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), STOP_CODES.len());
        for s in STOP_CODES {
            assert!(!s.name.is_empty() && s.name.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()), "{}", s.name);
            assert!(s.what.ends_with('.') && s.next.ends_with('.'), "{}", s.name);
        }
        assert_eq!(stop_code(0x116).unwrap().cause, Cause::Gpu);
        assert_eq!(stop_code(0x1A).unwrap().cause, Cause::Memory);
        assert!(stop_code(0xDEAD).is_none());
    }

    #[test]
    fn bugcheck_parsing() {
        assert_eq!(parse_bugcheck("0x0000009f (0x0000000000000003, 0xffffc00e)"), Some(0x9F));
        assert_eq!(
            parse_bugcheck(
                "The computer has rebooted from a bugcheck.  The bugcheck was: 0x00000116 (0xffff, 0x0). A dump was saved in: C:\\Windows\\MEMORY.DMP."
            ),
            Some(0x116)
        );
        assert_eq!(parse_bugcheck("0xc000021a (0x1)"), Some(0xC000021A));
        assert_eq!(parse_bugcheck("no code here"), None);
    }

    #[test]
    fn pnp_and_wu_parsing() {
        assert_eq!(
            parse_pnp_problem(
                "Device PCI\\VEN_10DE had a problem starting.\n\nDriver Name: oem12.inf\nProblem: 0xA\nProblem Status: 0xC0000001"
            ),
            Some(10)
        );
        assert_eq!(parse_pnp_problem("Problem: 0x2B"), Some(43));
        assert_eq!(parse_pnp_problem("nothing"), None);
        assert_eq!(first_hex_code("error 0x80070643: Security Intelligence Update").as_deref(), Some("0x80070643"));
        assert_eq!(first_hex_code("0x8024402c").as_deref(), Some("0x8024402C"));
        assert_eq!(first_hex_code("none"), None);
        assert_eq!(wu_error_hint("0x80073712").1, Some("dism_restore"));
        assert_eq!(wu_error_hint("0x800f0922").1, None);
        assert!(!wu_error_hint("0x12345678").0.is_empty());
    }

    #[test]
    fn disk_labels() {
        assert_eq!(disk_health_label("Healthy"), "healthy");
        assert_eq!(disk_health_label("0"), "healthy");
        assert_eq!(disk_health_label("Unhealthy"), "unhealthy");
        assert_eq!(disk_health_label("5"), "unknown");
    }

    #[test]
    fn findings_from_synthetic_evidence() {
        let raw = json!({
            "cut7": "2026-10-01 00:00",
            "bugchecks": [
                { "time": "2026-10-05 10:00", "text": "0x0000001a (0x41790)" },
                { "time": "2026-09-20 10:00", "text": "0x0000001a (0x41790)" },
                { "time": "2026-09-12 09:00", "text": "0x00000116 (0x1)" }
            ],
            "kp41": [ { "time": "2026-10-03 22:00", "code": 0 }, { "time": "2026-10-05 10:00", "code": 26 } ],
            "dumps": { "ok": true, "items": [] },
            "crashes": { "app": "game.exe", "kind": "crash", "time": "2026-10-06 12:00" },
            "wer": [],
            "whea": [],
            "memdiag": null,
            "disks": [ { "name": "Samsung SSD", "bus": "NVMe", "media": "SSD", "health": "Healthy", "op": ["OK"], "rc": true, "wear": 95, "temp": 40, "read_unc": 0, "write_unc": 0, "hours": 1200 } ],
            "sysdrive": { "drive": "C:", "size": 500_000_000_000i64, "free": 4_000_000_000i64 },
            "wu_fail": [ { "time": "2026-10-02 03:00", "code": "0x80073712", "title": "Cumulative Update", "msg": "" } ],
            "reboot": { "cbs": true, "wu": false, "pfro": false },
            "problems": [ { "name": "Unknown device", "code": 28 } ],
            "pnp_fail": [],
            "uptime_s": 20 * 86400,
            "boot": "2026-09-17 08:00",
            "stability": { "value": 2.5, "time": "2026-10-06 12:00" }
        });
        let f = build_findings(&raw);
        let get = |id: &str| f.iter().find(|x| x["id"] == id).unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(get("bsod-0x1A")["severity"], "danger");
        assert_eq!(get("bsod-0x1A")["fix"]["kind"], "mdsched");
        assert_eq!(get("bsod-0x116")["severity"], "warn");
        assert_eq!(get("bsod-0x116")["fix"]["tab"], "drivers");
        assert_eq!(get("kp41")["title"].as_str().unwrap().starts_with("1 unexpected"), true);
        assert_eq!(get("memtest")["fix"]["kind"], "mdsched");
        assert_eq!(get("disk-Samsung SSD")["severity"], "danger");
        assert_eq!(get("space")["severity"], "danger");
        assert_eq!(get("space")["fix"]["target"], "temp_clean");
        assert_eq!(get("wu-0x80073712")["fix"]["target"], "dism_restore");
        assert_eq!(get("reboot")["severity"], "warn");
        assert_eq!(get("devices")["fix"]["tab"], "drivers");
        assert_eq!(get("stability")["severity"], "danger");
        assert_eq!(get("uptime")["severity"], "warn");
        assert_eq!(get("appcrash")["severity"], "ok");
        // Worst first.
        let ranks: Vec<u8> = f.iter().map(|x| severity_rank(x["severity"].as_str().unwrap())).collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]));
        // Every fix is one the UI knows.
        for x in &f {
            if let Some(k) = x["fix"]["kind"].as_str() {
                assert!(["repair", "page", "tab", "mdsched"].contains(&k));
                if k == "page" {
                    assert!(["windows_update", "reliability", "storage"].contains(&x["fix"]["page"].as_str().unwrap()));
                }
            }
        }
    }

    #[test]
    fn findings_on_a_clean_machine() {
        let f = build_findings(&json!({ "cut7": "2026-10-01 00:00", "reboot": {}, "dumps": { "ok": true } }));
        assert!(f.iter().all(|x| x["severity"] == "ok"), "{f:?}");
        assert!(f.iter().any(|x| x["id"] == "bsod"));
    }
}
