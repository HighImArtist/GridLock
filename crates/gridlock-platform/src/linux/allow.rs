//! The Linux write allowlist. Anything not matched here is refused, including
//! when replaying a snapshot entry (the store file is data, not authority).

use gridlock_core::{Refusal, Target};

/// Kernel attributes GridLock may write. `#` = one or more digits,
/// `@` = a block device name (`nvme0n1`, `sda`).
const ATTR_PATTERNS: &[&str] = &[
    "/sys/devices/system/cpu/cpufreq/policy#/scaling_governor",
    "/sys/devices/system/cpu/cpufreq/policy#/energy_performance_preference",
    "/sys/devices/system/cpu/cpufreq/policy#/scaling_max_freq",
    "/sys/devices/system/cpu/cpufreq/boost",
    "/sys/devices/system/cpu/intel_pstate/no_turbo",
    "/sys/devices/system/cpu/intel_pstate/max_perf_pct",
    "/sys/bus/platform/drivers/amd_x3d_vcache/$/amd_x3d_mode",
    "/sys/block/@/queue/scheduler",
    "/sys/class/drm/card#/device/power_dpm_force_performance_level",
    "/sys/class/drm/card#/device/pp_power_profile_mode",
    "/sys/class/drm/card#/device/hwmon/hwmon#/power1_cap",
];

/// sysctl keys GridLock may write.
pub const SYSCTL_KEYS: &[&str] = &[
    "vm.swappiness",
    "vm.max_map_count",
    "kernel.split_lock_mitigate",
    "net.ipv4.tcp_congestion_control",
    "net.core.default_qdisc",
    "kernel.kptr_restrict",
    "kernel.dmesg_restrict",
    "kernel.yama.ptrace_scope",
    "net.ipv4.tcp_syncookies",
    "net.ipv4.conf.all.accept_redirects",
    "net.ipv4.conf.default.accept_redirects",
    "net.ipv4.conf.all.secure_redirects",
    "net.ipv4.conf.default.secure_redirects",
    "net.ipv4.conf.all.send_redirects",
    "net.ipv4.conf.default.send_redirects",
    "net.ipv6.conf.all.accept_redirects",
    "net.ipv6.conf.default.accept_redirects",
    "net.ipv4.conf.all.rp_filter",
    "net.ipv4.conf.default.rp_filter",
    "fs.protected_fifos",
    "fs.protected_regular",
];

fn seg_matches(pat: &str, seg: &str) -> bool {
    if let Some(i) = pat.find('#') {
        let (pre, post) = (&pat[..i], &pat[i + 1..]);
        return seg.len() > pre.len() + post.len()
            && seg.starts_with(pre)
            && seg.ends_with(post)
            && seg[pre.len()..seg.len() - post.len()].bytes().all(|b| b.is_ascii_digit());
    }
    if pat == "$" {
        // An ACPI device instance: `AMDI0101:00`.
        return seg.len() <= 16
            && seg.split_once(':').is_some_and(|(a, b)| {
                (4..=8).contains(&a.len())
                    && a.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    && b.len() == 2
                    && b.bytes().all(|c| c.is_ascii_digit())
            });
    }
    if pat == "@" {
        return !seg.is_empty()
            && seg.len() <= 32
            && seg.bytes().all(|b| b.is_ascii_alphanumeric())
            && !seg.starts_with("loop")
            && !seg.starts_with("ram")
            && !seg.starts_with("zram");
    }
    pat == seg
}

pub fn attr_allowed(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    ATTR_PATTERNS.iter().any(|p| {
        let ps: Vec<&str> = p.split('/').collect();
        ps.len() == segs.len() && ps.iter().zip(&segs).all(|(p, s)| seg_matches(p, s))
    })
}

fn valid_uuid(uuid: &str) -> bool {
    !uuid.is_empty() && uuid.len() <= 64 && uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A network interface name as the kernel allows it (IFNAMSIZ, no `/`),
/// never starting with `-` (it is passed to `iw` / `tc` as an argument).
pub fn valid_iface(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
}

/// Root qdisc kinds GridLock may put back, and its own shaper.
pub fn qdisc_value_allowed(v: &str) -> bool {
    matches!(v, "fq_codel" | "fq" | "mq" | "noqueue" | "pfifo_fast" | "cake")
        || v.strip_prefix("cake:").and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| (1..=10_000).contains(&n))
}

