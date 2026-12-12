//! DeBloater on Windows (1.3.0): every program in Settings > Apps, removed
//! with the program's own uninstaller.
//!
//! The list comes from the same registry keys Settings reads (the Uninstall
//! keys of the machine, 64- and 32-bit, and of the user). An entry is listed
//! when it has a name and an uninstaller, is not a Windows component or an
//! update, and is not on [`KEEP`]: runtimes that games and other programs
//! need, Edge and WebView2, WSL, WireGuard (the VPN Manager uses it), the
//! graphics driver and GridLock itself.
//!
//! The UI only ever names an entry by its id (a hash of where it is in the
//! registry). Removing re-reads the registry, checks the entry again, and
//! starts the command the entry itself names, as Settings does. Programs
//! installed for the whole PC are started with a request for admin rights
//! (Windows asks); programs installed for this user only run as the user.
//! GridLock waits until the uninstaller and anything it started have closed,
//! then checks that the entry is gone.

use serde::Serialize;

/// The three places Windows lists installed programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    Machine64,
    Machine32,
    User,
}

impl Hive {
    pub const ALL: [Hive; 3] = [Hive::Machine64, Hive::Machine32, Hive::User];

    pub fn key(self) -> &'static str {
        match self {
            Hive::Machine64 => "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            Hive::Machine32 => "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            Hive::User => "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Hive::Machine64 => "m64",
            Hive::Machine32 => "m32",
            Hive::User => "u",
        }
    }

    /// Installed for the whole PC: removing it needs admin rights.
    pub fn machine(self) -> bool {
        self != Hive::User
    }
}

/// One Uninstall entry as read from the registry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub hive: Option<Hive>,
    /// The subkey name (a product code for Windows Installer programs).
    pub key: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub uninstall: String,
    pub windows_installer: bool,
    pub system_component: bool,
    pub no_remove: bool,
    /// `ParentKeyName` set: an update or add-on of another entry.
    pub child: bool,
    pub release_type: String,
    pub size_kb: u64,
}

/// What the DeBloater shows for one program.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub size_kb: u64,
    /// Installed for the whole PC (Windows asks for admin rights to remove it).
    pub machine: bool,
}

/// Programs GridLock never removes, by the start of their name (any case).
pub const KEEP: &[&str] = &[
    "Microsoft Visual C++",
    "Microsoft .NET",
    "Microsoft ASP.NET",
    "Microsoft Windows Desktop Runtime",
    "Windows App Runtime",
    "Microsoft Windows App Runtime",
    "Microsoft DirectX",
    "Microsoft Edge",
    "Microsoft Update Health Tools",
    "Update for Windows",
    "Windows Subsystem for Linux",
    "Windows Software Development Kit",
    "PowerShell",
    "WireGuard",
    "GridLock",
    "NVIDIA Graphics Driver",
    "AMD Software",
];

/// The UI's id for an entry: where it is, hashed (registry names can hold
/// any character; the id must pass the protocol's argument check).
pub fn id_for(hive: Hive, key: &str) -> String {
    let h = crate::config_digest(&key.to_lowercase());
    format!("{}-{}", hive.tag(), &h[..20])
}

pub fn kept(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    KEEP.iter().any(|k| n.starts_with(&k.to_lowercase()))
}

/// Whether the DeBloater lists (and may remove) this entry.
pub fn listed(e: &Entry) -> bool {
    let update = matches!(e.release_type.to_lowercase().as_str(), "update" | "hotfix" | "security update" | "servicepack");
    !e.name.trim().is_empty()
        && (!e.uninstall.trim().is_empty() || msi_product(e).is_some())
        && !e.system_component
        && !e.no_remove
        && !e.child
        && !update
        && !kept(&e.name)
}

/// `{GUID}` (Windows Installer product code).
pub fn is_guid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 38
        && b[0] == b'{'
        && b[37] == b'}'
        && b[1..37].iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

