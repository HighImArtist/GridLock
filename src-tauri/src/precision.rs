// Precision Overclocking backend — manual sliders (GPU core/mem offset, power
// limit) hard-clamped to the safe envelope, CPU performance tuning via
// powercfg, and System Restore integration.
//
// Backend-enforced clamp (the client is never trusted): core/mem offsets stay
// within [−cap/2, +cap], power within the hardware range. `cap` is the
// per-GPU-class conservative envelope from get_oc_limits; the driver
// additionally rejects anything the silicon can't take. NO VOLTAGE — by
// design: NVIDIA exposes no public voltage interface, and vcore tools ship
// vendor kernel drivers that kernel anti-cheats (Vanguard, FACEIT) block.
use crate::util::{nvidia_smi, nvidia_smi_exe, ps};
use serde_json::Value;

/// Clamp a power-limit request into [floor, max]. A laptop GPU can report a max
/// below our default 50 W floor (min "[N/A]"); `u32::clamp` panics when
/// floor > max, and with panic=abort that kills the app — so the floor yields.
pub(crate) fn clamp_power(v: u32, floor: u32, max: u32) -> u32 {
    v.clamp(floor.min(max), max)
}

fn clamp_safe(v: i32, cap: i32) -> i32 {
    let cap = cap.max(0);
    v.clamp(-(cap / 2), cap)
}

