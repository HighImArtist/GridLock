// Driver updates — inventory, problem devices, and driver updates from Windows
// Update. Everything goes through Microsoft's own surfaces:
//   * inventory: Win32_PnPSignedDriver / Win32_PnPEntity (read-only WMI)
//   * updates:   the Windows Update Agent COM API (Microsoft.Update.Session),
//                the same engine Settings > Windows Update > Optional updates uses
// GridLock never downloads a vendor driver itself; for GPUs it points at the
// vendor's official tool (fixed URL allowlist, shown as copyable text).
//
// Installs are long (download + install per update), so `drv_wu_install`
// returns at once and streams progress as `driver_install_progress` events,
// ending with one `driver_install_done` event. A process-wide flag stops two
// installs from running at the same time.
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Emitter;

// ── Pure helpers (unit-tested) ───────────────────────────────

/// Human meaning of a Device Manager problem code
/// (Win32_PnPEntity.ConfigManagerErrorCode / CM_PROB_*).
pub fn cm_error_meaning(code: u32) -> &'static str {
    match code {
        0 => "Working properly.",
        1 => "Not configured correctly (code 1). Reinstall or update the driver.",
        3 => "The driver may be corrupted, or Windows is low on memory (code 3). Reinstall the driver.",
        9 => "Windows cannot identify this hardware (code 9). The device firmware or driver reports an invalid ID.",
        10 => "This device cannot start (code 10). Usually a missing, wrong or outdated driver.",
        12 => "Not enough free resources for this device (code 12). Disable another device or check BIOS settings.",
        14 => "Needs a restart before it can work (code 14).",
        16 => "Windows cannot identify all the resources this device uses (code 16).",
        18 => "The driver needs to be reinstalled (code 18).",
        19 => "Configuration in the registry is incomplete or damaged (code 19). Uninstall and reinstall the device.",
        21 => "Windows is removing this device (code 21). Restart to finish.",
        22 => "This device is disabled (code 22). Enable it in Device Manager if you need it.",
        24 => "The device is not present, not working, or missing drivers (code 24).",
        28 => "No driver is installed for this device (code 28).",
        29 => "Disabled by the device firmware (code 29). Check the BIOS / UEFI settings.",
        31 => "Windows cannot load the driver for this device (code 31).",
        32 => "The driver's service is disabled (code 32).",
        33 => "Windows cannot determine which resources this device needs (code 33).",
        34 => "Windows cannot determine this device's settings (code 34). Check its documentation.",
        35 => "The system firmware lacks information for this device (code 35). A BIOS / UEFI update may help.",
        37 => "The driver failed to initialise (code 37). Reinstall or update the driver.",
        38 => "A previous copy of the driver is still in memory (code 38). Restart the PC.",
        39 => "The driver is corrupted or missing (code 39). Reinstall the driver.",
        40 => "The driver's registry entry is invalid (code 40). Reinstall the driver.",
        41 => "The driver loaded but cannot find the hardware (code 41).",
        42 => "A duplicate device is present (code 42). Restart the PC.",
        43 => "Windows stopped this device because it reported problems (code 43). Often a failing GPU/USB device or a bad driver.",
        44 => "An application or service shut this device down (code 44). Restart the PC.",
        45 => "This device is not connected (code 45). Normal for unplugged hardware.",
        46 => "Windows is shutting down, so the device is unavailable (code 46).",
        47 => "Prepared for safe removal (code 47). Unplug and reconnect it.",
        48 => "The driver was blocked because it has known problems with Windows (code 48). Get an updated driver from the vendor.",
        49 => "The system registry is too large (code 49).",
        50 => "Windows cannot apply all of this device's properties (code 50).",
        51 => "Waiting on another device to start (code 51).",
        52 => "Windows cannot verify the driver's digital signature (code 52). Install a signed driver.",
        53 => "Reserved for use by the Windows kernel debugger (code 53).",
        54 => "The device failed and is being reset (code 54).",
        _ => "Device Manager reports a problem with this device.",
    }
}

/// Windows Update Agent `OperationResultCode`.
pub fn wu_result_label(code: i64) -> &'static str {
    match code {
        0 => "not started",
        1 => "in progress",
        2 => "succeeded",
        3 => "succeeded with errors",
        4 => "failed",
        5 => "aborted",
        _ => "unknown",
    }
}