/// The product code of a Windows Installer entry.
fn msi_product(e: &Entry) -> Option<&str> {
    (e.windows_installer && is_guid(&e.key)).then_some(e.key.as_str())
}

/// The program to start and its arguments. A Windows Installer entry is
/// removed with `msiexec /x {code}` (its `UninstallString` often says `/I`,
/// which opens the repair screen); anything else runs its `UninstallString`.
/// An unquoted path with spaces is resolved the way Windows does it: the
/// shortest leading part that is an existing file wins.
pub fn command(e: &Entry, system32: &str, exists: impl Fn(&str) -> bool) -> Option<(String, String)> {
    if let Some(code) = msi_product(e) {
        return Some((format!("{system32}\\msiexec.exe"), format!("/x {code}")));
    }
    split_command(&e.uninstall, exists)
}

pub fn split_command(cmd: &str, exists: impl Fn(&str) -> bool) -> Option<(String, String)> {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return None;
    }
    if let Some(rest) = cmd.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim();
        return (!exe.is_empty()).then(|| (exe.to_string(), rest[end + 1..].trim().to_string()));
    }
    let parts: Vec<&str> = cmd.split(' ').collect();
    for i in 1..=parts.len() {
        let candidate = parts[..i].join(" ");
        let found = if exists(&candidate) {
            Some(candidate.clone())
        } else if !candidate.to_lowercase().ends_with(".exe") && exists(&format!("{candidate}.exe")) {
            Some(format!("{candidate}.exe"))
        } else {
            None
        };
        if let Some(exe) = found {
            return Some((exe, parts[i..].join(" ").trim().to_string()));
        }
    }
    // A bare tool name (`MsiExec.exe /X…`, `rundll32 …`): Windows finds it.
    Some((parts[0].to_string(), parts[1..].join(" ").trim().to_string()))
}

