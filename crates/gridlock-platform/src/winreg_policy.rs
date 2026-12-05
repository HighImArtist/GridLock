//! The Windows registry write policy, ported from the legacy `regcore.rs`
//! (allowlist) and `watchdog.rs` (`is_protected_reg_write`, the deny-list).
//! Pure string logic, so it is compiled and unit-tested on every OS.

/// The only registry subtrees GridLock may write. Matched on a key-segment
/// boundary.
pub const ALLOWED: &[&str] = &[
    "HKCU\\",
    "HKLM\\SYSTEM\\CurrentControlSet",
    "HKLM\\SOFTWARE\\Policies",
    "HKLM\\SOFTWARE\\Microsoft\\Windows",
    "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile",
];

/// `HKCU:\x`, `hkcu/x`, `HKCU\\x` all become `hkcu\x`.
pub fn normalize_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut last_sep = false;
    for ch in key.trim().chars() {
        let c = if ch == '/' { '\\' } else { ch.to_ascii_lowercase() };
        if c == '\\' {
            if !last_sep {
                out.push('\\');
            }
            last_sep = true;
        } else {
            out.push(c);
            last_sep = false;
        }
    }
    let out = out.replacen("hkcu:", "hkcu", 1).replacen("hklm:", "hklm", 1);
    out.trim_end_matches('\\').to_string()
}

pub fn names_are_valid(key: &str, name: &str) -> bool {
    !key.is_empty()
        && key.is_ascii()
        && name.is_ascii()
        && !key.chars().any(|c| c.is_ascii_control())
        && !name.chars().any(|c| c.is_ascii_control())
}

pub fn is_allowed(key: &str) -> bool {
    let k = normalize_key(key);
    ALLOWED.iter().any(|p| {
        let p = normalize_key(p);
        match k.strip_prefix(&p) {
            Some(rest) => rest.is_empty() || rest.starts_with('\\'),
            None => false,
        }
    })
}

/// Keys GridLock never writes even when the allowlist would permit them:
/// VBS/HVCI, Secure Boot, code integrity, LSA, Defender, UAC, anti-cheat
/// services, service start/image settings, and execution-hijack vectors.
pub fn is_protected(key: &str, name: &str) -> bool {
    if name.contains('\0') || key.chars().any(char::is_control) {
        return true;
    }
    let k = normalize_key(key);
    let n = name.trim().to_ascii_lowercase();
    const FORBIDDEN_KEY: &[&str] = &[
        "deviceguard",
        "hypervisorenforced",
        "\\control\\ci",
        "\\control\\secureboot",
        "\\control\\lsa",
        "image file execution options",
        "\\silentprocessexit",
        "\\aedebug",
        "windows defender",
        "windows advanced threat protection",
        // Code that Windows loads or runs from these keys (persistence and
        // privilege escalation), and system-wide environment variables.
        "\\session manager\\environment",
        "\\session manager\\knowndlls",
        "\\session manager\\appcertdlls",
        "\\control\\print\\monitors",
        "\\control\\print\\environments",
        "\\control\\networkprovider",
        "\\control\\securityproviders",
        "\\control\\safeboot",
        "\\services\\winsock2",
        "\\timeproviders",
        "\\windows\\system\\scripts",
        "\\group policy\\scripts",
        "\\policies\\microsoft\\windows\\powershell",
    ];
    if FORBIDDEN_KEY.iter().any(|p| k.contains(p)) {
        return true;
    }
    const ANTICHEAT: &[&str] = &[
        "\\services\\vgk",
        "\\services\\vgc",
        "\\services\\beservice",
        "\\services\\bedaisy",
        "\\services\\easyanticheat",
        "\\services\\faceit",
        "\\services\\mhyprot",
        "\\services\\esea",
        "\\services\\xhunter",
        "randgrid",
    ];
    if ANTICHEAT.iter().any(|p| k.contains(p)) {
        return true;
    }
    // AMD's V-Cache driver keeps each game's preference as a "Type" value in
    // its own Preferences\App\<game> key: data the AMD page writes, not
    // service configuration. Only that exact spot is exempt.
    let vcache_game =
        k.split_once("\\services\\amd3dvcache\\preferences\\app\\").is_some_and(|(_, game)| !game.is_empty() && !game.contains('\\'));
    if k.contains("\\services\\")
        && !(vcache_game && n == "type")
        && matches!(
            n.as_str(),
            "start" | "imagepath" | "type" | "delayedautostart" | "servicedll" | "objectname" | "failureactions" | "failurecommand"
        )
    {
        return true;
    }
    if k.contains("\\winlogon") && matches!(n.as_str(), "userinit" | "shell" | "taskman" | "appsetup" | "vmapplet" | "gpextensions") {
        return true;
    }
    // UAC knobs besides EnableLUA (prompt behaviour, admin-approval
    // filtering). PromptOnSecureDesktop stays writable: the catalog offers
    // it as a "caution" switch that says plainly it is less safe.
    if k.ends_with("\\policies\\system")
        && matches!(
            n.as_str(),
            "consentpromptbehavioradmin"
                | "consentpromptbehavioruser"
                | "filteradministratortoken"
                | "enableinstallerdetection"
                | "enablesecureuiapaths"
                | "validateadmincodesignatures"
                | "enableuiadesktoptoggle"
                | "enablevirtualization"
        )
    {
        return true;
    }
    // Programs and DLLs Session Manager runs or loads at boot.
    if k.contains("\\session manager")
        && matches!(
            n.as_str(),
            "bootexecute"
                | "bootexecutenopnpsync"
                | "setupexecute"
                | "execute"
                | "s0initialcommand"
                | "pendingfilerenameoperations"
                | "pendingfilerenameoperations2"
                | "safedllsearchmode"
                | "cwdillegalindllsearch"
                | "excludefromknowndlls"
        )
    {
        return true;
    }
    // Filter drivers of a device class, plugin DLLs of any service.
    if matches!(n.as_str(), "upperfilters" | "lowerfilters" | "servicedll" | "servicemain" | "dllname" | "serverlevelplugindll") {
        return true;
    }
    // A Windows Update server of someone else's choosing.
    if k.contains("\\windowsupdate")
        && matches!(n.as_str(), "wuserver" | "wustatusserver" | "usewuserver" | "updateserviceurlalternate" | "fillemptycontenturls")
    {
        return true;
    }
    if k.contains("\\windows nt\\currentversion\\windows") && matches!(n.as_str(), "appinit_dlls" | "loadappinit_dlls") {
        return true;
    }
    if k.contains("\\currentversion\\")
        && k.split('\\').any(|s| matches!(s, "run" | "runonce" | "runonceex" | "runservices" | "runservicesonce"))
    {
        return true;
    }
    matches!(n.as_str(), "enablelua" | "localaccounttokenfilterpolicy")
}