/// Windows Update update ids are GUIDs: 8-4-4-4-12 hex digits. Anything else is
/// refused before it gets near PowerShell.
pub fn is_update_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    b.iter().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => *c == b'-',
        _ => c.is_ascii_hexdigit(),
    })
}

/// Pull a driver version out of a Windows Update title such as
/// "NVIDIA - Display - 31.0.15.3742" or "Intel Corporation - Net - 23.20.0.4".
/// The version is the last dotted all-numeric token with 2–4 parts.
pub fn version_from_title(title: &str) -> Option<String> {
    title
        .split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')')
        .rev()
        .find(|tok| {
            let parts: Vec<&str> = tok.split('.').collect();
            (2..=4).contains(&parts.len())
                && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|s| s.to_string())
}

/// GPU vendor from an adapter name.
pub fn gpu_vendor(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    if n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") {
        Some("nvidia")
    } else if n.contains("amd") || n.contains("radeon") || n.contains("advanced micro") {
        Some("amd")
    } else if n.contains("intel") || n.contains("arc ") || n.ends_with(" arc") {
        Some("intel")
    } else {
        None
    }
}

/// Official vendor driver tools. Fixed allowlist: the UI shows these as
/// copyable text; GridLock never downloads vendor drivers.
pub fn vendor_tool(vendor: &str) -> Option<(&'static str, &'static str, &'static str)> {
    // (vendor label, tool, https url)
    Some(match vendor {
        "nvidia" => ("NVIDIA", "NVIDIA App (GeForce drivers)", "https://www.nvidia.com/en-us/software/nvidia-app/"),
        "amd" => ("AMD", "AMD Software: Adrenalin Edition", "https://www.amd.com/en/support/download/drivers.html"),
        "intel" => ("Intel", "Intel Driver & Support Assistant", "https://www.intel.com/content/www/us/en/support/detect.html"),
        _ => return None,
    })
}

/// ConvertTo-Json renders a one-element collection as a bare object and an
/// empty one as null; normalise to a list.
pub fn as_list(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

fn parse_json(out: &str) -> Option<Value> {
    // The JSON is the last non-empty line (WMI/COM noise can precede it).
    let line = out.lines().rev().find(|l| !l.trim().is_empty())?;
    serde_json::from_str(line.trim()).ok()
}

// ── Inventory ────────────────────────────────────────────────

const INVENTORY_PS: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$want = @{ 'DISPLAY'='gpu'; 'NET'='network'; 'MEDIA'='audio'; 'SCSIADAPTER'='storage'; 'HDC'='storage'; 'SYSTEM'='chipset' }
$drv = @(Get-CimInstance Win32_PnPSignedDriver | Where-Object {
  $_.DeviceClass -and $want.ContainsKey($_.DeviceClass.ToUpper()) -and $_.DeviceName
} | ForEach-Object {
  $cat = $want[$_.DeviceClass.ToUpper()]
  # SYSTEM holds hundreds of generic Microsoft devices; keep only vendor
  # chipset drivers (Intel / AMD) so the list stays meaningful.
  if ($cat -eq 'chipset' -and ($_.DriverProviderName -match '^Microsoft' -or $_.Manufacturer -notmatch 'Intel|AMD|Advanced Micro')) { return }
  [pscustomobject]@{
    category = $cat
    name     = [string]$_.DeviceName
    provider = [string]$_.DriverProviderName
    version  = [string]$_.DriverVersion
    date     = $(if ($_.DriverDate) { ([datetime]$_.DriverDate).ToString('yyyy-MM-dd') } else { '' })
    inf      = [string]$_.InfName
    signed   = [bool]$_.IsSigned
  }
})
$prob = @(Get-CimInstance Win32_PnPEntity | Where-Object { $_.ConfigManagerErrorCode -ne 0 -and $_.ConfigManagerErrorCode -ne $null } | ForEach-Object {
  [pscustomobject]@{ name = [string]$(if ($_.Name) { $_.Name } else { $_.DeviceID }); class = [string]$_.PNPClass; code = [int]$_.ConfigManagerErrorCode; present = [bool]$_.Present }
})
$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { [string]$_.Name })
ConvertTo-Json -Compress -Depth 4 -InputObject ([pscustomobject]@{ drivers = $drv; problems = $prob; gpus = $gpus })
"#;

