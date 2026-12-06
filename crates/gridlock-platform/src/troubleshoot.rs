//! Troubleshooter: the health check ("Diagnose"), driver/firmware lists and
//! the gates for argument-taking repairs.
//!
//! * Windows: the legacy health check (`windows::diagnose`: blue screens,
//!   app crashes, WHEA, disk, drivers…) and driver inventory/updates
//!   (`windows::drivers`).
//! * Linux: the same report shape from the journal (errors this boot,
//!   kernel I/O and file-system errors with fsck advice, OOM kills, GPU Xid
//!   errors, machine checks), failed systemd units, recent crashes
//!   (coredumps), low disk space and a read-only root file system; firmware
//!   updates from fwupd. Read-only: nothing here changes the system.
//!
//! Every finding: `{id, area, severity: ok|info|warn|danger, title, detail,
//! fix: null | {kind: "action", action, label} | {kind: "tab", tab, label}}`.

use crate::Platform;
use serde_json::{Value, json};

pub fn finding(id: &str, area: &str, severity: &str, title: impl Into<String>, detail: impl Into<String>, fix: Option<Value>) -> Value {
    json!({ "id": id, "area": area, "severity": severity, "title": title.into(), "detail": detail.into(), "fix": fix })
}

pub fn fix_action(action: &str, label: &str) -> Option<Value> {
    Some(json!({ "kind": "action", "action": action, "label": label }))
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "danger" => 0,
        "warn" => 1,
        "info" => 2,
        _ => 3,
    }
}

pub fn sort_findings(v: &mut [Value]) {
    v.sort_by_key(|f| severity_rank(f["severity"].as_str().unwrap_or("")));
}

/// The health check for this OS.
pub fn diagnose(p: &Platform) -> Value {
    if p.is_simulated() {
        return json!({ "ok": true, "findings": [finding("sim", "system", "info", "Simulation", "Nothing was read from this PC (simulation mode).", None)] });
    }
    #[cfg(windows)]
    {
        let mut v = crate::windows::diagnose::diag_report();
        // Legacy repair targets (`sfc`, `dism_restore`) → action ids.
        if let Some(list) = v["findings"].as_array_mut() {
            for f in list {
                if f["fix"]["kind"] == "repair" {
                    let t = f["fix"]["target"].as_str().unwrap_or("").replace('_', "-");
                    let label = f["fix"]["label"].clone();
                    f["fix"] = json!({ "kind": "action", "action": format!("win.repair.{t}"), "label": label });
                } else if f["fix"]["kind"] == "mdsched" {
                    let label = f["fix"]["label"].clone();
                    f["fix"] = json!({ "kind": "action", "action": "win.repair.memory-test", "label": label });
                }
            }
        }
        v
    }
    #[cfg(target_os = "linux")]
    linux::report()
}

/// Gate for `linux.fw.update`: a 40-hex fwupd device id that fwupd offers an
/// update for right now.
pub fn firmware_device_allowed(p: &Platform, id: &str) -> Result<(), String> {
    if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("not a firmware device id".into());
    }
    if p.is_simulated() {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        let ups = linux::firmware_updates()?;
        if ups.iter().any(|u| u["device_id"] == id) {
            return Ok(());
        }
    }
    Err("fwupd offers no update for that device".into())
}

#[cfg(target_os = "linux")]
pub mod linux {
    use super::*;
    use crate::linux::actions::tool_out;