#[tauri::command]
pub async fn precision_apply(core_offset: i32, mem_offset: i32, power_limit: u32) -> Value {
    tauri::async_runtime::spawn_blocking(move || {
        let limits = crate::get_oc_limits();
        if !limits["is_nvidia"].as_bool().unwrap_or(false) {
            return serde_json::json!({ "ok": false,
                "error": "Precision GPU overclocking is only supported on NVIDIA GPUs right now." });
        }
        let core_cap = limits["core_clock_max"].as_i64().unwrap_or(0) as i32;
        let mem_cap = limits["mem_clock_max"].as_i64().unwrap_or(0) as i32;
        let pwr_hw_max = limits["power_limit_max"].as_u64().unwrap_or(300) as u32;
        let pwr_hw_min = limits["power_limit_min"].as_u64().unwrap_or(0) as u32;
        let pwr_floor = if pwr_hw_min > 0 { pwr_hw_min } else { 50 };

        let core = clamp_safe(core_offset, core_cap);
        let mem = clamp_safe(mem_offset, mem_cap);
        let pwr = clamp_power(power_limit, pwr_floor, pwr_hw_max);

        let nvsmi = nvidia_smi_exe();
        let mut applied: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();

        let (_, e_pwr, ok_pwr) = ps(&format!("(& '{}' -pl {} 2>&1)", nvsmi, pwr));
        if ok_pwr {
            applied.push(format!("Power limit {}W", pwr));
        } else if !e_pwr.trim().is_empty() {
            errors.push(format!("Power limit: {}", e_pwr.trim()));
        }
        let (_, _, ok_c) = ps(&format!("(& '{}' --gpu-clock-offset={} 2>&1)", nvsmi, core));
        if ok_c {
            applied.push(format!("Core {:+}MHz", core));
        } else {
            errors.push(format!("Core offset unsupported on this driver ({:+}MHz)", core));
        }
        let (_, _, ok_m) = ps(&format!("(& '{}' --mem-clock-offset={} 2>&1)", nvsmi, mem));
        if ok_m {
            applied.push(format!("Mem {:+}MHz", mem));
        } else {
            errors.push(format!("Memory offset unsupported on this driver ({:+}MHz)", mem));
        }

        let clamped = core != core_offset || mem != mem_offset || pwr != power_limit;
        serde_json::json!({
            "ok": !applied.is_empty(),
            "applied": applied,
            "clamped": clamped,
            "core": core, "mem": mem, "power": pwr,
            "error": errors.join("; "),
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// Reset offsets to 0 and the power limit to the hardware default.
#[tauri::command]
pub async fn precision_reset() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        let nvsmi = nvidia_smi_exe();
        let mut applied: Vec<String> = Vec::new();
        let (_, _, c) = ps(&format!("(& '{}' --gpu-clock-offset=0 2>&1)", nvsmi));
        if c { applied.push("Core offset 0".into()); }
        let (_, _, m) = ps(&format!("(& '{}' --mem-clock-offset=0 2>&1)", nvsmi));
        if m { applied.push("Mem offset 0".into()); }
        if let Some(def) = nvidia_smi("--query-gpu=power.default_limit --format=csv,noheader,nounits")
            .and_then(|s| s.lines().next().unwrap_or("").trim().parse::<f64>().ok())
        {
            let (_, _, p) = ps(&format!("(& '{}' -pl {} 2>&1)", nvsmi, def.round() as u32));
            if p { applied.push(format!("Power limit {}W (default)", def.round() as u32)); }
        }
        serde_json::json!({ "ok": !applied.is_empty(), "applied": applied })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── CPU performance tuning (powercfg — no kernel driver, no voltage) ──
// Boost mode + processor state are documented Windows power-plan knobs, the
// software-safe slice of CPU tuning. Multiplier/voltage need MSR access via a
// kernel driver (XTU/Ryzen Master) — excluded by design, do it in BIOS instead.
const SUB_PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const PERFBOOSTMODE: &str = "be337238-0d82-4146-a960-4f3749d470c7";
const PROCTHROTTLEMAX: &str = "bc5038f7-23e0-4960-96da-33abaf5935ec";

#[tauri::command]
pub async fn cpu_tune_get() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        // Native powrprof reads against the active scheme — no powercfg/WMI spawn.
        let boost = crate::power::read_index(SUB_PROCESSOR, PERFBOOSTMODE, true);
        let maxstate = crate::power::read_index(SUB_PROCESSOR, PROCTHROTTLEMAX, true);
        let cpu = crate::power::cpu_name();
        serde_json::json!({
            "ok": boost.is_some() || maxstate.is_some(),
            "cpu_name": cpu,
            "boost_mode": boost,    // 0 off · 1 enabled · 2 aggressive · 3/4 efficient
            "max_state": maxstate,  // percent
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn cpu_tune_apply(boost_mode: u32, max_state: u32) -> Value {
    tauri::async_runtime::spawn_blocking(move || {
        // Allowlisted values only.
        if boost_mode > 4 {
            return serde_json::json!({ "ok": false, "error": "Invalid boost mode" });
        }
        let max_state = max_state.clamp(50, 100); // floor at 50% so a typo can't crawl the box

        // Reversible: capture each setting's original AC+DC index before writing,
        // grouped under one restore point ("cpu_tune"). First-write-wins keeps the
        // true original if applied repeatedly.
        let Some(scheme) = crate::power::get_active_scheme() else {
            return serde_json::json!({ "ok": false, "error": "No active power scheme" });
        };
        for (sub, setting) in [(SUB_PROCESSOR, PERFBOOSTMODE), (SUB_PROCESSOR, PROCTHROTTLEMAX)] {
            // Refuse rather than record a guessed original we couldn't read.
            let (Some(ac), Some(dc)) = (
                crate::power::read_index_in(&scheme, sub, setting, true),
                crate::power::read_index_in(&scheme, sub, setting, false),
            ) else {
                return serde_json::json!({ "ok": false,
                    "error": "Couldn't read the current CPU power settings to back them up — nothing changed." });
            };
            // Both originals are saved before either setting changes; a backup
            // that can't be saved stops the whole apply.
            if let Err(e) = crate::restore::capture(
                "cpu_tune",
                "CPU Performance Tuning",
                crate::restore::RestoreTarget::PowerValueIndex {
                    scheme_guid: Some(scheme.clone()),
                    sub_guid: sub.into(),
                    setting_guid: setting.into(),
                    original_ac: ac,
                    original_dc: dc,
                },
                false,
            ) {
                return serde_json::json!({ "ok": false, "error": crate::restore::not_saved(&e) });
            }
        }

        // Boost mode applies to AC + DC; processor throttle max to AC (as before).
        let mut errors: Vec<String> = Vec::new();
        if let Err(e) = crate::power::write_index_in(&scheme, SUB_PROCESSOR, PERFBOOSTMODE, true, boost_mode) { errors.push(e); }
        if let Err(e) = crate::power::write_index_in(&scheme, SUB_PROCESSOR, PERFBOOSTMODE, false, boost_mode) { errors.push(e); }
        if let Err(e) = crate::power::write_index_in(&scheme, SUB_PROCESSOR, PROCTHROTTLEMAX, true, max_state) { errors.push(e); }

        let ok = errors.is_empty();
        serde_json::json!({
            "ok": ok,
            "msg": if ok { format!("CPU plan applied: boost mode {}, max state {}%", boost_mode, max_state) } else { String::new() },
            "error": errors.join("; "),
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

// ── System Restore ───────────────────────────────────────────
#[tauri::command]
pub async fn create_restore_point() -> Value {
    tauri::async_runtime::spawn_blocking(|| {
        // Enable System Protection on C: if off, then checkpoint. Windows
        // throttles checkpoints to one per 24h by default — surface that
        // case honestly instead of pretending a point was made.
        // The 24 h throttle is only a WARNING (exit 0), so success is judged by
        // whether a newer restore point actually exists afterwards.
        let (out, stderr, ok) = ps(
            "$d = $env:SystemDrive + '\\'; \
             Enable-ComputerRestore -Drive $d -ErrorAction SilentlyContinue; \
             $seq = { (Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Measure-Object -Property SequenceNumber -Maximum).Maximum }; \
             $before = & $seq; \
             Checkpoint-Computer -Description 'GridLock Precision OC' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop -WarningAction SilentlyContinue -WarningVariable w; \
             if ((& $seq) -gt $before) { 'created' } elseif ($w) { 'throttled' } else { 'none' }",
        );
        if ok && out.contains("created") {
            return serde_json::json!({ "ok": true,
                "msg": "Restore point 'GridLock Precision OC' created." });
        }
        let throttled = out.contains("throttled") || stderr.contains("already been created");
        serde_json::json!({
            "ok": false,
            "error": if throttled {
                "Windows already made a restore point in the last 24 h (system throttle) — that recent point covers you.".to_string()
            } else if stderr.to_lowercase().contains("denied") || stderr.contains("administrator") {
                "Administrator rights required to create a restore point.".to_string()
            } else { stderr },
        })
    })
    .await
    .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": e.to_string() }))
}

#[tauri::command(async)]
pub fn open_system_restore() -> Value {
    match std::process::Command::new("C:\\Windows\\System32\\rstrui.exe").spawn() {
        Ok(_) => serde_json::json!({ "ok": true, "msg": "System Restore opened — pick the point to roll back to." }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    }
}
