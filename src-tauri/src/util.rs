// Shared low-level helpers: hidden PowerShell spawns, nvidia-smi location,
// GPU detection, and the global sysinfo handle.
use once_cell::sync::Lazy;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Mutex;
use sysinfo::System;

#[cfg(target_os = "windows")]
pub const NO_WINDOW: u32 = 0x08000000;

pub static SYS: Lazy<Mutex<System>> = Lazy::new(|| Mutex::new(System::new_all()));

// Locate and run an nvidia-smi query, trying PATH first and then the standard
// install locations (the driver drops it in System32, older drivers in NVSMI).
// Returns the trimmed stdout of the first invocation that succeeds.
pub const NVSMI_CANDIDATES: [&str; 3] = [
    "nvidia-smi",
    "C:\\Windows\\System32\\nvidia-smi.exe",
    "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvidia-smi.exe",
];

pub fn nvidia_smi(query_args: &str) -> Option<String> {
    let exe = resolve_nvidia_smi()?;
    let (out, _, ok) = ps(&format!("(& '{}' {} 2>$null)", exe, query_args));
    if ok && !out.trim().is_empty() {
        Some(out.trim().to_string())
    } else {
        None
    }
}

// The first nvidia-smi candidate that answers `-L`, probed once per process
// (up to 3 PowerShell spawns) and cached — including "none found", so machines
// without an NVIDIA GPU don't pay 3 spawns on every telemetry poll. The driver's
// install location doesn't move while we run.
static NVSMI_EXE: Lazy<Mutex<Option<Option<String>>>> = Lazy::new(|| Mutex::new(None));

fn resolve_nvidia_smi() -> Option<String> {
    if let Some(cached) = NVSMI_EXE.lock().unwrap().clone() {
        return cached;
    }
    let found = NVSMI_CANDIDATES
        .iter()
        .find(|exe| ps(&format!("(& '{}' -L 2>$null)", exe)).2)
        .map(|exe| exe.to_string());
    *NVSMI_EXE.lock().unwrap() = Some(found.clone());
    found
}

// Resolve a working nvidia-smi path for write operations (where we need the
// exit status, not just stdout). Falls back to the bare name if none respond.
pub fn nvidia_smi_exe() -> String {
    resolve_nvidia_smi().unwrap_or_else(|| NVSMI_CANDIDATES[0].to_string())
}

/// Quote `s` as a PowerShell single-quoted string literal (including the quotes).
/// PowerShell treats U+2018/2019/201A/201B as single quotes too, so escaping only
/// the ASCII `'` lets a file named `x’;calc;’.exe` break out — every variant is
/// doubled. Prefer `ps_env` for untrusted data; this is for values that must sit
/// inside nested script text (e.g. an -ArgumentList).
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

// Absolute path to the system PowerShell, resolved once. Spawning by absolute
// path (never the bare name) stops a planted powershell.exe on PATH or in the
// working directory from hijacking every system call GridLock makes.
#[cfg(target_os = "windows")]
static PWSH_PATH: Lazy<String> = Lazy::new(|| {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let abs = format!(
        "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        root
    );
    if std::path::Path::new(&abs).exists() {
        abs
    } else {
        "powershell".to_string()
    }
});

pub fn ps(cmd: &str) -> (String, String, bool) {
    ps_env(cmd, &[])
}

/// Like `ps`, but hands untrusted values (file paths, names) to the script as
/// environment variables — the script reads them as `$env:NAME`, so they are
/// never parsed as PowerShell source and need no quoting at all.
pub fn ps_env(cmd: &str, env: &[(&str, &str)]) -> (String, String, bool) {
    // Put the trusted system directories FIRST on PATH for this invocation, so any
    // bare tool name in `cmd` (sfc, dism, chkdsk, netsh, pnputil, powercfg, net…)
    // resolves from System32 instead of an attacker-planted binary earlier on the
    // inherited PATH. The original PATH is appended, so tools outside System32
    // (e.g. winget in WindowsApps) still resolve. This hardens every bare-tool call
    // in the codebase from one place.
    #[cfg(target_os = "windows")]
    let hardened = format!(
        "$s=$env:SystemRoot; $env:Path=\"$s\\System32;$s;$s\\System32\\Wbem;$s\\System32\\WindowsPowerShell\\v1.0;$env:Path\"; {}",
        cmd
    );
    #[cfg(target_os = "windows")]
    let mut c = Command::new(&*PWSH_PATH);
    #[cfg(not(target_os = "windows"))]
    let mut c = Command::new("powershell");
    #[cfg(target_os = "windows")]
    let cmd_arg: &str = &hardened;
    #[cfg(not(target_os = "windows"))]
    let cmd_arg: &str = cmd;
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        cmd_arg,
    ]);
    for (k, v) in env {
        c.env(k, v);
    }
    #[cfg(target_os = "windows")]
    c.creation_flags(NO_WINDOW);
    match c.output() {
        Ok(o) => (
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            String::from_utf8_lossy(&o.stderr).trim().to_string(),
            o.status.success(),
        ),
        Err(e) => (String::new(), e.to_string(), false),
    }
}