/// `%Name%` replaced from `lookup` (REG_EXPAND_SZ values); unknown names stay.
pub fn expand(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => match lookup(&after[..end]) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The listed programs, sorted by name, one per name and version (a program
/// can sit in both machine views).
pub fn programs_from(entries: &[Entry]) -> Vec<Program> {
    let mut out: Vec<Program> = entries
        .iter()
        .filter(|e| listed(e))
        .filter_map(|e| {
            let hive = e.hive?;
            Some(Program {
                id: id_for(hive, &e.key),
                name: e.name.trim().to_string(),
                version: e.version.trim().to_string(),
                publisher: e.publisher.trim().to_string(),
                size_kb: e.size_kb,
                machine: hive.machine(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.version.cmp(&b.version)));
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name) && a.version == b.version && a.machine == b.machine);
    out
}

// ── Windows: read the registry, run the uninstaller ─────────

#[cfg(windows)]
fn text(key: &str, name: &str) -> String {
    use gridlock_core::Value;
    match crate::windows::io::reg_read(key, name) {
        Ok(Some(Value::Text(s))) => s,
        // REG_EXPAND_SZ comes back raw (the reader never expands).
        Ok(Some(Value::Raw { ty: 2, bytes })) => {
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            expand(&String::from_utf16_lossy(&units[..end]), |n| std::env::var(n).ok())
        }
        _ => String::new(),
    }
}

#[cfg(windows)]
fn dword(key: &str, name: &str) -> u32 {
    match crate::windows::io::reg_read(key, name) {
        Ok(Some(gridlock_core::Value::U32(v))) => v,
        _ => 0,
    }
}

#[cfg(windows)]
pub fn read_entries() -> Vec<Entry> {
    let mut out = Vec::new();
    for hive in Hive::ALL {
        for key in crate::windows::io::subkey_names(hive.key()).unwrap_or_default() {
            let k = format!("{}\\{key}", hive.key());
            out.push(Entry {
                hive: Some(hive),
                name: text(&k, "DisplayName"),
                version: text(&k, "DisplayVersion"),
                publisher: text(&k, "Publisher"),
                uninstall: text(&k, "UninstallString"),
                windows_installer: dword(&k, "WindowsInstaller") == 1,
                system_component: dword(&k, "SystemComponent") == 1,
                no_remove: dword(&k, "NoRemove") == 1,
                child: !text(&k, "ParentKeyName").is_empty(),
                release_type: text(&k, "ReleaseType"),
                size_kb: u64::from(dword(&k, "EstimatedSize")),
                key,
            });
        }
    }
    out
}

/// The DeBloater's "Installed programs": `{ ok, programs }`.
pub fn list(p: &crate::Platform) -> serde_json::Value {
    if p.is_simulated() {
        return serde_json::json!({ "ok": true, "programs": [] });
    }
    #[cfg(windows)]
    {
        serde_json::json!({ "ok": true, "programs": programs_from(&read_entries()) })
    }
    #[cfg(not(windows))]
    serde_json::json!({ "ok": false, "error": "Settings > Apps is a Windows list" })
}

/// The live entry behind a UI id, if the DeBloater may remove it.
#[cfg(windows)]
pub fn find(id: &str) -> Option<Entry> {
    read_entries().into_iter().find(|e| e.hive.is_some_and(|h| id_for(h, &e.key) == id) && listed(e))
}

/// An action argument: an id of a listed program.
pub fn removal_allowed(id: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        find(id).map(|_| ()).ok_or_else(|| "that program is not in the list GridLock removes (it may be gone already)".to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        Err("Settings > Apps is a Windows list".into())
    }
}

#[cfg(windows)]
pub fn uninstall(id: &str) -> gridlock_core::protocol::Response {
    use gridlock_core::protocol::Response;
    let Some(e) = find(id) else {
        return Response::err("That program is not in the list GridLock removes (it may be gone already).");
    };
    let Some(hive) = e.hive else { return Response::err("unknown program") };
    let system32 = crate::windows::system_dir();
    let Some((exe, args)) = command(&e, &system32, |p| std::path::Path::new(p).is_file()) else {
        return Response::err(format!("{} names no uninstaller.", e.name));
    };
    // Only commands from the machine keys (writable by admins only) are
    // started with a request for admin rights.
    let pid = match start(&exe, &args, hive.machine()) {
        Ok(pid) => pid,
        Err(err) => return Response::err(format!("{}: {err}", e.name)),
    };
    wait_for_tree(pid, std::time::Duration::from_secs(60 * 60), || find(id).is_none());
    // Some uninstallers remove their entry a moment after they close.
    for _ in 0..20 {
        if find(id).is_none() {
            return Response::ok(format!("Removed {}", e.name), serde_json::Value::Null);
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Response::err(format!("{} is still installed: its uninstaller was cancelled or did not finish.", e.name))
}

/// Start like a double click; `elevate` asks Windows for admin rights.
#[cfg(windows)]
fn start(exe: &str, args: &str, elevate: bool) -> Result<u32, String> {
    use ::windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use ::windows::Win32::System::Threading::GetProcessId;
    use ::windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use ::windows::core::PCWSTR;
    let (file, params, verb) =
        (crate::windows::wide(exe), crate::windows::wide(args), crate::windows::wide(if elevate { "runas" } else { "open" }));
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
            "you answered No to Windows' question, so nothing was removed".into()
        } else {
            format!("its uninstaller couldn't be started ({e})")
        });
    }
    if info.hProcess.is_invalid() {
        return Ok(0);
    }
    // SAFETY: a valid process handle because of SEE_MASK_NOCLOSEPROCESS.
    unsafe {
        let pid = GetProcessId(info.hProcess);
        let _ = CloseHandle(info.hProcess);
        Ok(pid)
    }
}

/// Wait until `root` and every process it started (and they started) have
/// exited, `done` says so early, or `limit` passes. Many uninstallers copy
/// themselves to the temp folder, start the copy and exit at once.
#[cfg(windows)]
fn wait_for_tree(root: u32, limit: std::time::Duration, done: impl Fn() -> bool) {
    use std::collections::HashSet;
    let end = std::time::Instant::now() + limit;
    let mut tree: HashSet<u32> = HashSet::from([root]);
    let mut polls = 0u32;
    while std::time::Instant::now() < end {
        let procs = processes();
        let alive: HashSet<u32> = procs.iter().map(|(pid, _)| *pid).collect();
        // Children of anything in the tree join it; exited ones leave.
        loop {
            let before = tree.len();
            for (pid, parent) in &procs {
                if tree.contains(parent) && *pid != 0 {
                    tree.insert(*pid);
                }
            }
            if tree.len() == before {
                break;
            }
        }
        tree.retain(|pid| alive.contains(pid));
        if tree.is_empty() || root == 0 {
            return;
        }
        // The registry is read every few seconds, not every poll.
        polls += 1;
        if polls.is_multiple_of(6) && done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// (pid, parent pid) of every running process.
#[cfg(windows)]
fn processes() -> Vec<(u32, u32)> {
    use ::windows::Win32::Foundation::CloseHandle;
    use ::windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is closed below; the entry's size is set.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            out.push((e.th32ProcessID, e.th32ParentProcessID));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, uninstall: &str) -> Entry {
        Entry { hive: Some(Hive::Machine64), key: name.into(), name: name.into(), uninstall: uninstall.into(), ..Default::default() }
    }

    #[test]
    fn what_is_listed() {
        assert!(listed(&entry("Notepad++ (64-bit x64)", "\"C:\\Program Files\\Notepad++\\uninstall.exe\"")));
        // No name, no uninstaller, components, updates, add-ons, NoRemove.
        assert!(!listed(&entry("", "x.exe")));
        assert!(!listed(&entry("Thing", "  ")));
        assert!(!listed(&Entry { system_component: true, ..entry("Thing", "x.exe") }));
        assert!(!listed(&Entry { no_remove: true, ..entry("Thing", "x.exe") }));
        assert!(!listed(&Entry { child: true, ..entry("Thing", "x.exe") }));
        assert!(!listed(&Entry { release_type: "Security Update".into(), ..entry("Thing", "x.exe") }));
        // Kept whatever the case: runtimes, Edge/WebView2, WSL, WireGuard, GridLock, GPU driver.
        for name in [
            "Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.40.33810",
            "Microsoft .NET Runtime - 8.0.6 (x64)",
            "Microsoft Windows Desktop Runtime - 8.0.6 (x64)",
            "Microsoft Edge",
            "Microsoft Edge WebView2 Runtime",
            "Windows Subsystem for Linux",
            "WireGuard",
            "gridlock",
            "NVIDIA Graphics Driver 566.36",
            "AMD Software",
        ] {
            assert!(!listed(&entry(name, "x.exe")), "{name}");
        }
        // A Windows Installer entry needs no UninstallString.
        let msi = Entry {
            key: "{23170F69-40C1-2702-2409-000001000000}".into(),
            windows_installer: true,
            ..entry("7-Zip 24.09 (x64 edition)", "")
        };
        assert!(listed(&msi));
    }

    #[test]
    fn ids_are_stable_and_protocol_safe() {
        let a = id_for(Hive::Machine64, "{23170F69-40C1-2702-2409-000001000000}");
        assert_eq!(a, id_for(Hive::Machine64, "{23170f69-40c1-2702-2409-000001000000}"));
        assert_ne!(a, id_for(Hive::Machine32, "{23170F69-40C1-2702-2409-000001000000}"));
        assert_ne!(a, id_for(Hive::User, "{23170F69-40C1-2702-2409-000001000000}"));
        for id in [a, id_for(Hive::User, "Mozilla Firefox 120.0 (x64 en-US)"), id_for(Hive::Machine32, "ü & \"quotes\" %x%")] {
            assert!(gridlock_core::protocol::valid_arg(&id), "{id}");
        }
    }

    #[test]
    fn guid() {
        assert!(is_guid("{23170F69-40C1-2702-2409-000001000000}"));
        assert!(!is_guid("23170F69-40C1-2702-2409-000001000000"));
        assert!(!is_guid("{23170F69-40C1-2702-2409-00000100000Z}"));
        assert!(!is_guid("Notepad++"));
    }

    #[test]
    fn commands() {
        let files = ["C:\\Program Files\\My App\\unins000.exe", "C:\\Program Files\\Tool\\remove"];
        let exists = |p: &str| files.contains(&p);
        let e = |u: &str| entry("App", u);
        // Quoted path with arguments.
        assert_eq!(
            command(&e("\"C:\\Program Files\\My App\\unins000.exe\" /SILENT"), "C:\\Windows\\System32", exists),
            Some(("C:\\Program Files\\My App\\unins000.exe".into(), "/SILENT".into()))
        );
        // Unquoted path with spaces: the existing file wins.
        assert_eq!(
            command(&e("C:\\Program Files\\My App\\unins000.exe /x"), "C:\\Windows\\System32", exists),
            Some(("C:\\Program Files\\My App\\unins000.exe".into(), "/x".into()))
        );
        // `.exe` added the way Windows adds it.
        assert_eq!(
            command(&e("C:\\Program Files\\Tool\\remove /all"), "C:\\Windows\\System32", |p: &str| p
                == "C:\\Program Files\\Tool\\remove.exe"),
            Some(("C:\\Program Files\\Tool\\remove.exe".into(), "/all".into()))
        );
        // A bare tool name stays for Windows to find.
        assert_eq!(
            command(&e("rundll32.exe dfshim.dll,ShArpMaintain x"), "C:\\W", exists),
            Some(("rundll32.exe".into(), "dfshim.dll,ShArpMaintain x".into()))
        );
        // Windows Installer: always /x with the product code, from System32.
        let msi = Entry {
            key: "{23170F69-40C1-2702-2409-000001000000}".into(),
            windows_installer: true,
            ..e("MsiExec.exe /I{23170F69-40C1-2702-2409-000001000000}")
        };
        assert_eq!(
            command(&msi, "C:\\Windows\\System32", exists),
            Some(("C:\\Windows\\System32\\msiexec.exe".into(), "/x {23170F69-40C1-2702-2409-000001000000}".into()))
        );
        // Nothing to run.
        assert_eq!(command(&e("   "), "C:\\W", exists), None);
        assert_eq!(command(&e("\"unterminated"), "C:\\W", exists), None);
        assert_eq!(command(&e("\"\" /x"), "C:\\W", exists), None);
    }

    #[test]
    fn expand_names() {
        let look = |n: &str| match n {
            "ProgramFiles" => Some("C:\\Program Files".to_string()),
            _ => None,
        };
        assert_eq!(expand("%ProgramFiles%\\App\\u.exe", look), "C:\\Program Files\\App\\u.exe");
        assert_eq!(expand("100% sure %Nope% %", look), "100% sure %Nope% %");
        assert_eq!(expand("%%", look), "%%");
    }

    #[test]
    fn programs_sorted_and_deduplicated() {
        let mut b = entry("beta", "b.exe");
        b.version = "2".into();
        let a = entry("Alpha", "a.exe");
        let mut a32 = entry("Alpha", "a.exe");
        a32.hive = Some(Hive::Machine32);
        let user = Entry { hive: Some(Hive::User), ..entry("Gamma", "g.exe") };
        let kept = entry("Microsoft Edge", "e.exe");
        let list = programs_from(&[b, a, a32, user, kept]);
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "Gamma"]);
        assert!(list[0].machine && !list[2].machine);
    }

    #[test]
    fn simulated_list_is_empty_and_removal_is_refused_off_windows() {
        let t = tempfile::tempdir().unwrap();
        let p = crate::Platform::simulated(t.path().to_path_buf());
        assert_eq!(list(&p)["programs"].as_array().map(Vec::len), Some(0));
        if !cfg!(windows) {
            assert!(removal_allowed("m64-0123456789abcdef0123").is_err());
        }
    }
}