    /// One journal entry of interest.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Entry {
        pub ident: String,
        pub kernel: bool,
        pub message: String,
        pub time_us: u64,
    }

    fn field(v: &Value, k: &str) -> String {
        match &v[k] {
            Value::String(s) => s.clone(),
            // Non-UTF-8 messages come as byte arrays.
            Value::Array(a) => {
                String::from_utf8_lossy(&a.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect::<Vec<u8>>()).into_owned()
            }
            _ => String::new(),
        }
    }

    pub fn parse_journal(text: &str) -> Vec<Entry> {
        text.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|v| Entry {
                ident: {
                    let i = field(&v, "SYSLOG_IDENTIFIER");
                    if i.is_empty() { field(&v, "_SYSTEMD_UNIT") } else { i }
                },
                kernel: field(&v, "_TRANSPORT") == "kernel",
                message: field(&v, "MESSAGE"),
                time_us: field(&v, "__REALTIME_TIMESTAMP").parse().unwrap_or(0),
            })
            .collect()
    }

    fn short(s: &str, n: usize) -> String {
        let s = s.trim();
        if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
    }

    /// Kernel/journal evidence → findings (pure, unit-tested).
    pub fn journal_findings(entries: &[Entry]) -> Vec<Value> {
        let mut f = Vec::new();
        let kmsg = |pred: &dyn Fn(&str) -> bool| -> Vec<&Entry> { entries.iter().filter(|e| e.kernel && pred(&e.message)).collect() };

        let fs_err = kmsg(&|m| {
            (m.contains("EXT4-fs error") || m.contains("BTRFS error") || m.contains("XFS") && m.contains("error"))
                || m.contains("I/O error, dev")
                || m.contains("critical medium error")
        });
        if let Some(e) = fs_err.first() {
            f.push(finding(
                "fs-errors",
                "disk",
                "danger",
                format!("Disk or file-system errors this boot ({}×)", fs_err.len()),
                format!(
                    "The kernel logged: \"{}\". Back up important files first. Then have the file system checked while it is not in use: once, from the boot menu, press E and add fsck.mode=force to the linux line (or boot a live USB and run fsck on the partition). If I/O errors repeat, the drive itself may be failing — check its SMART data.",
                    short(&e.message, 160)
                ),
                None,
            ));
        }
        let oom = kmsg(&|m| m.contains("Out of memory: Killed process") || m.contains("oom-kill:"));
        if !oom.is_empty() {
            f.push(finding(
                "oom",
                "memory",
                "warn",
                format!("Programs were killed for lack of memory ({}×)", oom.len()),
                "Linux ran out of RAM and stopped a program to recover. Close heavy apps, add swap (or zram), or check for a memory leak.",
                None,
            ));
        }
        let xid = kmsg(&|m| m.contains("NVRM: Xid"));
        if let Some(e) = xid.first() {
            f.push(finding(
                "gpu-xid",
                "gpu",
                "warn",
                format!("NVIDIA driver reported GPU errors ({}×)", xid.len()),
                format!("\"{}\". Xid 79/119 usually mean the GPU fell off the bus (power, riser, overclock); 13/31/43 are often app or driver bugs. Remove any GPU overclock and update the driver.", short(&e.message, 140)),
                None,
            ));
        }
        let amdgpu = kmsg(&|m| m.contains("amdgpu") && (m.contains("ring") && m.contains("timeout") || m.contains("GPU reset")));
        if !amdgpu.is_empty() {
            f.push(finding(
                "gpu-reset",
                "gpu",
                "warn",
                format!("AMD GPU hangs/resets ({}×)", amdgpu.len()),
                "The amdgpu driver had to reset the GPU. Remove any overclock/undervolt and update the kernel and Mesa.",
                None,
            ));
        }
        let mce = kmsg(&|m| m.contains("Machine check") || m.contains("Hardware Error") || m.contains("mce:"));
        if !mce.is_empty() {
            f.push(finding(
                "mce",
                "hardware",
                "danger",
                format!("CPU/memory hardware errors ({}×)", mce.len()),
                "The processor reported machine-check errors. Undo CPU/RAM overclocks and XMP/EXPO first; if they continue, test the RAM (Memtest86+ from the boot menu).",
                None,
            ));
        }
        // Other errors, grouped by program.
        let mut groups: Vec<(String, usize, String)> = Vec::new();
        for e in entries.iter().filter(|e| !e.kernel) {
            match groups.iter_mut().find(|g| g.0 == e.ident) {
                Some(g) => g.1 += 1,
                None => groups.push((e.ident.clone(), 1, e.message.clone())),
            }
        }
        groups.sort_by_key(|g| std::cmp::Reverse(g.1));
        let total: usize = groups.iter().map(|g| g.1).sum();
        if total == 0 && f.is_empty() {
            f.push(finding(
                "journal",
                "system",
                "ok",
                "No errors logged since boot",
                "The system journal has no error-level messages for this boot.",
                None,
            ));
        } else if total > 0 {
            let top: Vec<String> = groups.iter().take(5).map(|(i, n, m)| format!("{i} ({n}×): {}", short(m, 90))).collect();
            f.push(finding(
                "journal",
                "system",
                "info",
                format!("{total} error message(s) since boot"),
                format!("Most frequent: {}. Many are harmless (a device without a driver, a missing optional file); look closer only at ones that match a problem you see.", top.join(" · ")),
                None,
            ));
        }
        f
    }

    /// `systemctl list-units --failed --output=json` → unit names.
    pub fn parse_failed_units(text: &str) -> Vec<String> {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|u| u["unit"].as_str().map(str::to_string))
            .collect()
    }

    /// Wrappers that re-raise their child's fatal signal on themselves (GNU
    /// and uutils `timeout`), so each crash under them would count twice.
    const SIGNAL_RELAYS: &[&str] = &["timeout"];

    /// `coredumpctl list --json=short` → (program, count, last µs), worst first.
    pub fn parse_coredumps(text: &str) -> Vec<(String, usize, u64)> {
        let list: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
        let mut rows: Vec<(String, usize, u64)> = Vec::new();
        for c in &list {
            let exe = c["exe"].as_str().unwrap_or("?");
            let name = exe.rsplit('/').next().unwrap_or(exe).to_string();
            if SIGNAL_RELAYS.contains(&name.as_str()) {
                continue;
            }
            let t = c["time"].as_u64().unwrap_or(0);
            match rows.iter_mut().find(|r| r.0 == name) {
                Some(r) => {
                    r.1 += 1;
                    r.2 = r.2.max(t);
                }
                None => rows.push((name, 1, t)),
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        rows
    }

    /// `df -P -B1 <mounts>` → (mount, size, avail).
    pub fn parse_df(text: &str) -> Vec<(String, u64, u64)> {
        text.lines()
            .skip(1)
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                (c.len() >= 6).then(|| (c[5].to_string(), c[1].parse().unwrap_or(0), c[3].parse().unwrap_or(0)))
            })
            .collect()
    }

    pub fn firmware_updates() -> Result<Vec<Value>, String> {
        let out = tool_out("/usr/bin/fwupdmgr", &["get-updates", "--json"], false)?;
        let v: Value =
            serde_json::from_str(out.trim_start_matches(|c| c != '{')).map_err(|e| format!("fwupd answered something unexpected: {e}"))?;
        Ok(v["Devices"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|d| {
                let rel = d["Releases"].get(0).cloned().unwrap_or(Value::Null);
                json!({
                    "device_id": d["DeviceId"], "name": d["Name"], "vendor": d["Vendor"],
                    "current": d["Version"], "new": rel["Version"], "summary": rel["Summary"],
                })
            })
            .filter(|d| d["device_id"].as_str().is_some_and(|s| s.len() == 40))
            .collect())
    }

    pub fn report() -> Value {
        let mut f = Vec::new();
        let journal = tool_out(
            "/usr/bin/journalctl",
            &[
                "-p",
                "0..3",
                "-b",
                "-o",
                "json",
                "--no-pager",
                "-n",
                "400",
                "--output-fields=MESSAGE,SYSLOG_IDENTIFIER,_SYSTEMD_UNIT,_TRANSPORT,PRIORITY",
            ],
            true,
        );
        let mut journal_ok = true;
        match journal {
            Ok(t) => f.extend(journal_findings(&parse_journal(&t))),
            Err(e) => {
                journal_ok = false;
                f.push(finding(
                    "journal",
                    "system",
                    "info",
                    "Couldn't read the system journal",
                    format!("{e} (your account may need the adm or systemd-journal group)."),
                    None,
                ));
            }
        }
        let mut failed = Vec::new();
        for user in [false, true] {
            let mut args = vec!["list-units", "--failed", "--output=json", "--no-pager"];
            if user {
                args.insert(0, "--user");
            }
            if let Ok(t) = tool_out("/usr/bin/systemctl", &args, true) {
                failed.extend(parse_failed_units(&t).into_iter().map(|u| if user { format!("{u} (your session)") } else { u }));
            }
        }
        if failed.is_empty() {
            f.push(finding("units", "services", "ok", "No failed services", "Every systemd service that should be running started.", None));
        } else {
            f.push(finding(
                "units",
                "services",
                "warn",
                format!("{} service(s) failed", failed.len()),
                format!(
                    "{}. Check one with `systemctl status <name>`; after fixing the cause, Clear failed services resets the list.",
                    failed.join(", ")
                ),
                fix_action("linux.repair.failed-reset", "Clear failed services"),
            ));
        }
        if let Ok(t) = tool_out("/usr/bin/coredumpctl", &["list", "--since=-7d", "--json=short", "--no-pager"], true) {
            let rows = parse_coredumps(&t);
            if !rows.is_empty() {
                // Headline by program: one program crashing in a loop (a test
                // binary, a broken launcher) shouldn't read as thousands of
                // separate problems.
                let n: usize = rows.iter().map(|r| r.1).sum();
                let progs = rows.len();
                let top: Vec<String> = rows.iter().take(5).map(|(p, c, _)| format!("{p} ({c}×)")).collect();
                f.push(finding(
                    "crashes",
                    "crashes",
                    if n >= 5 { "warn" } else { "info" },
                    format!("{progs} program{} crashed in the last 7 days", if progs == 1 { "" } else { "s" }),
                    format!(
                        "{}. Repeated crashes of one program usually point at that program (update or reinstall it), not at Linux.",
                        top.join(", ")
                    ),
                    None,
                ));
            }
        }
        if let Ok(t) = tool_out("/usr/bin/df", &["-P", "-B1", "/", "/home"], false) {
            let mut seen = Vec::new();
            for (m, size, avail) in parse_df(&t) {
                if size == 0 || seen.contains(&m) {
                    continue;
                }
                seen.push(m.clone());
                let pct = avail * 100 / size;
                if pct < 10 {
                    f.push(finding("space", "disk", if pct < 5 { "danger" } else { "warn" }, format!("{m} is almost full ({pct}% free)"), "Low space breaks updates and makes apps misbehave. Shrink the journal, clear caches, or remove unused Flatpak runtimes (`flatpak uninstall --unused`).", fix_action("linux.repair.journal-vacuum", "Shrink the journal")));
                }
            }
        }
        if let Ok(m) = std::fs::read_to_string("/proc/mounts")
            && m.lines().any(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                c.len() > 3 && c[1] == "/" && c[3].split(',').any(|o| o == "ro")
            })
        {
            f.push(finding(
                "root-ro",
                "disk",
                "danger",
                "The system drive is mounted read-only",
                "Linux switched / to read-only, usually after a file-system error. Back up, then run fsck on it from a live USB.",
                None,
            ));
        }
        sort_findings(&mut f);
        json!({ "ok": true, "journal": journal_ok, "findings": f })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn e(ident: &str, kernel: bool, m: &str) -> Entry {
            Entry { ident: ident.into(), kernel, message: m.into(), time_us: 0 }
        }

        #[test]
        fn journal_evidence_becomes_findings() {
            let f = journal_findings(&[
                e("kernel", true, "EXT4-fs error (device nvme0n1p2): ext4_find_entry:1683: inode #2: comm ls: reading directory lblock 0"),
                e("kernel", true, "Out of memory: Killed process 1234 (game)"),
                e("kernel", true, "NVRM: Xid (PCI:0000:01:00): 79, pid=1, GPU has fallen off the bus."),
                e("bluetoothd", false, "Failed to set mode"),
                e("bluetoothd", false, "Failed to set mode"),
            ]);
            let ids: Vec<&str> = f.iter().map(|x| x["id"].as_str().unwrap()).collect();
            assert_eq!(ids, vec!["fs-errors", "oom", "gpu-xid", "journal"]);
            assert!(f[3]["title"].as_str().unwrap().starts_with("2 error"));
            assert_eq!(journal_findings(&[])[0]["severity"], "ok");
        }

        #[test]
        fn parsers() {
            let j = parse_journal("{\"MESSAGE\":[104,105],\"_TRANSPORT\":\"kernel\",\"__REALTIME_TIMESTAMP\":\"5\"}\nnot json\n");
            assert_eq!(j, vec![Entry { ident: String::new(), kernel: true, message: "hi".into(), time_us: 5 }]);
            assert_eq!(parse_failed_units("[{\"unit\":\"foo.service\",\"load\":\"loaded\"}]"), vec!["foo.service"]);
            let c = parse_coredumps(
                "[{\"time\":1,\"exe\":\"/usr/bin/a\"},{\"time\":3,\"exe\":\"/opt/b\"},{\"time\":2,\"exe\":\"/usr/bin/a\"},{\"time\":2,\"exe\":\"/usr/bin/timeout\"}]",
            );
            assert_eq!(c[0], ("a".to_string(), 2, 2));
            assert_eq!(c.len(), 2, "timeout re-raises its child's crash and is not counted");
            let d = parse_df("Filesystem 1-blocks Used Available Capacity Mounted on\n/dev/x 100 95 5 95% /\n");
            assert_eq!(d, vec![("/".to_string(), 100, 5)]);
        }
    }
}