// Detect the primary GPU's marketing name and VRAM in GB. Prefers nvidia-smi
// (reports real VRAM and the full "NVIDIA GeForce RTX 3060" name) and falls
// back to WMI. NOTE: WMI's Win32_VideoController.AdapterRAM is a 32-bit field
// that overflows/caps at 4 GB for larger cards, so nvidia-smi is authoritative
// for VRAM whenever it is present.
// Hardware is fixed for the process lifetime; the detection path spawns
// nvidia-smi and up to 3 PowerShells, so the result is computed once.
static GPU_CACHE: Lazy<Mutex<Option<(String, u32)>>> = Lazy::new(|| Mutex::new(None));

pub fn detect_gpu() -> (String, u32) {
    if let Some(cached) = GPU_CACHE.lock().unwrap().clone() {
        return cached;
    }
    let detected = detect_gpu_uncached();
    *GPU_CACHE.lock().unwrap() = Some(detected.clone());
    detected
}

fn detect_gpu_uncached() -> (String, u32) {
    // nvidia-smi: name + total memory (MiB).
    if let Some(nv) = nvidia_smi("--query-gpu=name,memory.total --format=csv,noheader,nounits") {
        if let Some(line) = nv.lines().next() {
            let parts: Vec<&str> = line.split(',').collect();
            let name = parts.first()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let vram_mib = parts
                .get(1)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.0);
            let vram_gb = (vram_mib / 1024.0).round() as u32;
            if !name.is_empty() {
                return (name, vram_gb);
            }
        }
    }
    // WMI fallback for the name (works for any vendor: AMD, Intel, NVIDIA).
    let (gpu, _, _) = ps("(Get-CimInstance Win32_VideoController | Where-Object { $_.AdapterRAM -gt 0 } | Sort-Object AdapterRAM -Descending | Select-Object -First 1).Name");

    // VRAM via the 64-bit registry value (HardwareInformation.qwMemorySize).
    // Win32_VideoController.AdapterRAM is a signed 32-bit field that caps at
    // 4 GB, so the registry is the only reliable WMI-era source for big cards.
    let (qw, _, _) = ps(
        "$best=0; Get-ChildItem 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Class\\{4d36e968-e325-11ce-bfc1-08002be10318}' -ErrorAction SilentlyContinue | ForEach-Object { $v=(Get-ItemProperty $_.PSPath -Name 'HardwareInformation.qwMemorySize' -ErrorAction SilentlyContinue).'HardwareInformation.qwMemorySize'; if ($v -and $v -gt $best) { $best=$v } }; if ($best -gt 0) { [math]::Round($best/1GB) } else { 0 }"
    );
    let mut vram = qw
        .lines()
        .next()
        .unwrap_or("0")
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    if vram == 0 {
        // Last resort: AdapterRAM (capped, but better than nothing for small cards).
        let (gpu_mem, _, _) = ps("[math]::Round((Get-CimInstance Win32_VideoController | Where-Object { $_.AdapterRAM -gt 0 } | Sort-Object AdapterRAM -Descending | Select-Object -First 1).AdapterRAM / 1GB)");
        vram = gpu_mem.trim().parse::<u32>().unwrap_or(0);
    }
    (
        if gpu.trim().is_empty() {
            "Unknown GPU".into()
        } else {
            gpu.trim().to_string()
        },
        vram,
    )
}

/// Run slow, blocking command work (process spawns, UAC waits, SetupAPI, NVAPI)
/// on Tokio's blocking pool. Sync `#[tauri::command]`s run on the UI thread, so
/// anything that can take seconds goes through this from an `async fn` command.
pub async fn blocking<F>(f: F) -> serde_json::Value
where
    F: FnOnce() -> serde_json::Value + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

/// String SID ("S-1-5-21-…") of the user this process runs as, from the token —
/// unlike %USERNAME%, not something another process can redefine.
#[cfg(target_os = "windows")]
pub fn current_user_sid() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut len);
        let _ = CloseHandle(token);
        ok.ok()?;
        let user = std::ptr::read_unaligned(buf.as_ptr() as *const TOKEN_USER);
        let mut s = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).ok()?;
        let out = s.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        out
    }
}
