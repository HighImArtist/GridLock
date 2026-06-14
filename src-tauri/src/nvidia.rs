// ════════════════════════════════════════════════════════════
// NVIDIA TAB — inventory + driver + scheduling state queries
// ════════════════════════════════════════════════════════════
// Read side of the NVIDIA Optimizer panel. All WRITES from that panel go
// through the existing allowlisted `apply_registry` command (HKCU + the
// HKLM\SYSTEM\CurrentControlSet GraphicsDrivers key are both inside the
// allowlist) — no new write surface is added here.
use crate::util::{detect_gpu, nvidia_smi, ps};
use once_cell::sync::Lazy;
use std::sync::Mutex;

// nvidia-smi + 2 PowerShell spawns per call (~1-2s). GPU inventory and driver
// are fixed, but HAGS/Game Mode toggles can change (this very panel writes
// them), so the cache lives 30s instead of forever — fresh enough after an
// Enable/Revert click, instant on every tab open in between.
static NV_CACHE: Lazy<Mutex<Option<(std::time::Instant, serde_json::Value)>>> =
    Lazy::new(|| Mutex::new(None));
const NV_TTL_SECS: u64 = 30;

#[tauri::command]
pub async fn nvidia_info() -> serde_json::Value {
    if let Some((at, cached)) = NV_CACHE.lock().unwrap().clone() {
        if at.elapsed().as_secs() < NV_TTL_SECS {
            return cached;
        }
    }
    tauri::async_runtime::spawn_blocking(|| {
        // GPU inventory straight from nvidia-smi (covers multi-GPU); falls back
        // to the WMI-based detect_gpu for non-NVIDIA / driverless boxes.
        let mut gpus: Vec<serde_json::Value> = Vec::new();
        if let Some(nv) = nvidia_smi("--query-gpu=name,memory.total --format=csv,noheader,nounits") {
            for line in nv.lines() {
                let parts: Vec<&str> = line.split(',').collect();
                let name = parts.first().map(|s| s.trim().to_string()).unwrap_or_default();
                let vram = parts
                    .get(1)
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .map(|m| (m / 1024.0).round() as u32)
                    .unwrap_or(0);
                if !name.is_empty() {
                    gpus.push(serde_json::json!({ "name": name, "vram": vram }));
                }
            }
        }
        if gpus.is_empty() {
            let (name, vram) = detect_gpu();
            gpus.push(serde_json::json!({ "name": name, "vram": vram }));
        }

        let driver = nvidia_smi("--query-gpu=driver_version --format=csv,noheader")
            .and_then(|o| o.lines().next().map(|l| l.trim().to_string()))
            .unwrap_or_default();

        // HAGS (hardware-accelerated GPU scheduling): HwSchMode 2 = on, 1 = off.
        let (hags, _, _) = ps("(Get-ItemProperty 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers' -ErrorAction SilentlyContinue).HwSchMode");
        // Windows Game Mode (default ON when the value is absent).
        let (gm, _, _) = ps("$v=(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\GameBar' -ErrorAction SilentlyContinue).AutoGameModeEnabled; if ($null -eq $v) { 1 } else { $v }");

        let info = serde_json::json!({
            "ok": true,
            "gpus": gpus,
            "driver": driver,
            "hags": hags.trim() == "2",
            "game_mode": gm.trim() != "0",
        });
        *NV_CACHE.lock().unwrap() = Some((std::time::Instant::now(), info.clone()));
        info
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}
