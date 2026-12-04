//! The environment of every process GridLock starts on Windows.
//!
//! A process elevated through UAC inherits the signed-in user's
//! environment, including `HKCU\Environment`, which any program the user
//! runs can write (`SystemRoot`, `PATH`, `PSModulePath`, `COR_PROFILER`…).
//! So GridLock never passes its own environment on: every child gets exactly
//! the variables built here, and every value comes from the Win32 side
//! (`windows::win_paths`: `GetSystemWindowsDirectoryW`,
//! `GetSystemDirectoryW`, shell known folders), never from an environment
//! variable. PowerShell additionally gets a prologue that pins the module
//! path to admin-only folders before the script runs, and external tools
//! are called by absolute path (`$sys32\net.exe`).
//!
//! Pure string logic, compiled and unit-tested on every OS.

/// Folders a child process may need, all from API calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinPaths {
    /// `GetSystemWindowsDirectoryW` (`C:\Windows`).
    pub windows: String,
    /// `GetSystemDirectoryW` (`C:\Windows\System32`).
    pub system32: String,
    /// `<system drive>\ProgramData`, from the Windows directory.
    pub program_data: String,
    /// FOLDERID_ProgramFiles.
    pub program_files: Option<String>,
    /// FOLDERID_LocalAppData / RoamingAppData / Profile of this process's user.
    pub local_app_data: Option<String>,
    pub roaming_app_data: Option<String>,
    pub profile: Option<String>,
    /// Temp folder for the child. Elevated: an admin-only folder, never one
    /// the user can write (a script's temp files must not be swappable).
    pub temp: String,
}

/// Every variable a child process gets (plus `GL_*` script arguments).
pub const ENV_KEYS: &[&str] = &[
    "SystemRoot",
    "windir",
    "SystemDrive",
    "ComSpec",
    "Path",
    "PATHEXT",
    "PSModulePath",
    "PSModuleAnalysisCachePath",
    "ProgramData",
    "ALLUSERSPROFILE",
    "ProgramFiles",
    "ProgramW6432",
    "LOCALAPPDATA",
    "APPDATA",
    "USERPROFILE",
    "TEMP",
    "TMP",
];

impl WinPaths {
    /// `C:` from the Windows directory.
    pub fn system_drive(&self) -> String {
        match self.windows.as_bytes() {
            [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:", (*d as char).to_ascii_uppercase()),
            _ => "C:".into(),
        }
    }

    pub fn powershell(&self) -> String {
        format!("{}\\WindowsPowerShell\\v1.0\\powershell.exe", self.system32)
    }

    /// A System32 tool by absolute path. Only a bare file name is accepted.
    pub fn sys_tool(&self, name: &str) -> Option<String> {
        bare_tool_name(name).then(|| format!("{}\\{name}", self.system32))
    }

    /// Admin-only module folders: System32's, then Program Files'. Never the
    /// user's Documents folder.
    pub fn module_path(&self) -> String {
        let mut v = vec![format!("{}\\WindowsPowerShell\\v1.0\\Modules", self.system32)];
        if let Some(pf) = &self.program_files {
            v.push(format!("{pf}\\WindowsPowerShell\\Modules"));
        }
        v.join(";")
    }

    pub fn path_var(&self) -> String {
        let s = &self.system32;
        format!("{s};{};{s}\\Wbem;{s}\\WindowsPowerShell\\v1.0", self.windows)
    }
}

/// `net.exe`, `devmgmt.msc`: letters, digits, `-`, `_`, one dot, a known
/// extension; no separators, no `..`.
pub fn bare_tool_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some((stem, ext)) = lower.rsplit_once('.') else { return false };
    !stem.is_empty()
        && stem.len() <= 64
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && matches!(ext, "exe" | "msc")
}