#[tauri::command(async)]
pub fn drv_inventory() -> Value {
    let (out, err, _) = crate::util::ps(INVENTORY_PS);
    let Some(v) = parse_json(&out) else {
        return json!({ "ok": false, "error": if err.is_empty() { "Could not read the driver inventory.".to_string() } else { err } });
    };
    // Dedupe identical rows (multi-function devices report the same driver many times).
    let mut seen = std::collections::HashSet::new();
    let mut drivers: Vec<Value> = as_list(&v["drivers"])
        .into_iter()
        .filter(|d| {
            seen.insert(format!(
                "{}|{}|{}",
                d["category"].as_str().unwrap_or(""),
                d["name"].as_str().unwrap_or(""),
                d["version"].as_str().unwrap_or("")
            ))
        })
        .collect();
    let order = |c: &str| ["gpu", "chipset", "network", "audio", "storage"].iter().position(|x| *x == c).unwrap_or(9);
    drivers.sort_by(|a, b| {
        order(a["category"].as_str().unwrap_or(""))
            .cmp(&order(b["category"].as_str().unwrap_or("")))
            .then_with(|| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")))
    });
    let problems: Vec<Value> = as_list(&v["problems"])
        .into_iter()
        .map(|p| {
            let code = p["code"].as_u64().unwrap_or(0) as u32;
            json!({
                "name": p["name"], "class": p["class"], "code": code,
                "present": p["present"].as_bool().unwrap_or(true),
                "meaning": cm_error_meaning(code),
            })
        })
        .collect();
    let mut vendors: Vec<&str> = Vec::new();
    let gpus: Vec<Value> = as_list(&v["gpus"])
        .into_iter()
        .filter_map(|g| g.as_str().map(|s| s.to_string()))
        .map(|name| {
            let vendor = gpu_vendor(&name);
            if let Some(vd) = vendor {
                if !vendors.contains(&vd) {
                    vendors.push(vd);
                }
            }
            json!({ "name": name, "vendor": vendor })
        })
        .collect();
    let tools: Vec<Value> = vendors
        .iter()
        .filter_map(|v| vendor_tool(v))
        .map(|(vendor, tool, url)| json!({ "vendor": vendor, "tool": tool, "url": url }))
        .collect();
    json!({ "ok": true, "drivers": drivers, "problems": problems, "gpus": gpus, "vendor_tools": tools })
}

// ── Windows Update: search ───────────────────────────────────

const SEARCH_PS: &str = r#"
$ErrorActionPreference = 'Stop'
try {
  $s = New-Object -ComObject Microsoft.Update.Session
  $s.ClientApplicationID = 'GridLock'
  $q = $s.CreateUpdateSearcher()
  $r = $q.Search("IsInstalled=0 and Type='Driver'")
  $list = @(foreach ($u in $r.Updates) {
    [pscustomobject]@{
      id           = [string]$u.Identity.UpdateID
      title        = [string]$u.Title
      driver_class = [string]$u.DriverClass
      provider     = [string]$u.DriverProvider
      manufacturer = [string]$u.DriverManufacturer
      model        = [string]$u.DriverModel
      date         = $(try { if ($u.DriverVerDate) { ([datetime]$u.DriverVerDate).ToString('yyyy-MM-dd') } else { '' } } catch { '' })
      size         = [int64]$u.MaxDownloadSize
      downloaded   = [bool]$u.IsDownloaded
    }
  })
  ConvertTo-Json -Compress -Depth 4 -InputObject ([pscustomobject]@{ ok = $true; result_code = [int]$r.ResultCode; updates = $list })
} catch {
  ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ ok = $false; error = $_.Exception.Message; hresult = ('0x{0:X8}' -f $_.Exception.HResult) })
}
"#;

