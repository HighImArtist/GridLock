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
    for exe in NVSMI_CANDIDATES {
        let (out, _, ok) = ps(&format!("(& '{}' {} 2>$null)", exe, query_args));
        if ok && !out.trim().is_empty() {
            return Some(out.trim().to_string());
        }
    }
    None
}

// Resolve a working nvidia-smi path for write operations (where we need the
// exit status, not just stdout). Falls back to the bare name if none respond.
// The probe spawns up to 3 PowerShells, so the resolved path is cached for the
// process lifetime — the driver's install location doesn't move while we run.
static NVSMI_EXE: Lazy<Mutex<Option<String>>> = Lazy::new(|| Mutex::new(None));

pub fn nvidia_smi_exe() -> String {
    if let Some(cached) = NVSMI_EXE.lock().unwrap().clone() {
        return cached;
    }
    let mut found = NVSMI_CANDIDATES[0].to_string();
    for exe in NVSMI_CANDIDATES {
        let (_, _, ok) = ps(&format!("(& '{}' -L 2>$null)", exe));
        if ok {
            found = exe.to_string();
            break;
        }
    }
    *NVSMI_EXE.lock().unwrap() = Some(found.clone());
    found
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
