//! A simulated Windows system: registry values, the active power scheme and
//! NVIDIA power limits in one JSON file (or in memory for tests).
//!
//! Compiled on every OS so the Windows catalog and the helper's request
//! handling are tested on Linux. It applies exactly the same write policy as
//! the real Windows IO ([`check`]).

use crate::wincat::valid_guid;
use crate::winreg_policy;
use gridlock_core::{Refusal, SystemIo, Target, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The Windows write policy, shared by the real and the simulated IO.
/// Wireless Adapter Settings → Power Saving Mode (power scheme subgroup/setting).
pub const WIFI_SUB: &str = "19cbb8fa-5279-450e-9fac-8a3d5fedd0c1";
pub const WIFI_PS: &str = "12bbebe6-58d6-4636-95bb-3217ef867c1a";
/// netsh's receive-window auto-tuning levels.
pub const AUTOTUNE_LEVELS: &[&str] = &["disabled", "highlyrestricted", "restricted", "normal", "experimental"];

/// "Receive Window Auto-Tuning Level    : normal" → `normal` (allowlisted).
pub fn parse_autotuning(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.to_ascii_lowercase().contains("auto-tuning level"))?;
    let v = line.rsplit(':').next()?.trim().to_ascii_lowercase().replace(' ', "");
    AUTOTUNE_LEVELS.contains(&v.as_str()).then_some(v)
}

pub fn check(t: &Target) -> Result<(), Refusal> {
    match t {
        Target::Registry { key, name } => winreg_policy::check(key, name).map_err(Refusal::NotAllowed),
        Target::WindowsPowerScheme | Target::NvidiaPowerLimit { .. } | Target::NvidiaFan { .. } | Target::TcpAutotuning => Ok(()),
        // NVIDIA Control Panel: only the DRS settings of GridLock's catalog.
        Target::NvDrs { setting } if crate::nvcpl::drs_allowed(*setting) => Ok(()),
        // Network & Latency: the Wi-Fi adapter's power saving mode.
        Target::WindowsPowerSetting { subgroup, setting, .. } if subgroup == WIFI_SUB && setting == WIFI_PS => Ok(()),
        Target::NvidiaClockOffset { domain, .. } if matches!(domain.as_str(), "gpc" | "mem") => Ok(()),
        // Only the processor power settings GridLock offers (core parking,
        // boost mode, max processor state), in the processor subgroup.
        Target::WindowsPowerSetting { subgroup, setting, .. }
            if subgroup == crate::winpower::SUB_PROCESSOR && crate::winpower::SETTINGS.contains(&setting.as_str()) =>
        {
            Ok(())
        }
        other => Err(Refusal::NotAllowed(format!("{other} is not a Windows target GridLock may change"))),
    }
}

/// Values a write may carry, per target kind.
pub fn check_value(t: &Target, v: Option<&Value>) -> Result<(), String> {
    match (t, v) {
        (Target::WindowsPowerScheme, Some(Value::Text(g))) if valid_guid(g) => Ok(()),
        (Target::WindowsPowerScheme, _) => Err("the power scheme must be a GUID and can't be deleted".into()),
        (Target::NvidiaPowerLimit { .. }, Some(Value::U32(_))) => Ok(()),
        (Target::NvidiaPowerLimit { .. }, _) => Err("an NVIDIA power limit is a number of milliwatts".into()),
        (Target::NvidiaClockOffset { .. }, Some(Value::Text(s))) if s.parse::<i32>().is_ok() => Ok(()),
        (Target::NvidiaFan { .. }, Some(Value::Text(s))) if s == "auto" || s.parse::<u32>().is_ok_and(|v| v <= 100) => Ok(()),
        (Target::WindowsPowerSetting { .. }, Some(Value::U32(v))) if *v <= 100 => Ok(()),
        (Target::TcpAutotuning, Some(Value::Text(l))) if AUTOTUNE_LEVELS.contains(&l.as_str()) => Ok(()),
        (Target::TcpAutotuning, _) => Err("not a TCP auto-tuning level".into()),
        // Any DWORD (a restore may put back a custom value); None = driver default.
        (Target::NvDrs { .. }, Some(Value::U32(_)) | None) => Ok(()),
        (Target::NvDrs { .. }, _) => Err("an NVIDIA 3D setting is a DWORD".into()),
        (Target::NvidiaClockOffset { .. } | Target::NvidiaFan { .. } | Target::WindowsPowerSetting { .. }, _) => {
            Err(format!("invalid value for {t}"))
        }
        (Target::Registry { .. }, Some(Value::Text(s))) if s.contains('\0') => Err("text values can't contain NUL".into()),
        // The store and the watchdog marker are data, not authority: a
        // restored value gets the same limits as a new one.
        (Target::Registry { .. }, Some(Value::Text(s))) if s.len() > MAX_REG_BYTES => Err("registry text too long".into()),
        (Target::Registry { .. }, Some(Value::Raw { ty, bytes })) if !REG_TYPES.contains(ty) || bytes.len() > MAX_REG_BYTES => {
            Err(format!("registry value of type {ty} and {} bytes is not one GridLock writes", bytes.len()))
        }
        (Target::Registry { .. }, _) => Ok(()),
        _ => Err(format!("{t} is not a Windows target")),
    }
}