#[tauri::command(async)]
pub fn drv_wu_search() -> Value {
    let (out, err, _) = crate::util::ps(SEARCH_PS);
    let Some(v) = parse_json(&out) else {
        return json!({ "ok": false, "error": if err.is_empty() { "Windows Update did not answer.".to_string() } else { err } });
    };
    if v["ok"].as_bool() != Some(true) {
        let hr = v["hresult"].as_str().unwrap_or("");
        let msg = v["error"].as_str().unwrap_or("Windows Update search failed").trim().to_string();
        return json!({ "ok": false, "error": if hr.is_empty() { msg } else { format!("{msg} ({hr})") } });
    }
    let updates: Vec<Value> = as_list(&v["updates"])
        .into_iter()
        .filter(|u| u["id"].as_str().map(is_update_id).unwrap_or(false))
        .map(|u| {
            let title = u["title"].as_str().unwrap_or("").to_string();
            json!({
                "id": u["id"], "title": title,
                "version": version_from_title(&title),
                "driver_class": u["driver_class"], "provider": u["provider"],
                "manufacturer": u["manufacturer"], "model": u["model"],
                "date": u["date"], "size": u["size"].as_i64().unwrap_or(0),
                "downloaded": u["downloaded"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    json!({ "ok": true, "updates": updates, "result": wu_result_label(v["result_code"].as_i64().unwrap_or(-1)) })
}

// ── Windows Update: install (background, streamed) ───────────

const INSTALL_PS: &str = r#"
$ErrorActionPreference = 'Stop'
function Emit($o) { [Console]::Out.WriteLine((ConvertTo-Json -Compress -Depth 4 -InputObject $o)); [Console]::Out.Flush() }
try {
  $want = @($env:GL_IDS -split ',' | Where-Object { $_ })
  $s = New-Object -ComObject Microsoft.Update.Session
  $s.ClientApplicationID = 'GridLock'
  Emit ([pscustomobject]@{ stage = 'search'; msg = 'Looking up the selected updates on Windows Update' })
  $r = $s.CreateUpdateSearcher().Search("IsInstalled=0 and Type='Driver'")
  $sel = @()
  foreach ($u in $r.Updates) { if ($want -contains [string]$u.Identity.UpdateID) { $sel += $u } }
  $found = @($sel | ForEach-Object { [string]$_.Identity.UpdateID })
  $missing = @($want | Where-Object { $found -notcontains $_ })
  $results = @(); $reboot = $false; $i = 0
  foreach ($u in $sel) {
    $i++
    $id = [string]$u.Identity.UpdateID
    try {
      if (-not $u.EulaAccepted) { $u.AcceptEula() }
      $one = New-Object -ComObject Microsoft.Update.UpdateColl
      [void]$one.Add($u)
      Emit ([pscustomobject]@{ stage = 'download'; index = $i; total = $sel.Count; title = [string]$u.Title })
      $d = $s.CreateUpdateDownloader(); $d.Updates = $one
      $dr = $d.Download()
      if ($dr.ResultCode -ne 2 -and $dr.ResultCode -ne 3) {
        $results += [pscustomobject]@{ id = $id; title = [string]$u.Title; stage = 'download'; code = [int]$dr.ResultCode; hresult = ('0x{0:X8}' -f $dr.HResult); reboot = $false }
        continue
      }
      Emit ([pscustomobject]@{ stage = 'install'; index = $i; total = $sel.Count; title = [string]$u.Title })
      $inst = $s.CreateUpdateInstaller(); $inst.Updates = $one; $inst.AllowSourcePrompts = $false
      $ir = $inst.Install()
      $ur = $ir.GetUpdateResult(0)
      if ($ur.RebootRequired) { $reboot = $true }
      $results += [pscustomobject]@{ id = $id; title = [string]$u.Title; stage = 'install'; code = [int]$ur.ResultCode; hresult = ('0x{0:X8}' -f $ur.HResult); reboot = [bool]$ur.RebootRequired }
    } catch {
      $results += [pscustomobject]@{ id = $id; title = [string]$u.Title; stage = 'error'; code = 4; hresult = ('0x{0:X8}' -f $_.Exception.HResult); reboot = $false; error = $_.Exception.Message }
    }
  }
  Emit ([pscustomobject]@{ stage = 'done'; ok = $true; results = $results; missing = $missing; reboot = $reboot })
} catch {
  Emit ([pscustomobject]@{ stage = 'done'; ok = $false; error = $_.Exception.Message; hresult = ('0x{0:X8}' -f $_.Exception.HResult) })
}
"#;

static INSTALL_BUSY: AtomicBool = AtomicBool::new(false);

/// Validate the selection: 1..=50 GUID-shaped ids, deduplicated.
pub fn validate_ids(ids: &[String]) -> Result<Vec<String>, &'static str> {
    if ids.is_empty() {
        return Err("No updates selected.");
    }
    if ids.len() > 50 {
        return Err("Too many updates selected (max 50).");
    }
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim().to_ascii_lowercase();
        if !is_update_id(&id) {
            return Err("Invalid update id.");
        }
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Shape a per-update result line for the UI (adds a readable status).
fn shape_result(r: &Value) -> Value {
    let code = r["code"].as_i64().unwrap_or(-1);
    json!({
        "id": r["id"], "title": r["title"], "stage": r["stage"],
        "code": code, "status": wu_result_label(code), "hresult": r["hresult"],
        "reboot": r["reboot"].as_bool().unwrap_or(false),
        "error": r["error"],
        "ok": code == 2 || code == 3,
    })
}

#[tauri::command]
pub fn drv_wu_install(app: tauri::AppHandle, ids: Vec<String>) -> Value {
    if !crate::regcore::is_elevated() {
        return json!({ "ok": false, "needs_admin": true,
            "error": "Installing driver updates needs administrator rights. Restart GridLock as administrator." });
    }
    let ids = match validate_ids(&ids) {
        Ok(v) => v,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    if INSTALL_BUSY.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "error": "A driver install is already running." });
    }
    std::thread::spawn(move || {
        let joined = ids.join(",");
        let mut done_sent = false;
        let res = ps_stream(INSTALL_PS, &[("GL_IDS", &joined)], |line| {
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { return };
            if v["stage"] == "done" {
                done_sent = true;
                let results: Vec<Value> = as_list(&v["results"]).iter().map(shape_result).collect();
                let err = match (v["error"].as_str(), v["hresult"].as_str()) {
                    (Some(e), Some(h)) => Some(format!("{} ({h})", e.trim())),
                    (Some(e), None) => Some(e.trim().to_string()),
                    _ => None,
                };
                let _ = app.emit("driver_install_done", json!({
                    "ok": v["ok"].as_bool().unwrap_or(false),
                    "results": results,
                    "missing": as_list(&v["missing"]),
                    "reboot": v["reboot"].as_bool().unwrap_or(false),
                    "error": err,
                }));
            } else {
                let _ = app.emit("driver_install_progress", v);
            }
        });
        if !done_sent {
            let err = match res {
                Ok(stderr) if !stderr.trim().is_empty() => stderr,
                Ok(_) => "The installer ended without reporting a result.".to_string(),
                Err(e) => e,
            };
            let _ = app.emit("driver_install_done", json!({ "ok": false, "results": [], "missing": [], "reboot": false, "error": err }));
        }
        INSTALL_BUSY.store(false, Ordering::SeqCst);
    });
    json!({ "ok": true, "started": true })
}

/// Mirror of `util::ps_env` (same absolute powershell.exe, same System32-first
/// PATH hardening, hidden window) that hands each stdout line to `on_line` as
/// it arrives instead of buffering until exit. Returns stderr.
fn ps_stream(cmd: &str, env: &[(&str, &str)], mut on_line: impl FnMut(&str)) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};
    #[cfg(target_os = "windows")]
    use std::os::windows::process::CommandExt;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let abs = format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    let exe = if std::path::Path::new(&abs).exists() { abs } else { "powershell".to_string() };
    let hardened = format!(
        "$s=$env:SystemRoot; $env:Path=\"$s\\System32;$s;$s\\System32\\Wbem;$s\\System32\\WindowsPowerShell\\v1.0;$env:Path\"; {cmd}"
    );
    let mut c = Command::new(exe);
    c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-Command", &hardened])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    #[cfg(target_os = "windows")]
    c.creation_flags(crate::util::NO_WINDOW);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    // Drain stderr on its own thread so a chatty stderr can't block stdout.
    let mut stderr = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                on_line(&line);
            }
        }
    }
    let _ = child.wait();
    Ok(err_thread.join().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_id_validation() {
        assert!(is_update_id("0b5d1a2c-3e4f-4a5b-9c8d-7e6f5a4b3c2d"));
        assert!(is_update_id("0B5D1A2C-3E4F-4A5B-9C8D-7E6F5A4B3C2D"));
        assert!(!is_update_id("0b5d1a2c-3e4f-4a5b-9c8d-7e6f5a4b3c2"));
        assert!(!is_update_id("0b5d1a2c-3e4f-4a5b-9c8d-7e6f5a4b3c2dd"));
        assert!(!is_update_id("0b5d1a2c3e4f-4a5b-9c8d-7e6f5a4b3c2d-"));
        assert!(!is_update_id("0b5d1a2c-3e4f-4a5b-9c8d-7e6f5a4b3c2g"));
        assert!(!is_update_id("'; calc; '-3e4f-4a5b-9c8d-7e6f5a4b3c2d"));
        assert!(!is_update_id(""));
    }

    #[test]
    fn validate_ids_dedupes_and_rejects() {
        let a = "0b5d1a2c-3e4f-4a5b-9c8d-7e6f5a4b3c2d".to_string();
        let ok = validate_ids(&[a.clone(), a.to_uppercase(), format!(" {a} ")]).unwrap();
        assert_eq!(ok, vec![a.clone()]);
        assert!(validate_ids(&[]).is_err());
        assert!(validate_ids(&[a.clone(), "x".into()]).is_err());
        assert!(validate_ids(&[format!("{a},{a}")]).is_err());
        assert!(validate_ids(&vec![a; 51]).is_err());
    }

    #[test]
    fn cm_codes_have_meanings() {
        for c in [1u32, 3, 10, 12, 14, 18, 19, 21, 22, 24, 28, 31, 32, 37, 39, 43, 45, 48, 52] {
            let m = cm_error_meaning(c);
            assert!(m.contains(&format!("code {c}")), "{c}: {m}");
        }
        assert_eq!(cm_error_meaning(0), "Working properly.");
        assert!(!cm_error_meaning(999).is_empty());
    }

    #[test]
    fn result_labels() {
        assert_eq!(wu_result_label(2), "succeeded");
        assert_eq!(wu_result_label(4), "failed");
        assert_eq!(wu_result_label(42), "unknown");
    }

    #[test]
    fn version_parsing() {
        assert_eq!(version_from_title("NVIDIA - Display - 31.0.15.3742").as_deref(), Some("31.0.15.3742"));
        assert_eq!(version_from_title("Intel Corporation - Net - 23.20.0.4").as_deref(), Some("23.20.0.4"));
        assert_eq!(version_from_title("Realtek - Audio - 6.0.9500.1 (x64)").as_deref(), Some("6.0.9500.1"));
        assert_eq!(version_from_title("Logitech - HIDClass - 1.2"), Some("1.2".into()));
        assert_eq!(version_from_title("Some driver without version"), None);
        assert_eq!(version_from_title("Thing - 1.2.3.4.5"), None);
    }

    #[test]
    fn vendors() {
        assert_eq!(gpu_vendor("NVIDIA GeForce RTX 4070"), Some("nvidia"));
        assert_eq!(gpu_vendor("AMD Radeon RX 7800 XT"), Some("amd"));
        assert_eq!(gpu_vendor("Intel(R) UHD Graphics 770"), Some("intel"));
        assert_eq!(gpu_vendor("Intel(R) Arc(TM) A770 Graphics"), Some("intel"));
        assert_eq!(gpu_vendor("Microsoft Basic Display Adapter"), None);
        for v in ["nvidia", "amd", "intel"] {
            let (_, _, url) = vendor_tool(v).unwrap();
            assert!(url.starts_with("https://www.") && !url.contains(' '), "{url}");
        }
        assert!(vendor_tool("other").is_none());
    }

    #[test]
    fn list_normalisation() {
        assert!(as_list(&Value::Null).is_empty());
        assert_eq!(as_list(&json!({"a":1})).len(), 1);
        assert_eq!(as_list(&json!([1, 2])).len(), 2);
    }
}