/// A value for a sysfs attribute or sysctl: one short token line (a number,
/// a list, a choice such as `mq-deadline` or `balance_performance`). The
/// store is data, not authority: a restored value is checked like a new one.
pub fn kernel_value_ok(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b" \t_.,:-".contains(&b))
}

/// nftables text GridLock may load: exactly one `table <family> <name> { … }`
/// block (GridLock's own text, or `nft list table` output of it) and
/// nothing around it. No command words (`flush`, `delete`, `include`, …),
/// no variables, no comments; quoted strings are interface-name tokens.
/// Restoring a table from the store goes through this too, so a crafted
/// store entry can't turn into `flush ruleset` or `include "/etc/shadow"`.
pub fn nft_table_text_ok(family: &str, name: &str, text: &str) -> bool {
    const COMMANDS: &[&str] = &[
        "include", "flush", "delete", "destroy", "define", "redefine", "undefine", "ruleset", "reset", "rename", "replace", "insert",
        "create", "add", "monitor", "export", "import", "list", "describe",
    ];
    let t = text.trim();
    if !t.starts_with(&format!("table {family} {name} {{")) || !t.ends_with('}') || t.len() > 64 * 1024 {
        return false;
    }
    // Words outside quotes; quoted strings checked on their own.
    let mut bare = String::with_capacity(t.len());
    let mut parts = t.split('"');
    let mut quoted = false;
    for part in parts.by_ref() {
        if quoted {
            if part.is_empty() || part.len() > 15 || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b)) {
                return false;
            }
            bare.push_str(" q ");
        } else {
            bare.push_str(part);
        }
        quoted = !quoted;
    }
    if !quoted {
        return false; // an unterminated string
    }
    if bare.bytes().any(|b| matches!(b, b'$' | b'#' | b'@' | b'\\' | b'`' | b'\'') || (b.is_ascii_control() && b != b'\n' && b != b'\t')) {
        return false;
    }
    // The table's braces close exactly at the end.
    let mut depth = 0i32;
    for (i, c) in bare.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 || (depth == 0 && bare[i + 1..].trim() != "") {
                    return false;
                }
            }
            _ => {}
        }
    }
    let words: Vec<&str> = bare.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).filter(|w| !w.is_empty()).collect();
    depth == 0 && words.iter().filter(|w| **w == "table").count() == 1 && !words.iter().any(|w| COMMANDS.contains(w))
}