/// REG_SZ, REG_EXPAND_SZ, REG_BINARY, REG_DWORD, REG_MULTI_SZ, REG_QWORD.
pub const REG_TYPES: &[u32] = &[1, 2, 3, 4, 7, 11];
/// The largest registry value GridLock writes or restores.
pub const MAX_REG_BYTES: usize = 4096;

pub struct SimWinIo {
    file: Option<PathBuf>,
    values: Mutex<BTreeMap<String, (Target, Value)>>,
}

impl SimWinIo {
    pub fn in_memory() -> Self {
        SimWinIo { file: None, values: Mutex::new(BTreeMap::new()) }
    }

    /// Backed by `<root>/sim/windows.json`, created on first write.
    pub fn at(root: &Path) -> Self {
        let file = root.join("sim").join("windows.json");
        let values = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<(Target, Value)>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(t, v)| (t.identity(), (t, v)))
            .collect();
        let io = SimWinIo { file: Some(file), values: Mutex::new(values) };
        // A fresh simulated PC starts on the Balanced plan, like a real one.
        if io.get(&Target::WindowsPowerScheme).is_none() {
            io.set(&Target::WindowsPowerScheme, Value::text(crate::wincat::SCHEME_BALANCED));
        }
        io
    }

    pub fn set(&self, t: &Target, v: Value) {
        self.values.lock().unwrap_or_else(|e| e.into_inner()).insert(t.identity(), (t.clone(), v));
    }

    pub fn get(&self, t: &Target) -> Option<Value> {
        self.values.lock().unwrap_or_else(|e| e.into_inner()).get(&t.identity()).map(|(_, v)| v.clone())
    }

    /// Plain registry reader for the posture checks.
    pub fn reg(&self, key: &str, name: &str) -> Option<Value> {
        self.get(&Target::Registry { key: key.into(), name: name.into() })
    }

    fn save(&self, map: &BTreeMap<String, (Target, Value)>) -> Result<(), String> {
        let Some(f) = &self.file else { return Ok(()) };
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let list: Vec<&(Target, Value)> = map.values().collect();
        std::fs::write(f, serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

impl SystemIo for SimWinIo {
    fn read(&self, t: &Target) -> Result<Option<Value>, String> {
        check(t).map_err(|e| e.to_string())?;
        Ok(self.get(t))
    }

    fn write(&self, t: &Target, v: Option<&Value>) -> Result<(), String> {
        check(t).map_err(|e| e.to_string())?;
        check_value(t, v)?;
        let mut map = self.values.lock().unwrap_or_else(|e| e.into_inner());
        match v {
            Some(v) => map.insert(t.identity(), (t.clone(), v.clone())),
            None => map.remove(&t.identity()),
        };
        self.save(&map)
    }

    fn check(&self, t: &Target) -> Result<(), Refusal> {
        check(t)
    }

    fn is_simulated(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding 9 (Windows side): a store or watchdog entry can't restore an
    /// arbitrary type or size.
    #[test]
    fn registry_values_have_types_and_limits() {
        let t = Target::Registry { key: "HKCU\\Software\\X".into(), name: "v".into() };
        assert!(check_value(&t, Some(&Value::U32(1))).is_ok());
        assert!(check_value(&t, Some(&Value::text("x".repeat(100)))).is_ok());
        assert!(check_value(&t, Some(&Value::Raw { ty: 3, bytes: vec![1; 12] })).is_ok());
        assert!(check_value(&t, Some(&Value::text("x".repeat(MAX_REG_BYTES + 1)))).is_err());
        assert!(check_value(&t, Some(&Value::Raw { ty: 3, bytes: vec![0; MAX_REG_BYTES + 1] })).is_err());
        assert!(check_value(&t, Some(&Value::Raw { ty: 6, bytes: vec![0; 8] })).is_err(), "REG_LINK");
        assert!(check_value(&t, None).is_ok(), "delete = did not exist");
    }

    #[test]
    fn persists_and_enforces_policy() {
        let d = tempfile::tempdir().unwrap();
        let t = Target::Registry { key: "HKCU\\Software\\X".into(), name: "A".into() };
        {
            let io = SimWinIo::at(d.path());
            io.write(&t, Some(&Value::U32(3))).unwrap();
            let bad = Target::Registry { key: "HKLM\\SYSTEM\\CurrentControlSet\\Control\\Lsa".into(), name: "RunAsPPL".into() };
            assert!(io.write(&bad, Some(&Value::U32(0))).is_err());
            assert!(io.write(&Target::WindowsPowerScheme, Some(&Value::text("not-a-guid"))).is_err());
            assert!(io.write(&Target::Sysctl { key: "vm.swappiness".into() }, Some(&Value::text("1"))).is_err());
        }
        let io = SimWinIo::at(d.path());
        assert_eq!(io.read(&t).unwrap(), Some(Value::U32(3)));
    }
}