pub fn check(key: &str, name: &str) -> Result<(), String> {
    if !names_are_valid(key, name) {
        return Err("registry key or value name is empty or contains a control character".into());
    }
    if !is_allowed(key) {
        return Err(format!("{key} is outside GridLock's registry allowlist"));
    }
    if is_protected(key, name) {
        return Err(format!("{key}\\{name} is a protected key (security, boot, anti-cheat or execution hijack); GridLock never writes it"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist() {
        assert!(is_allowed("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"));
        assert!(is_allowed("HKLM\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers"));
        assert!(!is_allowed("HKLM\\SYSTEM\\CurrentControlSetEvil"));
        assert!(!is_allowed("HKLM\\SOFTWARE\\Classes\\exefile"));
        assert!(!is_allowed("HKU\\.DEFAULT"));
    }

    // Found by running the Windows tests: the per-game V-Cache "Type" value
    // was caught by the generic service rule. Exactly that spot is exempt.
    #[test]
    fn vcache_game_type_is_the_only_services_exemption() {
        let base = "HKLM:\\SYSTEM\\CurrentControlSet\\Services\\amd3dvcache";
        assert!(!is_protected(&format!("{base}\\Preferences\\App\\GridLock_cs2"), "Type"));
        assert!(is_protected(base, "Type"));
        assert!(is_protected(base, "Start"));
        assert!(is_protected(&format!("{base}\\Preferences\\Type"), "Start"));
        assert!(is_protected(&format!("{base}\\Preferences\\App\\x\\y"), "Type"));
        assert!(is_protected(&format!("{base}\\Preferences\\App\\x"), "ImagePath"));
        assert!(is_protected("HKLM\\SYSTEM\\CurrentControlSet\\Services\\evil\\Preferences\\App\\x", "Type"));
    }

    #[test]
    fn deny_list_beats_allowlist() {
        for (k, n) in [
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\DeviceGuard", "EnableVirtualizationBasedSecurity"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Lsa", "RunAsPPL"),
            ("HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Image File Execution Options\\x.exe", "Debugger"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Services\\vgk", "Start"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Services\\WSearch", "Start"),
            ("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run", "evil"),
            ("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System", "EnableLUA"),
            ("HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows Defender", "DisableAntiSpyware"),
            // Finding 10: escalation and persistence values.
            ("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System", "ConsentPromptBehaviorAdmin"),
            ("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System", "FilterAdministratorToken"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager", "BootExecute"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager", "PendingFileRenameOperations"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\AppCertDlls", "x"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\KnownDLLs", "kernel32"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment", "Path"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Print\\Monitors\\x", "Driver"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\NetworkProvider\\Order", "ProviderOrder"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\SecurityProviders", "SecurityProviders"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\SafeBoot\\Minimal\\x", "(Default)"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e967-e325-11ce-bfc1-08002be10318}", "UpperFilters"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Services\\X\\Parameters", "ServiceDll"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Services\\WinSock2\\Parameters", "x"),
            ("HKLM\\SYSTEM\\CurrentControlSet\\Services\\W32Time\\TimeProviders\\x", "DllName"),
            ("HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\System\\Scripts\\Startup", "x"),
            ("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Group Policy\\Scripts\\Startup", "x"),
            ("HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate", "WUServer"),
            ("HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows\\PowerShell", "ExecutionPolicy"),
        ] {
            assert!(check(k, n).is_err(), "{k}\\{n}");
        }
        assert!(check("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced", "HideFileExt").is_ok());
        assert!(check("HKCU\\X", "a\u{0}b").is_err());
        assert!(check("HKCU/Software//Microsoft", "x").is_ok());
    }
}