pub fn check(t: &Target) -> Result<(), Refusal> {
    let ok = match t {
        Target::KernelAttr { path, .. } => attr_allowed(path),
        Target::Sysctl { key } => SYSCTL_KEYS.contains(&key.as_str()),
        Target::PowerProfile => true,
        Target::NftTable { family, name } => {
            family == "inet"
                && name.starts_with("gridlock_")
                && name.len() <= 32
                && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        }
        Target::NvidiaPowerLimit { uuid } | Target::NvidiaFan { uuid, .. } => valid_uuid(uuid),
        Target::NvidiaClockOffset { uuid, domain } => valid_uuid(uuid) && matches!(domain.as_str(), "gpc" | "mem"),
        Target::IrqAffinity { irq } => *irq < 4096,
        Target::WifiPowerSave { iface } | Target::Qdisc { iface } => valid_iface(iface),
        Target::NvAppProfile { key } => crate::nvcpl::profile_key_is_bool(key).is_some(),
        Target::UserIni { file, group, key } => super::kde::key_allowed(file, group, key),
        Target::Registry { .. }
        | Target::WindowsPowerScheme
        | Target::WindowsPowerSetting { .. }
        | Target::TcpAutotuning
        | Target::NvDrs { .. } => false,
    };
    if ok { Ok(()) } else { Err(Refusal::NotAllowed(format!("{t} is outside GridLock's Linux allowlist"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attr_patterns() {
        assert!(attr_allowed("/sys/devices/system/cpu/cpufreq/policy11/scaling_governor"));
        assert!(attr_allowed("/sys/block/nvme0n1/queue/scheduler"));
        assert!(attr_allowed("/sys/class/drm/card0/device/hwmon/hwmon4/power1_cap"));
        assert!(!attr_allowed("/sys/block/loop0/queue/scheduler"));
        assert!(!attr_allowed("/sys/block/../queue/scheduler"));
        assert!(!attr_allowed("/sys/devices/system/cpu/cpufreq/policyX/scaling_governor"));
        assert!(!attr_allowed("/sys/devices/system/cpu/cpufreq/policy0/scaling_min_freq"));
        assert!(attr_allowed("/sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq"));
        assert!(attr_allowed("/sys/bus/platform/drivers/amd_x3d_vcache/AMDI0101:00/amd_x3d_mode"));
        assert!(!attr_allowed("/sys/bus/platform/drivers/amd_x3d_vcache/../amd_x3d_mode"));
        assert!(!attr_allowed("/sys/bus/platform/drivers/amd_x3d_vcache/bind/amd_x3d_mode"));
        assert!(!attr_allowed("/sys/class/drm/card0/device/pp_od_clk_voltage"));
        assert!(!attr_allowed("/etc/shadow"));
    }

    /// Finding 9: what a store entry may put back.
    #[test]
    fn restored_values_are_checked_not_replayed() {
        for ok in ["60", "1048576", "mq-deadline", "balance_performance", "0,2-5", "bbr"] {
            assert!(kernel_value_ok(ok), "{ok}");
        }
        for bad in ["", "1\n2", "a;b", "$(id)", "x".repeat(65).as_str(), "a/b"] {
            assert!(!kernel_value_ok(bad), "{bad:?}");
        }
        let inbound = crate::linux::firewall::inbound_ruleset();
        assert!(nft_table_text_ok("inet", "gridlock_inbound", &inbound));
        assert!(nft_table_text_ok("inet", "gridlock_inbound", "table inet gridlock_inbound {}"));
        // `nft list table` output of the same table.
        let listed = "table inet gridlock_inbound {\n\tchain input {\n\t\ttype filter hook input priority filter; policy drop;\n\t\tct state established,related accept\n\t\tiifname \"lo\" accept\n\t}\n}\n";
        assert!(nft_table_text_ok("inet", "gridlock_inbound", listed));
        for bad in [
            "flush ruleset\ninclude \"/etc/shadow\"\n",
            "table inet gridlock_inbound {}\nflush ruleset",
            "table inet gridlock_inbound { }\ntable inet filter { }",
            "table inet gridlock_inbound { include \"/etc/shadow\" }",
            "table inet gridlock_inbound { chain c { oifname \"../x\" accept } }",
            "table inet gridlock_inbound { define x = 1 }",
            "table inet gridlock_inbound { chain c { oifname $x accept } }",
            "table inet gridlock_inbound { } } {",
            "table inet gridlock_inbound { chain c { oifname \"wg0 accept } }",
            "table inet gridlock_killswitch { }",
        ] {
            assert!(!nft_table_text_ok("inet", "gridlock_inbound", bad), "{bad:?}");
        }
    }

    #[test]
    fn other_targets() {
        assert!(check(&Target::Sysctl { key: "vm.swappiness".into() }).is_ok());
        assert!(check(&Target::Sysctl { key: "kernel.modules_disabled".into() }).is_err());
        assert!(check(&Target::NftTable { family: "inet".into(), name: "gridlock_killswitch".into() }).is_ok());
        assert!(check(&Target::NftTable { family: "inet".into(), name: "filter".into() }).is_err());
        assert!(check(&Target::Registry { key: "HKCU\\X".into(), name: "y".into() }).is_err());
        assert!(check(&Target::IrqAffinity { irq: 42 }).is_ok());
        assert!(check(&Target::NvidiaClockOffset { uuid: "GPU-1".into(), domain: "volt".into() }).is_err());
        assert!(check(&Target::Qdisc { iface: "enp5s0".into() }).is_ok());
        assert!(check(&Target::Qdisc { iface: "-help".into() }).is_err(), "never an option to tc");
        assert!(check(&Target::WifiPowerSave { iface: "-x".into() }).is_err());
    }
}
