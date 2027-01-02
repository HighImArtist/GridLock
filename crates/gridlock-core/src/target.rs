//! What a change touches, as plain data. A platform's [`crate::SystemIo`]
//! knows how to read and write each kind; the core only compares, stores and
//! replays them.

use serde::{Deserialize, Serialize};
use std::fmt;

/// How a kernel attribute file encodes its current value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttrFormat {
    /// The whole (trimmed) file is the value: `performance`, `60`.
    Plain,
    /// The active choice is in brackets: `mq-deadline kyber [bfq] none`.
    Bracketed,
    /// A table whose active row is marked with `*`, written by row index
    /// (amdgpu `pp_power_profile_mode`). The value is the row index.
    StarredTable,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// A text attribute in sysfs (absolute path on the real system; the IO
    /// layer resolves it under its root and checks the allowlist).
    KernelAttr { path: String, format: AttrFormat },
    /// A sysctl key in dotted form (`vm.swappiness`) → `/proc/sys/vm/swappiness`.
    Sysctl { key: String },
    /// The active power-profiles-daemon profile (Linux).
    PowerProfile,
    /// An nftables table GridLock owns. Absent before ⇒ restore = delete.
    NftTable { family: String, name: String },
    /// NVIDIA board power limit in milliwatts, by GPU UUID (NVML).
    NvidiaPowerLimit { uuid: String },
    /// A Windows registry value. `key` is `HKCU\…` or `HKLM\…`.
    Registry { key: String, name: String },
    /// The active Windows power scheme (GUID string).
    WindowsPowerScheme,
    /// One setting of the active Windows power scheme (AC or DC value index).
    WindowsPowerSetting { subgroup: String, setting: String, ac: bool },
    /// Which CPUs may service an interrupt (Linux `/proc/irq/N/smp_affinity_list`).
    IrqAffinity { irq: u32 },
    /// NVIDIA clock offset in MHz (`domain` = `gpc` or `mem`), by GPU UUID (NVML).
    NvidiaClockOffset { uuid: String, domain: String },
    /// NVIDIA fan speed: `auto` or a percentage, by GPU UUID and fan index (NVML).
    NvidiaFan { uuid: String, fan: u32 },
    /// Windows TCP receive-window auto-tuning level (`netsh int tcp … autotuninglevel`).
    TcpAutotuning,
    /// Wi-Fi power saving of one wireless interface (Linux, `iw … power_save`): `on`/`off`.
    WifiPowerSave { iface: String },
    /// The root queueing discipline of one interface (Linux, `tc`): a default
    /// kind (`fq_codel`, `mq`, …) or `cake:<Mbit/s>`, GridLock's upload shaper.
    Qdisc { iface: String },
    /// One NVIDIA driver 3D setting in the global (base) profile, by DRS
    /// setting id (Windows, NVAPI). No value = not set (driver default).
    NvDrs { setting: u32 },
    /// One key of GridLock's global profile in the user's NVIDIA application
    /// profiles file (Linux, `~/.nv/nvidia-application-profiles-rc`).
    NvAppProfile { key: String },
    /// One key of a per-user desktop settings file under `~/.config` (KDE's
    /// INI format): `file` like `kwinrc`, `group` without brackets.
    UserIni { file: String, group: String, key: String },
}

impl Target {
    /// Stable identity for first-write-wins: two targets with the same identity
    /// touch the same place.
    pub fn identity(&self) -> String {
        match self {
            Target::KernelAttr { path, .. } => format!("attr:{path}"),
            Target::Sysctl { key } => format!("sysctl:{key}"),
            Target::PowerProfile => "power-profile".into(),
            Target::NftTable { family, name } => format!("nft:{family}:{name}"),
            Target::NvidiaPowerLimit { uuid } => format!("nvml-power:{uuid}"),
            Target::Registry { key, name } => format!("reg:{}\\{}", key.to_ascii_lowercase(), name.to_ascii_lowercase()),
            Target::WindowsPowerScheme => "win-power-scheme".into(),
            Target::WindowsPowerSetting { subgroup, setting, ac } => {
                format!("win-power:{}:{}:{}", subgroup.to_ascii_lowercase(), setting.to_ascii_lowercase(), if *ac { "ac" } else { "dc" })
            }
            Target::IrqAffinity { irq } => format!("irq:{irq}"),
            Target::NvidiaClockOffset { uuid, domain } => format!("nvml-offset:{uuid}:{domain}"),
            Target::NvidiaFan { uuid, fan } => format!("nvml-fan:{uuid}:{fan}"),
            Target::TcpAutotuning => "tcp-autotuning".into(),
            Target::WifiPowerSave { iface } => format!("wifi-powersave:{iface}"),
            Target::Qdisc { iface } => format!("qdisc:{iface}"),
            Target::NvDrs { setting } => format!("nvdrs:{setting:#010x}"),
            Target::NvAppProfile { key } => format!("nvprofile:{key}"),
            Target::UserIni { file, group, key } => format!("ini:{file}:{group}:{key}"),
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::KernelAttr { path, .. } => write!(f, "{path}"),
            Target::Sysctl { key } => write!(f, "sysctl {key}"),
            Target::PowerProfile => write!(f, "power profile"),
            Target::NftTable { family, name } => write!(f, "nftables table {family} {name}"),
            Target::NvidiaPowerLimit { uuid } => write!(f, "NVIDIA power limit ({uuid})"),
            Target::Registry { key, name } if name.is_empty() => write!(f, "{key}\\(Default)"),
            Target::Registry { key, name } => write!(f, "{key}\\{name}"),
            Target::WindowsPowerScheme => write!(f, "active power scheme"),
            Target::WindowsPowerSetting { setting, ac, .. } => {
                write!(f, "power setting {setting} ({})", if *ac { "plugged in" } else { "on battery" })
            }
            Target::IrqAffinity { irq } => write!(f, "/proc/irq/{irq}/smp_affinity_list"),
            Target::NvidiaClockOffset { uuid, domain } => write!(f, "NVIDIA {domain} clock offset ({uuid})"),
            Target::NvidiaFan { uuid, fan } => write!(f, "NVIDIA fan {fan} ({uuid})"),
            Target::TcpAutotuning => write!(f, "TCP receive window auto-tuning"),
            Target::WifiPowerSave { iface } => write!(f, "Wi-Fi power saving ({iface})"),
            Target::Qdisc { iface } => write!(f, "queueing discipline ({iface})"),
            Target::NvDrs { setting } => write!(f, "NVIDIA 3D setting {setting:#010x} (global profile)"),
            Target::NvAppProfile { key } => write!(f, "NVIDIA application profile key {key}"),
            Target::UserIni { file, group, key } => write!(f, "~/.config/{file} [{group}] {key}"),
        }
    }
}