/// The complete environment of a child process.
pub fn child_env(p: &WinPaths) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = vec![
        ("SystemRoot", p.windows.clone()),
        ("windir", p.windows.clone()),
        ("SystemDrive", p.system_drive()),
        ("ComSpec", format!("{}\\cmd.exe", p.system32)),
        ("Path", p.path_var()),
        ("PATHEXT", ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC".into()),
        ("PSModulePath", p.module_path()),
        ("PSModuleAnalysisCachePath", format!("{}\\GridLock-ModuleAnalysisCache", p.temp)),
        ("ProgramData", p.program_data.clone()),
        ("ALLUSERSPROFILE", p.program_data.clone()),
        ("TEMP", p.temp.clone()),
        ("TMP", p.temp.clone()),
    ];
    if let Some(pf) = &p.program_files {
        v.push(("ProgramFiles", pf.clone()));
        v.push(("ProgramW6432", pf.clone()));
    }
    for (k, val) in [("LOCALAPPDATA", &p.local_app_data), ("APPDATA", &p.roaming_app_data), ("USERPROFILE", &p.profile)] {
        if let Some(val) = val {
            v.push((k, val.clone()));
        }
    }
    v
}

/// Script arguments reach PowerShell as `GL_*` variables only, so a caller
/// can never override one of the variables above.
pub fn script_var_ok(key: &str) -> bool {
    key.len() > 3 && key.starts_with("GL_") && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// PowerShell single-quoted literal; every Unicode single-quote variant doubled.
pub fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// First statements of every script: `$sys32` / `$win` as literals from the
/// API, and the module and command paths pinned again in-process (Windows
/// PowerShell 5.1 adds the user's Documents module folder at startup, ahead
/// of the system ones; module auto-loading would then pick a planted
/// `Get-ScheduledTask` first).
pub fn ps_prologue(p: &WinPaths) -> String {
    format!(
        "$sys32 = {}; $win = {}; $env:PSModulePath = {}; $env:Path = {}; ",
        ps_quote(&p.system32),
        ps_quote(&p.windows),
        ps_quote(&p.module_path()),
        ps_quote(&p.path_var())
    )
}

/// Arguments for powershell.exe: no profile, no window, no prompt.
pub fn ps_args(script: &str) -> [&str; 9] {
    ["-NoProfile", "-NonInteractive", "-NoLogo", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-Command", script]
}

/// External programs a script must never call by bare name (they would be
/// looked up on a PATH). Scripts call them as `& "$sys32\name.exe"`.
pub const SYSTEM_TOOLS: &[&str] = &[
    "powercfg",
    "sfc",
    "dism",
    "net",
    "net1",
    "netsh",
    "ipconfig",
    "chkdsk",
    "pnputil",
    "bcdedit",
    "reg",
    "sc",
    "schtasks",
    "wmic",
    "cmd",
    "wevtutil",
    "certutil",
    "icacls",
    "takeown",
    "fsutil",
    "vssadmin",
    "rundll32",
    "regsvr32",
    "msiexec",
    "wsreset",
    "explorer",
    "mmc",
    "perfmon",
    "citool",
    "appidtel",
    "mdsched",
    "rstrui",
    "msdt",
    "displayswitch",
    "winget",
];

/// Bare-name calls to [`SYSTEM_TOOLS`] in a script (lowercase words at the
/// start of a statement: after a line start, `;`, `{`, `(` or `|`, not
/// following `\`, `$`, `-` or a letter).
pub fn bare_tool_calls(script: &str) -> Vec<String> {
    let lower = script.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut found = Vec::new();
    for tool in SYSTEM_TOOLS {
        for ext in ["", ".exe"] {
            let word = format!("{tool}{ext}");
            let mut from = 0;
            while let Some(i) = lower[from..].find(&word) {
                let start = from + i;
                let end = start + word.len();
                from = end;
                let before = lower[..start].trim_end_matches([' ', '\t']);
                let at_statement = before.is_empty() || before.ends_with([';', '{', '(', '|', '\n', '&']);
                let after_ok = b.get(end).is_none_or(|c| matches!(c, b' ' | b'\t' | b'\n' | b';' | b'\'' | b'"'));
                let prev = start.checked_sub(1).map(|j| b[j]);
                let glued = prev.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'\\' | b'$' | b'-' | b'_' | b'.'));
                if at_statement && after_ok && !glued {
                    found.push(word.clone());
                }
            }
        }
    }
    found
}

