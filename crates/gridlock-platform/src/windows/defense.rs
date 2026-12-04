//! Ported from the legacy `src-tauri/src/defense.rs` (Tauri command
//! attributes removed; behaviour unchanged). Windows only.
#![allow(dead_code, clippy::all)]
// ════════════════════════════════════════════════════════════
// PROTECTION BOOSTERS — stronger Microsoft Defender settings, one switch each
// ════════════════════════════════════════════════════════════
// Windows ships Defender in a consumer-friendly middle setting. These switch on
// protections that are already built in but off by default: stricter cloud
// blocking, potentially-unwanted-app blocking, network protection and Attack
// Surface Reduction rules. Every switch reads back the live state after
// writing (so the UI never claims a setting that didn't stick — Home editions,
// a third-party antivirus, or organisation policy can refuse), and turning it
// off restores Defender's default. Commands are fixed strings keyed by id:
// nothing from the UI reaches PowerShell as script text.
use super::compat::ps;

pub struct Booster {
    pub id: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub caveat: &'static str,
    /// Part of the one-click "recommended" set.
    pub recommended: bool,
    kind: BoosterKind,
}

enum BoosterKind {
    /// Set-MpPreference: (on-script, off-script, read-expression that is truthy when on)
    Pref { on: &'static str, off: &'static str, read: &'static str },
    /// Attack Surface Reduction rule GUID.
    Asr(&'static str),
}

impl Booster {
    /// False for a switch whose "off" has no Windows default to return to.
    pub fn reversible(&self) -> bool {
        !matches!(&self.kind, BoosterKind::Pref { off: "", .. })
    }
}

pub const BOOSTERS: &[Booster] = &[
    Booster {
        id: "cloud_high",
        group: "Detection",
        recommended: true,
        name: "High cloud protection",
        desc: "Defender asks Microsoft's cloud about unknown files more aggressively and waits up to 60 s for an answer before letting a brand-new file run.",
        caveat: "The first launch of a never-seen program can take a few seconds longer.",
        kind: BoosterKind::Pref {
            on: "Set-MpPreference -MAPSReporting Advanced -SubmitSamplesConsent SendSafeSamples -CloudBlockLevel High -CloudExtendedTimeout 50",
            off: "Set-MpPreference -CloudBlockLevel Default -CloudExtendedTimeout 0",
            read: "$p.CloudBlockLevel -ge 2 -and $p.MAPSReporting -ge 1",
        },
    },
    Booster {
        id: "pua",
        group: "Detection",
        recommended: true,
        name: "Block potentially unwanted apps",
        desc: "Stops bundleware, adware installers, crypto-miners and fake 'PC cleaners' that aren't technically viruses.",
        caveat: "Some free download sites' wrapped installers get blocked — get the app from its official site instead.",
        kind: BoosterKind::Pref {
            on: "Set-MpPreference -PUAProtection Enabled",
            off: "Set-MpPreference -PUAProtection Disabled",
            read: "$p.PUAProtection -eq 1",
        },
    },
    Booster {
        id: "network_protection",
        group: "Detection",
        recommended: true,
        name: "Network protection",
        desc: "Blocks connections to known phishing, scam and malware-hosting sites from every app, not just Edge.",
        caveat: "Supported on Pro/Enterprise; Home editions may ignore it (the switch will show that).",
        kind: BoosterKind::Pref {
            on: "Set-MpPreference -EnableNetworkProtection Enabled",
            off: "Set-MpPreference -EnableNetworkProtection Disabled",
            read: "$p.EnableNetworkProtection -eq 1",
        },
    },
    Booster {
        id: "scan_archives",
        group: "Detection",
        recommended: true,
        name: "Scan inside archives and downloads",
        desc: "Makes sure Defender opens .zip/.rar files and scans downloaded files and attachments in real time.",
        caveat: "",
        kind: BoosterKind::Pref {
            on: "Set-MpPreference -DisableArchiveScanning $false -DisableIOAVProtection $false -DisableScriptScanning $false",
            off: "",
            read: "-not $p.DisableArchiveScanning -and -not $p.DisableIOAVProtection -and -not $p.DisableScriptScanning",
        },
    },
    Booster {
        id: "asr_scripts_downloads",
        group: "Attack surface reduction",
        recommended: true,
        name: "Scripts can't launch downloaded programs",
        desc: "Blocks JavaScript/VBScript from starting programs they just downloaded — a common first stage of infections.",
        caveat: "",
        kind: BoosterKind::Asr("d3e037e1-3eb8-44c8-a917-57927947596d"),
    },
    Booster {
        id: "asr_obfuscated",
        group: "Attack surface reduction",
        recommended: true,
        name: "Block obfuscated scripts",
        desc: "Stops scripts whose code has been deliberately scrambled to hide what it does.",
        caveat: "",
        kind: BoosterKind::Asr("5beb7efe-fd9a-4556-801d-275e5ffc04cc"),
    },
    Booster {
        id: "asr_email",
        group: "Attack surface reduction",
        recommended: true,
        name: "Block programs from email and webmail",
        desc: "Programs and scripts attached to emails can't run straight from the mail client.",
        caveat: "",
        kind: BoosterKind::Asr("be9ba2d9-53ea-4cdc-84e5-9b1eeee46550"),
    },
    Booster {
        id: "asr_office_child",
        group: "Attack surface reduction",
        recommended: true,
        name: "Office can't start other programs",
        desc: "Stops a malicious Word/Excel document from launching programs or PowerShell.",
        caveat: "Rare add-ins that launch helpers may be blocked.",
        kind: BoosterKind::Asr("d4f940ab-401b-4efc-aadc-ad5f3c50688a"),
    },
    Booster {
        id: "asr_office_exe",
        group: "Attack surface reduction",
        recommended: true,
        name: "Office can't write programs to disk",
        desc: "Blocks documents from dropping executable files.",
        caveat: "",
        kind: BoosterKind::Asr("3b576869-a4ec-4529-8536-b80a7769e899"),
    },
    Booster {
        id: "asr_office_inject",
        group: "Attack surface reduction",
        recommended: true,
        name: "Office can't inject into other programs",
        desc: "Blocks a common way document malware hides inside trusted processes.",
        caveat: "",
        kind: BoosterKind::Asr("75668c1f-73b5-4cf0-bb93-3ecf5cb7cc84"),
    },
    Booster {
        id: "asr_macro_api",
        group: "Attack surface reduction",
        recommended: true,
        name: "Block Win32 calls from Office macros",
        desc: "Macros can't call low-level Windows functions — used by most macro malware.",
        caveat: "",
        kind: BoosterKind::Asr("92e97fa1-2edf-4476-bdd6-9dd0b4dddc7b"),
    },
    Booster {
        id: "asr_adobe_child",
        group: "Attack surface reduction",
        recommended: true,
        name: "Adobe Reader can't start other programs",
        desc: "Stops malicious PDFs from launching programs.",
        caveat: "",
        kind: BoosterKind::Asr("7674ba52-37eb-4a4f-a9a1-f0f9a1619a2c"),
    },
    Booster {
        id: "asr_lsass",
        group: "Attack surface reduction",
        recommended: true,
        name: "Protect saved Windows credentials",
        desc: "Blocks programs from reading passwords out of the Windows login process (LSASS) — what password stealers do.",
        caveat: "",
        kind: BoosterKind::Asr("9e6c4e1f-7d60-472f-ba1a-a39ef669e4b2"),
    },
    Booster {
        id: "asr_usb",
        group: "Attack surface reduction",
        recommended: true,
        name: "Block unsigned programs from USB drives",
        desc: "Untrusted, unsigned programs can't run directly from a USB stick.",
        caveat: "Copy portable tools to your PC first if you run them from USB.",
        kind: BoosterKind::Asr("b2b3f03d-6a65-4f7b-a9c7-1c7ef74a9ba4"),
    },
    Booster {
        id: "asr_wmi_persist",
        group: "Attack surface reduction",
        recommended: true,
        name: "Block persistence through WMI",
        desc: "Stops malware from hiding a restart hook in WMI event subscriptions.",
        caveat: "",
        kind: BoosterKind::Asr("e6db77e5-3df2-4cf1-b95a-636979351e5b"),
    },
    Booster {
        id: "asr_ransomware",
        group: "Attack surface reduction",
        recommended: true,
        name: "Advanced ransomware protection",
        desc: "Uses cloud heuristics to stop files that look like ransomware before they encrypt anything.",
        caveat: "",
        kind: BoosterKind::Asr("c1db55ab-c21a-4637-bb3f-a12568109d35"),
    },
    Booster {
        id: "asr_prevalence",
        group: "Strict (may block legitimate apps)",
        recommended: false,
        name: "Only run programs with a reputation",
        desc: "Blocks programs that are new, rare or unknown to Microsoft's cloud unless they're trusted. The single strongest defence against brand-new malware.",
        caveat: "Also blocks new or niche indie tools, game mods and things you compiled yourself until they build a reputation. Best for less technical users.",
        kind: BoosterKind::Asr("01443614-cd74-433a-b99e-2ecdc07bfc25"),
    },
    Booster {
        id: "asr_vuln_drivers",
        group: "Strict (may block legitimate apps)",
        recommended: false,
        name: "Block vulnerable signed drivers",
        desc: "Stops known-exploitable drivers from being installed — a technique used to switch off antivirus.",
        caveat: "Old versions of some overclocking/RGB/monitoring tools (e.g. older RTCore64 used by MSI Afterburner) ship such drivers and will stop working.",
        kind: BoosterKind::Asr("56a863a9-875e-4185-98a7-b882c64b5ce5"),
    },
    Booster {
        id: "cfa",
        group: "Strict (may block legitimate apps)",
        recommended: false,
        name: "Controlled folder access",
        desc: "Only trusted apps can change files in Documents, Pictures, Desktop and other protected folders — ransomware can't encrypt them.",
        caveat: "Games and tools that save to Documents get blocked until you allow them in Windows Security → Ransomware protection.",
        kind: BoosterKind::Pref {
            on: "Set-MpPreference -EnableControlledFolderAccess Enabled",
            off: "Set-MpPreference -EnableControlledFolderAccess Disabled",
            read: "$p.EnableControlledFolderAccess -eq 1",
        },
    },
];

fn script_for(b: &Booster, on: bool) -> String {
    match &b.kind {
        BoosterKind::Pref { on: s_on, off, .. } => (if on { *s_on } else { *off }).to_string(),
        BoosterKind::Asr(guid) => format!(
            "Add-MpPreference -AttackSurfaceReductionRules_Ids {guid} -AttackSurfaceReductionRules_Actions {}",
            if on { "Enabled" } else { "Disabled" }
        ),
    }
}

// One PowerShell pass that reads every booster plus the surrounding state.
fn status_script() -> String {
    let mut s = String::from(
        "$ErrorActionPreference='SilentlyContinue'; $p = Get-MpPreference; $c = Get-MpComputerStatus; \
         $ids = @($p.AttackSurfaceReductionRules_Ids); $acts = @($p.AttackSurfaceReductionRules_Actions); \
         function Asr($g) { for ($i=0; $i -lt $ids.Count; $i++) { if ($ids[$i] -eq $g) { return [int]$acts[$i] } }; return 0 }; \
         $o = [ordered]@{}; ",
    );
    for b in BOOSTERS {
        match &b.kind {
            BoosterKind::Pref { read, .. } => s.push_str(&format!("$o['{}'] = [bool]({}); ", b.id, read)),
            BoosterKind::Asr(g) => s.push_str(&format!("$o['{}'] = ((Asr '{}') -eq 1); ", b.id, g)),
        }
    }
    s.push_str(
        "$sac = (Get-ItemProperty 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\CI\\Policy' -Name VerifiedAndReputablePolicyState).VerifiedAndReputablePolicyState; \
         $ss = (Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer' -Name SmartScreenEnabled).SmartScreenEnabled; \
         $sp = (Get-ItemProperty 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System' -Name EnableSmartScreen).EnableSmartScreen; \
         [ordered]@{ boosters = $o; mode = \"$($c.AMRunningMode)\"; realtime = [bool]$c.RealTimeProtectionEnabled; \
           tamper = [bool]$c.IsTamperProtected; engine_ok = [bool]$c.AntivirusEnabled; \
           sigage = $c.AntivirusSignatureAge; sac = $sac; smartscreen = \"$ss\"; smartscreen_policy = $sp; \
           edition = (Get-CimInstance Win32_OperatingSystem).Caption } | ConvertTo-Json -Depth 3 -Compress",
    );
    s
}
pub fn defender_boosters() -> serde_json::Value {
    let (out, err, _) = ps(&status_script());
    let state: serde_json::Value = match serde_json::from_str(out.trim()) {
        Ok(v) => v,
        Err(_) => {
            return serde_json::json!({ "ok": false,
                "error": if err.trim().is_empty() { "Couldn't read Microsoft Defender's settings".to_string() } else { err.lines().next().unwrap_or("").to_string() } });
        }
    };
    let list: Vec<serde_json::Value> = BOOSTERS
        .iter()
        .map(|b| {
            serde_json::json!({
                "id": b.id, "group": b.group, "name": b.name, "desc": b.desc, "caveat": b.caveat,
                "recommended": b.recommended,
                "on": state["boosters"][b.id].as_bool().unwrap_or(false),
                "reversible": !matches!(&b.kind, BoosterKind::Pref { off: "", .. }),
            })
        })
        .collect();
    // Smart App Control: 0 off, 1 on, 2 evaluation.
    let sac = match state["sac"].as_u64() {
        Some(1) => "on",
        Some(2) => "evaluation",
        Some(0) => "off",
        _ => "unsupported",
    };
    let smartscreen = match (state["smartscreen_policy"].as_u64(), state["smartscreen"].as_str().unwrap_or("")) {
        (Some(0), _) => "off (policy)",
        (Some(_), _) => "on (policy)",
        (None, s) if s.eq_ignore_ascii_case("off") => "off",
        _ => "on",
    };
    serde_json::json!({
        "ok": true,
        "elevated": super::compat::is_elevated(),
        "boosters": list,
        "mode": state["mode"],
        "realtime": state["realtime"],
        "tamper": state["tamper"],
        "engine_ok": state["engine_ok"],
        "signature_age_days": state["sigage"],
        "smart_app_control": sac,
        "smartscreen": smartscreen,
        "edition": state["edition"],
    })
}

fn set_many(ids: &[&str], on: bool) -> serde_json::Value {
    if !super::compat::is_elevated() {
        return serde_json::json!({ "ok": false, "needs_admin": true,
            "error": "Changing Defender settings needs administrator rights — restart GridLock as administrator." });
    }
    let mut script = String::from("$ErrorActionPreference='Continue'; ");
    for id in ids {
        let Some(b) = BOOSTERS.iter().find(|b| b.id == *id) else {
            return serde_json::json!({ "ok": false, "error": format!("Unknown protection setting '{id}'") });
        };
        let s = script_for(b, on);
        if !s.is_empty() {
            script.push_str(&s);
            script.push_str("; ");
        }
    }
    let (_, err, _) = ps(&script);
    // Read back: report what is actually in effect, not what we asked for.
    let after = defender_boosters();
    let stuck: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| after["boosters"].as_array().into_iter().flatten().any(|b| b["id"] == *id && b["on"].as_bool() == Some(on)))
        .collect();
    let refused: Vec<&str> = ids.iter().copied().filter(|id| !stuck.contains(id)).collect();
    serde_json::json!({
        "ok": refused.is_empty(),
        "applied": stuck,
        "refused": refused,
        "error": if refused.is_empty() { String::new() } else {
            let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            format!("Windows didn't keep {} setting(s). This edition, another antivirus, Tamper Protection or an organisation policy may be blocking it.{}",
                refused.len(), if first.is_empty() { String::new() } else { format!(" ({first})") })
        },
        "state": after,
    })
}
pub fn defender_booster_set(id: String, on: bool) -> serde_json::Value {
    set_many(&[id.as_str()], on)
}

/// Turn on every recommended booster in one PowerShell pass.
pub fn defender_boosters_recommended() -> serde_json::Value {
    let ids: Vec<&str> = BOOSTERS.iter().filter(|b| b.recommended).map(|b| b.id).collect();
    set_many(&ids, true)
}

/// Expected scan length in seconds from the last scan of each type (legacy
/// `defender_eta`), for the progress bar; 120 s / 1800 s when Defender has
/// no finished scan on record.
pub fn defender_eta() -> serde_json::Value {
    let (out, _, ok) = ps("$s = Get-MpComputerStatus; \
         $q = if ($s.QuickScanStartTime -and $s.QuickScanEndTime -and $s.QuickScanEndTime -gt $s.QuickScanStartTime) { [int]($s.QuickScanEndTime - $s.QuickScanStartTime).TotalSeconds } else { 0 }; \
         $f = if ($s.FullScanStartTime -and $s.FullScanEndTime -and $s.FullScanEndTime -gt $s.FullScanStartTime) { [int]($s.FullScanEndTime - $s.FullScanStartTime).TotalSeconds } else { 0 }; \
         \"$q $f\"");
    let mut it = out.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
    let (q, f) = if ok { (it.next().unwrap_or(0), it.next().unwrap_or(0)) } else { (0, 0) };
    serde_json::json!({ "quick": if q > 0 { q } else { 120 }, "full": if f > 0 { f } else { 1800 } })
}

/// Open a Windows Security / Settings page. Fixed allowlist — the UI names a
/// page, never passes a URI through.
pub fn open_windows_page(page: String) -> serde_json::Value {
    let uri = match page.as_str() {
        "reputation" => "windowsdefender://appbrowser",
        "history" => "windowsdefender://protectionhistory",
        "virus" => "windowsdefender://threat",
        "ransomware" => "windowsdefender://ransomwareprotection",
        "windows_update" => "ms-settings:windowsupdate",
        "optional_updates" => "ms-settings:windowsupdate-optionalupdates",
        "troubleshoot" => "ms-settings:troubleshoot",
        "storage" => "ms-settings:storagesense",
        "sound" => "ms-settings:sound",
        "network" => "ms-settings:network-status",
        "device_manager" => "devmgmt.msc",
        "reliability" => "perfmon /rel",
        _ => return serde_json::json!({ "ok": false, "error": "Unknown page" }),
    };
    // Absolute paths and the clean environment (never a bare name).
    let mut c = match uri {
        "devmgmt.msc" => {
            let mut c = super::sys_command("mmc.exe");
            c.arg(format!("{}\\devmgmt.msc", super::system_dir()));
            c
        }
        "perfmon /rel" => {
            let mut c = super::sys_command("perfmon.exe");
            c.arg("/rel");
            c
        }
        u => {
            let mut c = super::clean_command(format!("{}\\explorer.exe", super::windows_dir()));
            c.arg(u);
            c
        }
    };
    let ok = c.spawn().is_ok();
    serde_json::json!({ "ok": ok })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn booster_ids_are_unique_and_scripts_are_fixed() {
        let mut ids: Vec<&str> = BOOSTERS.iter().map(|b| b.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), BOOSTERS.len());
        for b in BOOSTERS {
            if let BoosterKind::Asr(g) = &b.kind {
                assert_eq!(g.len(), 36, "{}", b.id);
                assert!(g.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'));
            }
            assert!(script_for(b, true).starts_with("Set-MpPreference") || script_for(b, true).starts_with("Add-MpPreference"));
        }
        assert!(status_script().contains("ConvertTo-Json"));
    }
}