/// A value at a target. Text for everything the kernel exports; numbers and
/// raw bytes for registry values and driver APIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Value {
    Text(String),
    U32(u32),
    /// A registry value of any other type, byte-exact.
    Raw {
        ty: u32,
        bytes: Vec<u8>,
    },
}

impl Value {
    pub fn text(s: impl Into<String>) -> Self {
        Value::Text(s.into())
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Text(s) => write!(f, "{s}"),
            Value::U32(v) => write!(f, "{v}"),
            Value::Raw { ty, bytes } => write!(f, "<type {ty}, {} bytes>", bytes.len()),
        }
    }
}

/// Display helper for an optional value: absent targets show as `not set`.
pub fn show(v: Option<&Value>) -> String {
    v.map_or_else(|| "not set".to_string(), ToString::to_string)
}

/// Parse an amdgpu `pp_power_profile_mode` table into `(index, NAME, active)`.
/// Handles the one-row-per-profile layout (`1 3D_FULL_SCREEN*:`), the layout
/// with indented per-clock sub-rows (`0(  GFXCLK) …`, skipped), and the
/// single-line layout newer SMUs print (`0 BOOTUP_DEFAULT*  1 3D_FULL_SCREEN`).
pub fn parse_profile_table(text: &str) -> Vec<(u32, String, bool)> {
    let spaced = text.replace('*', " * ").replace(':', " ");
    let toks: Vec<&str> = spaced.split_whitespace().collect();
    let mut out: Vec<(u32, String, bool)> = Vec::new();
    let mut i = 0;
    while i + 1 < toks.len() {
        let is_name = |t: &str| {
            t.len() >= 2
                && t.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && t.bytes().any(|b| b.is_ascii_uppercase())
        };
        if let (Ok(idx), true) = (toks[i].parse::<u32>(), is_name(toks[i + 1])) {
            let active = toks.get(i + 2) == Some(&"*");
            if !out.iter().any(|(j, _, _)| *j == idx) {
                out.push((idx, toks[i + 1].to_string(), active));
            }
            i += if active { 3 } else { 2 };
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_table_classic() {
        let t = "NUM        MODE_NAME     SCLK_UP_HYST   SCLK_DOWN_HYST\n  0   BOOTUP_DEFAULT:        -              -\n  1   3D_FULL_SCREEN *:        0            100\n  2     POWER_SAVING:       10              0\n";
        let p = parse_profile_table(t);
        assert_eq!(p.len(), 3);
        assert_eq!(p[1], (1, "3D_FULL_SCREEN".into(), true));
        assert!(!p[0].2);
    }

    #[test]
    fn profile_table_with_subrows() {
        let t = "PROFILE_INDEX(NAME) CLOCK_TYPE(NAME) FPS MinFreqType\n 0 BOOTUP_DEFAULT*:\n                     0(       GFXCLK)       0       5       1\n                     1(       SOCCLK)       0       5       1\n 1 3D_FULL_SCREEN :\n                     0(       GFXCLK)       0       5       1\n";
        let p = parse_profile_table(t);
        assert_eq!(p, vec![(0, "BOOTUP_DEFAULT".into(), true), (1, "3D_FULL_SCREEN".into(), false)]);
    }

    #[test]
    fn profile_table_single_line() {
        let t = "                             0 BOOTUP_DEFAULT       1 3D_FULL_SCREEN*       2 POWER_SAVING   3 VIDEO\n";
        let p = parse_profile_table(t);
        assert_eq!(p.len(), 4);
        assert_eq!(p.iter().find(|x| x.2).unwrap().1, "3D_FULL_SCREEN");
    }
}