// ── Install location (the boot-watchdog service) ──────────────

/// `ImagePath` of the watchdog service for an install under `program_files`
/// (FOLDERID_ProgramFiles): quoted, with the `run` argument.
pub fn svc_image_path(program_files: &str) -> String {
    format!("\"{}\\GridLock\\gridlock-svc.exe\" run", program_files.trim_end_matches('\\'))
}

/// A registered `ImagePath` names exactly `expected` (paths compare
/// case-insensitively on Windows).
pub fn same_image_path(actual: &str, expected: &str) -> bool {
    !actual.trim().is_empty() && actual.trim().eq_ignore_ascii_case(expected.trim())
}

/// `exe` sits directly in `<program_files>\GridLock`, the only folder whose
/// programs may be registered as a LocalSystem service.
pub fn in_install_dir(exe: &str, program_files: &str) -> bool {
    let dir = format!("{}\\gridlock\\", program_files.trim_end_matches('\\').to_ascii_lowercase());
    let e = exe.to_ascii_lowercase();
    !program_files.is_empty() && e.starts_with(&dir) && !e[dir.len()..].contains(['\\', '/']) && !e.contains("..")
}

/// A registry string value's text (REG_SZ / REG_EXPAND_SZ bytes, UTF-16LE).
pub fn utf16_text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn paths() -> WinPaths {
        WinPaths {
            windows: "D:\\Win".into(),
            system32: "D:\\Win\\System32".into(),
            program_data: "D:\\ProgramData".into(),
            program_files: Some("D:\\Program Files".into()),
            local_app_data: Some("D:\\Users\\u\\AppData\\Local".into()),
            roaming_app_data: Some("D:\\Users\\u\\AppData\\Roaming".into()),
            profile: Some("D:\\Users\\u".into()),
            temp: "D:\\ProgramData\\GridLock\\helper\\tmp".into(),
        }
    }

    #[test]
    fn child_env_is_exactly_the_allowlist_from_api_paths() {
        let p = paths();
        let env = child_env(&p);
        let keys: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
        for k in &keys {
            assert!(ENV_KEYS.contains(k), "{k} not allowlisted");
        }
        assert_eq!(keys.len(), ENV_KEYS.len());
        let get = |k: &str| env.iter().find(|(x, _)| *x == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("SystemRoot"), "D:\\Win");
        assert_eq!(get("windir"), "D:\\Win");
        assert_eq!(get("SystemDrive"), "D:");
        assert_eq!(get("ComSpec"), "D:\\Win\\System32\\cmd.exe");
        // No user-writable module or command folder.
        assert_eq!(
            get("PSModulePath"),
            "D:\\Win\\System32\\WindowsPowerShell\\v1.0\\Modules;D:\\Program Files\\WindowsPowerShell\\Modules"
        );
        assert!(!get("PSModulePath").contains("Users"));
        assert!(get("Path").split(';').all(|d| d.starts_with("D:\\Win")), "{}", get("Path"));
        assert_eq!(get("TEMP"), p.temp);
        // Profiler / module / policy hijack variables are never set.
        for bad in ["COR_ENABLE_PROFILING", "COR_PROFILER", "COR_PROFILER_PATH", "PSExecutionPolicyPreference", "__PSLockdownPolicy"] {
            assert!(!keys.contains(&bad));
        }
        // Without known folders the user variables are simply absent.
        let bare = WinPaths { program_files: None, local_app_data: None, roaming_app_data: None, profile: None, ..p };
        assert_eq!(child_env(&bare).len(), ENV_KEYS.len() - 5);
    }

    #[test]
    fn tools_by_absolute_path_only() {
        let p = paths();
        assert_eq!(p.sys_tool("net.exe").as_deref(), Some("D:\\Win\\System32\\net.exe"));
        assert_eq!(p.sys_tool("devmgmt.msc").as_deref(), Some("D:\\Win\\System32\\devmgmt.msc"));
        for bad in ["net", "..\\net.exe", "a\\net.exe", "a/net.exe", "net.exe ", "net.bat", "", ".exe", "n et.exe"] {
            assert!(p.sys_tool(bad).is_none(), "{bad:?}");
        }
        assert_eq!(p.powershell(), "D:\\Win\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    }

    #[test]
    fn script_vars_cannot_override_system_ones() {
        assert!(script_var_ok("GL_ARG"));
        assert!(script_var_ok("GL_USER_TEMP"));
        for bad in ["SystemRoot", "PSModulePath", "GL_", "gl_arg", "GL_A B", "COR_PROFILER"] {
            assert!(!script_var_ok(bad), "{bad}");
        }
    }

    #[test]
    fn prologue_pins_module_path_with_literals() {
        let p = WinPaths { windows: "C:\\Win'dows".into(), ..paths() };
        let s = ps_prologue(&p);
        assert!(s.starts_with("$sys32 = 'D:\\Win\\System32'; $win = 'C:\\Win''dows'; "), "{s}");
        assert!(s.contains("$env:PSModulePath = 'D:\\Win\\System32\\WindowsPowerShell\\v1.0\\Modules;"));
        assert!(!s.contains("$env:SystemRoot"));
        assert_eq!(ps_quote("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
    }

    /// Finding 12: the service is only registered from, and only trusted
    /// when registered for, `Program Files\GridLock`.
    #[test]
    fn service_location_rules() {
        let pf = "C:\\Program Files";
        let want = svc_image_path(pf);
        assert_eq!(want, "\"C:\\Program Files\\GridLock\\gridlock-svc.exe\" run");
        assert!(same_image_path("\"c:\\program files\\gridlock\\GRIDLOCK-SVC.EXE\" run", &want));
        assert!(!same_image_path("\"C:\\Users\\u\\Downloads\\gridlock-svc.exe\" run", &want));
        assert!(!same_image_path("", &want));
        assert!(in_install_dir("C:\\Program Files\\GridLock\\gridlock-svc.exe", pf));
        for bad in [
            "C:\\Users\\u\\Downloads\\gridlock-svc.exe",
            "C:\\Program Files\\GridLock\\sub\\gridlock-svc.exe",
            "C:\\Program Files\\GridLockEvil\\gridlock-svc.exe",
            "C:\\Program Files\\GridLock\\..\\x\\gridlock-svc.exe",
        ] {
            assert!(!in_install_dir(bad, pf), "{bad}");
        }
        assert!(!in_install_dir("C:\\x\\GridLock\\gridlock-svc.exe", ""));
        let b: Vec<u8> = "C:\\x\0junk".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(utf16_text(&b), "C:\\x");
    }

    #[test]
    fn finds_bare_tool_calls() {
        assert_eq!(bare_tool_calls("net stop bits"), vec!["net"]);
        assert_eq!(bare_tool_calls("x; ipconfig /flushdns"), vec!["ipconfig"]);
        assert_eq!(bare_tool_calls("Start-Process explorer.exe"), Vec::<String>::new(), "argument, not a call");
        assert!(bare_tool_calls("& \"$sys32\\net.exe\" stop bits").is_empty());
        assert!(bare_tool_calls("$net = 1; Get-NetAdapter").is_empty());
        assert!(bare_tool_calls("'Explorer restarted.'").is_empty());
        assert_eq!(bare_tool_calls("if ($x) { powercfg /h off }"), vec!["powercfg"]);
    }
}
