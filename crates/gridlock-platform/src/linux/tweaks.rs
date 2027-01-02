//! The Linux tweak catalog: real Linux levers, not ports of registry hacks.
//!
//! Everything here is runtime state (sysfs, sysctl, nftables) — a reboot puts
//! the system back — except the power-profiles-daemon profile, which the
//! daemon itself remembers. Each tweak checks for the tool that already owns
//! the setting (power-profiles-daemon, tuned, ufw, firewalld…) and refuses
//! with a `Conflict` instead of fighting it.

use super::firewall;
use super::io::POWERPROFILESCTL;
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{AttrFormat, Refusal, SystemIo, Target, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Process names (as in /proc/<pid>/comm, max 15 chars) of running programs.
pub fn running(root: &Path, names: &[&str]) -> Vec<String> {
    let Ok(rd) = fs::read_dir(root.join("proc")) else { return Vec::new() };
    let mut found: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| fs::read_to_string(e.path().join("comm")).ok())
        .map(|s| s.trim().to_string())
        .filter(|c| names.iter().any(|n| c.starts_with(n)))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Daemons that own CPU frequency policy.
pub(crate) const CPU_MANAGERS: [&str; 4] = ["power-profiles-", "tuned", "auto-cpufreq", "tlp"];

pub fn ufw_enabled(root: &Path) -> bool {
    fs::read_to_string(root.join("etc/ufw/ufw.conf"))
        .map(|s| s.lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes")))
        .unwrap_or(false)
}

enum Kind {
    Sysctls(Vec<(&'static str, &'static str)>),
    MaxMapCount,
    Bbr,
    Governor(Vec<String>),
    IoSched(Vec<(String, &'static str)>),
    PowerProfile,
    Inbound,
    /// KDE desktop settings: (file, group, key, value).
    Kde(Vec<(&'static str, &'static str, &'static str, &'static str)>),
}

struct Lx {
    meta: TweakMeta,
    root: PathBuf,
    kind: Kind,
}

fn sysctl(key: &str) -> Target {
    Target::Sysctl { key: key.into() }
}

fn read_text(io: &dyn SystemIo, t: &Target) -> Result<String, Refusal> {
    match io.read(t) {
        Ok(Some(Value::Text(s))) => Ok(s),
        Ok(Some(v)) => Ok(v.to_string()),
        Ok(None) => Err(Refusal::Unsupported(format!("{t} is not available on this kernel"))),
        Err(e) => Err(Refusal::Unknown(e)),
    }
}

impl Tweak for Lx {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }

    fn desired(&self, io: &dyn SystemIo) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        match &self.kind {
            Kind::Sysctls(sets) => {
                let mut v = Vec::new();
                for (k, val) in sets {
                    read_text(io, &sysctl(k))?; // must exist
                    v.push((sysctl(k), Some(Value::text(*val))));
                }
                Ok(v)
            }
            Kind::Kde(sets) => {
                if !super::kde::present(&self.root) {
                    return Err(Refusal::Unsupported("KDE Plasma is not installed on this PC".into()));
                }
                let mut v = Vec::new();
                for (file, group, key, val) in sets {
                    let t = Target::UserIni { file: (*file).into(), group: (*group).into(), key: (*key).into() };
                    io.read(&t).map_err(Refusal::Unknown)?; // a locked key refuses the whole switch
                    v.push((t, Some(Value::text(*val))));
                }
                Ok(v)
            }
            Kind::MaxMapCount => {
                let t = sysctl("vm.max_map_count");
                let cur: u64 =
                    read_text(io, &t)?.trim().parse().map_err(|_| Refusal::Unknown("vm.max_map_count is not a number".into()))?;
                // Never lower it: a higher value set by the distro or the user wins.
                Ok(vec![(t, Some(Value::text(cur.max(1_048_576).to_string())))])
            }
            Kind::Bbr => {
                let avail = read_text(io, &sysctl("net.ipv4.tcp_available_congestion_control"))?;
                if !avail.split_whitespace().any(|a| a == "bbr") {
                    return Err(Refusal::Unsupported(
                        "the tcp_bbr kernel module isn't loaded; GridLock doesn't load kernel modules".into(),
                    ));
                }
                read_text(io, &sysctl("net.core.default_qdisc"))?;
                Ok(vec![
                    (sysctl("net.core.default_qdisc"), Some(Value::text("fq"))),
                    (sysctl("net.ipv4.tcp_congestion_control"), Some(Value::text("bbr"))),
                ])
            }
            Kind::Governor(policies) => {
                let owners = running(&self.root, &CPU_MANAGERS);
                if !owners.is_empty() {
                    return Err(Refusal::Conflict(format!(
                        "{} manages CPU power here; use the power profile instead",
                        owners.join(", ").replace("power-profiles-", "power-profiles-daemon")
                    )));
                }
                if policies.is_empty() {
                    return Err(Refusal::Unsupported("no cpufreq policies (VM or cpufreq disabled)".into()));
                }
                let mut v = Vec::new();
                for p in policies {
                    let avail =
                        read_text(io, &Target::KernelAttr { path: format!("{p}/scaling_available_governors"), format: AttrFormat::Plain })?;
                    if !avail.split_whitespace().any(|g| g == "performance") {
                        return Err(Refusal::Unsupported(format!("{p} has no performance governor")));
                    }
                    v.push((
                        Target::KernelAttr { path: format!("{p}/scaling_governor"), format: AttrFormat::Plain },
                        Some(Value::text("performance")),
                    ));
                }
                Ok(v)
            }
            Kind::IoSched(devs) => {
                let mut v = Vec::new();
                for (dev, want) in devs {
                    let path = format!("/sys/block/{dev}/queue/scheduler");
                    let all = read_text(io, &Target::KernelAttr { path: path.clone(), format: AttrFormat::Plain })?;
                    if all.replace(['[', ']'], " ").split_whitespace().any(|s| s == *want) {
                        v.push((Target::KernelAttr { path, format: AttrFormat::Bracketed }, Some(Value::text(*want))));
                    }
                }
                if v.is_empty() {
                    return Err(Refusal::Unsupported("no disk here benefits (or the scheduler isn't built in)".into()));
                }
                Ok(v)
            }
            Kind::PowerProfile => {
                let cur = io.read(&Target::PowerProfile).map_err(Refusal::Unknown)?;
                if cur.is_none() {
                    return Err(Refusal::Unsupported("power-profiles-daemon isn't installed".into()));
                }
                if !io.is_simulated() && !profiles_available().iter().any(|p| p == "performance") {
                    return Err(Refusal::Unsupported("this machine offers no performance profile".into()));
                }
                Ok(vec![(Target::PowerProfile, Some(Value::text("performance")))])
            }
            Kind::Inbound => {
                if ufw_enabled(&self.root) {
                    return Err(Refusal::Conflict("ufw is already managing the firewall (it is enabled)".into()));
                }
                let fw = running(&self.root, &["firewalld"]);
                if !fw.is_empty() {
                    return Err(Refusal::Conflict("firewalld is already managing the firewall".into()));
                }
                Ok(vec![(
                    Target::NftTable { family: "inet".into(), name: firewall::INBOUND_TABLE.into() },
                    Some(Value::text(firewall::inbound_ruleset())),
                )])
            }
        }
    }
}

/// The names of the power profiles this PC has.
fn profiles_available() -> Vec<String> {
    if let Some(names) = super::io::power_profile_property("Profiles").as_ref().and_then(profile_names) {
        return names;
    }
    let Ok(out) = std::process::Command::new(POWERPROFILESCTL).arg("list").env("LC_ALL", "C").output() else {
        return Vec::new();
    };
    parse_profiles(&String::from_utf8_lossy(&out.stdout))
}

fn profile_names(list: &serde_json::Value) -> Option<Vec<String>> {
    let names: Vec<String> = list.as_array()?.iter().filter_map(|p| p["Profile"]["data"].as_str().map(str::to_string)).collect();
    (!names.is_empty()).then_some(names)
}

/// `powerprofilesctl list` → profile names.
fn parse_profiles(s: &str) -> Vec<String> {
    s.lines()
        .filter(|l| l.len() - l.trim_start().len() <= 2 && l.trim_end().ends_with(':'))
        .map(|l| l.trim_start_matches('*').trim().trim_end_matches(':').to_string())
        .collect()
}

pub(crate) fn cpufreq_policies(root: &Path) -> Vec<String> {
    let base = "/sys/devices/system/cpu/cpufreq";
    let Ok(rd) = fs::read_dir(root.join(base.trim_start_matches('/'))) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.strip_prefix("policy").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
        .map(|n| format!("{base}/{n}"))
        .collect();
    v.sort();
    v
}

/// NVMe → `none` (the drive schedules itself); spinning disks → `bfq` (keeps
/// the desktop responsive while something hammers the disk). SATA SSDs keep
/// the distro default.
fn sched_targets(root: &Path) -> Vec<(String, &'static str)> {
    let Ok(rd) = fs::read_dir(root.join("sys/block")) else { return Vec::new() };
    let mut v = Vec::new();
    for e in rd.filter_map(|e| e.ok()) {
        let dev = e.file_name().to_string_lossy().into_owned();
        if ["loop", "ram", "zram", "dm-", "md", "sr", "nbd"].iter().any(|p| dev.starts_with(p)) {
            continue;
        }
        let rot = fs::read_to_string(e.path().join("queue/rotational")).map(|s| s.trim() == "1").unwrap_or(false);
        if dev.starts_with("nvme") {
            v.push((dev, "none"));
        } else if rot {
            v.push((dev, "bfq"));
        }
    }
    v.sort();
    v
}

pub const BUNDLES: &[crate::Bundle] = &[
    crate::Bundle {
        id: "linux.bundle.gaming",
        name: "Boost everything",
        description: "Turns on the switches that have evidence behind them: the performance power profile, a higher memory-map limit for Proton games and no split-lock slowdown. Each change gets its own restore point; anything that doesn't apply on this PC is skipped and says why.",
        tweaks: &["linux.power.profile-performance", "linux.vm.max-map-count", "linux.kernel.split-lock-off"],
    },
    crate::Bundle {
        id: "linux.bundle.hardening",
        name: "Basic hardening",
        description: "Kernel log hidden from normal users, SYN-flood protection, ICMP redirects ignored and stricter protection in shared folders. Nothing here gets in the way of normal desktop use.",
        tweaks: &["linux.sec.dmesg-restrict", "linux.sec.syncookies", "linux.sec.no-redirects", "linux.sec.protected-files"],
    },
];

fn m(id: &str, name: &str, desc: &str, cat: Category, tier: Tier) -> TweakMeta {
    TweakMeta::new(id, name, desc).category(cat).tier(tier).privilege(Privilege::Admin).persistence(Persistence::UntilReboot)
}

/// A KDE desktop switch: the user's own setting, kept until switched back.
fn kde(id: &str, name: &str, desc: &str) -> TweakMeta {
    TweakMeta::new(id, name, desc)
        .category(Category::Performance)
        .tier(Tier::Safe)
        .privilege(Privilege::User)
        .persistence(Persistence::Persistent)
        .place("tweaks", "desktop")
}

pub fn catalog(root: &Path) -> Vec<Box<dyn Tweak>> {
    let r = root.to_path_buf();
    let lx = |meta: TweakMeta, kind: Kind| -> Box<dyn Tweak> { Box::new(Lx { meta, root: r.clone(), kind }) };
    use Category::*;
    use Tier::*;
    let mut all = vec![
        // Performance / gaming
        lx(
            TweakMeta::new(
                "linux.power.profile-performance",
                "Power profile: performance",
                "Switches power-profiles-daemon to its performance profile — the same switch as in the KDE/GNOME battery menu. The CPU ramps up faster and stays higher. Remembered across reboots; turning it off puts your previous profile back.",
            )
            .category(Power)
            .tier(Safe)
            .privilege(Privilege::User)
            .persistence(Persistence::Persistent).place("fps", "power"),
            Kind::PowerProfile,
        ),
        lx(
            m("linux.cpu.governor-performance", "CPU governor: performance", "Sets every CPU frequency policy to the performance governor. Only offered when no power manager (power-profiles-daemon, tuned, TLP, auto-cpufreq) owns the CPU — otherwise use the power profile. Resets on reboot.", Performance, Advanced).place("fps", "power").place("overclock", "cpu"),
            Kind::Governor(cpufreq_policies(root)),
        ),
        lx(
            m("linux.vm.max-map-count", "Raise vm.max_map_count", "Some games (many through Proton, plus a few native ones) crash or fail to load when a process can't map enough memory areas. Raises the limit to 1048576, the value SteamOS and Fedora ship. Never lowers a higher value. Resets on reboot.", Gaming, Safe).place("fps", "gaming"),
            Kind::MaxMapCount,
        ),
        lx(
            m("linux.kernel.split-lock-off", "Don't slow down split-lock games", "On recent Intel CPUs the kernel deliberately slows any program that uses \"split locks\"; some older games do, and stutter badly. SteamOS turns this off. Only matters on CPUs that detect split locks. Resets on reboot.", Gaming, Advanced).place("fps", "gaming"),
            Kind::Sysctls(vec![("kernel.split_lock_mitigate", "0")]),
        ),
        lx(
            m("linux.vm.swappiness", "Keep programs in RAM longer (swappiness 10)", "Makes the kernel less eager to move program memory to swap, so a game or app you switch back to doesn't stall while it's read back from disk. On a PC with little RAM this can make the system run out sooner. Resets on reboot.", Performance, Advanced).place("fps", "scheduler").place("registry", "advanced"),
            Kind::Sysctls(vec![("vm.swappiness", "10")]),
        ),
        lx(
            m("linux.io.scheduler", "Disk schedulers per drive type", "NVMe drives get no kernel scheduler (they queue better themselves); spinning hard disks get BFQ, which keeps the desktop responsive while something copies large files. SATA SSDs are left alone. Resets on reboot.", Storage, Advanced).place("tweaks", "advanced"),
            Kind::IoSched(sched_targets(root)),
        ),
        lx(
            m("linux.net.bbr", "TCP BBR congestion control", "Uses Google's BBR algorithm with the fq queue for new TCP connections: steadier throughput and lower latency on lossy or busy links. Needs the tcp_bbr module already loaded. Resets on reboot.", Network, Advanced).place("latency", "tweaks").place("tweaks", "advanced"),
            Kind::Bbr,
        ),
        // KDE Plasma desktop
        lx(
            kde("linux.kde.baloo-off", "Turn off file indexing (Baloo)", "Stops KDE's file indexer from reading through your files in the background, which is what makes the disk and a processor core busy after large downloads or game installs. File search then finds names only in the folder you are in, and no longer searches inside files. Takes effect at the next sign-in; turning it back on re-indexes."),
            Kind::Kde(vec![("baloofilerc", "Basic Settings", "Indexing-Enabled", "false")]),
        ),
        lx(
            kde("linux.kde.animations-instant", "Instant desktop animations", "Windows, menus and desktop switches appear at once instead of sliding or fading: the Animation speed slider at its fastest position. A matter of taste; it does not change game performance. Takes effect at the next sign-in."),
            Kind::Kde(vec![("kdeglobals", "KDE", "AnimationDurationFactor", "0")]),
        ),
        lx(
            kde("linux.kde.blur-off", "No blur behind panels and menus", "Turns off the blur effect of the desktop. Saves a little graphics work on old or integrated graphics; a game running fullscreen is not affected. Takes effect at the next sign-in."),
            Kind::Kde(vec![("kwinrc", "Plugins", "blurEnabled", "false")]),
        ),
        lx(
            kde("linux.kde.splash-off", "No splash screen at sign-in", "Skips the logo screen while the desktop loads, so you see the desktop as soon as it is there."),
            Kind::Kde(vec![("ksplashrc", "KSplash", "Engine", "none"), ("ksplashrc", "KSplash", "Theme", "None")]),
        ),
        // Security hardening
        lx(
            m("linux.sec.dmesg-restrict", "Hide the kernel log from normal users", "Only root can read the kernel log (dmesg), which can leak memory addresses useful to an exploit. Ubuntu already does this; it is here so the hardening score can check it. Resets on reboot.", Security, Safe).place("security", "hardening"),
            Kind::Sysctls(vec![("kernel.dmesg_restrict", "1")]),
        ),
        lx(
            m("linux.sec.syncookies", "SYN-flood protection", "Keeps the network stack answering when flooded with half-open connections. On by default on most distributions. Resets on reboot.", Security, Safe).place("security", "hardening"),
            Kind::Sysctls(vec![("net.ipv4.tcp_syncookies", "1")]),
        ),
        lx(
            m("linux.sec.no-redirects", "Ignore ICMP redirects", "A desktop never needs routers to re-route it on the fly; accepting redirects lets anyone on the local network divert your traffic. Also stops this PC sending them. Resets on reboot.", Security, Safe).place("security", "hardening"),
            Kind::Sysctls(vec![
                ("net.ipv4.conf.all.accept_redirects", "0"),
                ("net.ipv4.conf.default.accept_redirects", "0"),
                ("net.ipv4.conf.all.secure_redirects", "0"),
                ("net.ipv4.conf.default.secure_redirects", "0"),
                ("net.ipv6.conf.all.accept_redirects", "0"),
                ("net.ipv6.conf.default.accept_redirects", "0"),
                ("net.ipv4.conf.all.send_redirects", "0"),
                ("net.ipv4.conf.default.send_redirects", "0"),
            ]),
        ),
        lx(
            m("linux.sec.protected-files", "Stricter protection in shared folders", "Stops a program writing into a file or pipe someone else planted in /tmp or another world-writable folder — a classic way to trick a privileged program. Resets on reboot.", Security, Advanced).place("security", "hardening"),
            Kind::Sysctls(vec![("fs.protected_fifos", "2"), ("fs.protected_regular", "2")]),
        ),
        lx(
            m("linux.sec.kptr-restrict", "Hide kernel addresses from everyone", "Kernel memory addresses are hidden even from root, which makes kernel exploits harder. Profilers like perf can no longer show kernel function names. Resets on reboot.", Security, Caution).place("security", "hardening"),
            Kind::Sysctls(vec![("kernel.kptr_restrict", "2")]),
        ),
        lx(
            m("linux.sec.ptrace-admin-only", "Only root may debug other programs", "Stops one program reading another's memory (yama ptrace_scope 2). Malware running as you can no longer scrape your browser or password manager. Debuggers (gdb, IDE debuggers) only work as root. Resets on reboot.", Security, Caution).place("security", "hardening"),
            Kind::Sysctls(vec![("kernel.yama.ptrace_scope", "2")]),
        ),
        lx(
            m("linux.sec.rp-filter-strict", "Strict reverse-path filtering", "Drops packets that arrive on an interface they couldn't have come from, which blocks some spoofing. Can break multi-homed setups and some VPN configurations. Resets on reboot.", Security, Caution).place("security", "hardening"),
            Kind::Sysctls(vec![("net.ipv4.conf.all.rp_filter", "1"), ("net.ipv4.conf.default.rp_filter", "1")]),
        ),
        lx(
            m("linux.fw.inbound-deny", "Block unsolicited incoming connections", "Loads a GridLock nftables table that drops new incoming connections; replies to your own traffic, loopback, ICMP errors and DHCP still pass. Also blocks hosting games, KDE Connect, Steam Remote Play and file sharing. Not offered when ufw or firewalld already runs. Resets on reboot.", Security, Caution).place("security", "hardening"),
            Kind::Inbound,
        ),
    ];
    // The KDE desktop switches mean nothing without Plasma.
    if !super::kde::present(root) {
        all.retain(|t| !t.meta().id.starts_with("linux.kde."));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::io::LinuxIo;
    use gridlock_core::SnapshotStore;
    use gridlock_core::tweak::{Detection, Verification};

    fn w(root: &Path, p: &str, s: &str) {
        let f = root.join(p.trim_start_matches('/'));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, s).unwrap();
    }

    fn fake_linux() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for p in 0..2 {
            w(r, &format!("/sys/devices/system/cpu/cpufreq/policy{p}/scaling_governor"), "powersave\n");
            w(r, &format!("/sys/devices/system/cpu/cpufreq/policy{p}/scaling_available_governors"), "performance powersave\n");
        }
        w(r, "/sys/block/nvme0n1/queue/scheduler", "[mq-deadline] kyber none\n");
        w(r, "/sys/block/nvme0n1/queue/rotational", "0\n");
        w(r, "/sys/block/sda/queue/scheduler", "none [mq-deadline] bfq\n");
        w(r, "/sys/block/sda/queue/rotational", "1\n");
        w(r, "/sys/block/loop0/queue/scheduler", "[none] mq-deadline\n");
        w(r, "/sys/block/loop0/queue/rotational", "0\n");
        for (k, v) in [
            ("vm/swappiness", "60"),
            ("vm/max_map_count", "65530"),
            ("kernel/split_lock_mitigate", "1"),
            ("net/ipv4/tcp_available_congestion_control", "reno cubic bbr"),
            ("net/ipv4/tcp_congestion_control", "cubic"),
            ("net/core/default_qdisc", "fq_codel"),
            ("kernel/dmesg_restrict", "0"),
            ("kernel/kptr_restrict", "1"),
            ("kernel/yama/ptrace_scope", "1"),
            ("net/ipv4/tcp_syncookies", "1"),
            ("fs/protected_fifos", "1"),
            ("fs/protected_regular", "1"),
            ("net/ipv4/conf/all/rp_filter", "2"),
            ("net/ipv4/conf/default/rp_filter", "2"),
        ] {
            w(r, &format!("/proc/sys/{k}"), &format!("{v}\n"));
        }
        for k in ["ipv4/conf/all", "ipv4/conf/default", "ipv6/conf/all", "ipv6/conf/default"] {
            w(r, &format!("/proc/sys/net/{k}/accept_redirects"), "1\n");
            w(r, &format!("/proc/sys/net/{k}/secure_redirects"), "1\n");
            w(r, &format!("/proc/sys/net/{k}/send_redirects"), "1\n");
        }
        w(r, "/sim/power-profile", "balanced");
        w(r, "/usr/bin/plasmashell", "");
        w(r, "/home/.config/kwinrc", "[Plugins]\nblurEnabled=true\n");
        t
    }

    #[test]
    fn bundles_name_real_tweaks() {
        let t = fake_linux();
        let cat = catalog(t.path());
        for b in BUNDLES {
            assert!(gridlock_core::protocol::valid_id(b.id));
            for id in b.tweaks {
                assert!(cat.iter().any(|x| x.meta().id == *id), "{}: unknown tweak {id}", b.id);
            }
        }
    }

    #[test]
    fn every_tweak_applies_verifies_and_rolls_back_on_a_fake_root() {
        let t = fake_linux();
        let io = LinuxIo::simulated(t.path());
        let store = SnapshotStore::open(t.path().join("var/lib/gridlock/snapshots.json"));
        let cat = catalog(t.path());
        let before: Vec<_> = cat.iter().map(|x| x.preview(&io)).collect();
        for x in &cat {
            assert!(gridlock_core::protocol::valid_id(&x.meta().id), "{}", x.meta().id);
            match x.detect(&io) {
                Detection::NotApplied { .. } => {
                    x.apply(&io, &store).unwrap_or_else(|e| panic!("{}: {e}", x.meta().id));
                    assert_eq!(x.verify(&io), Verification::Verified, "{}", x.meta().id);
                }
                Detection::Applied => {}
                Detection::Refused { refusal } => panic!("{} refused: {refusal}", x.meta().id),
            }
        }
        assert_eq!(fs::read_to_string(t.path().join("proc/sys/vm/max_map_count")).unwrap(), "1048576");
        assert_eq!(fs::read_to_string(t.path().join("sim/power-profile")).unwrap(), "performance");
        assert!(t.path().join("run/gridlock/nft/gridlock_inbound.nft").exists());
        let rb = gridlock_core::engine::rollback_all(&io, &store).unwrap();
        assert!(rb.failed.is_empty(), "{:?}", rb.failed);
        // Everything is back where it was.
        for (x, b) in cat.iter().zip(before) {
            let now = x.preview(&io).unwrap();
            let b = b.unwrap();
            for (c0, c1) in b.changes.iter().zip(now.changes.iter()) {
                assert!(gridlock_core::engine::same(c0.from.as_ref(), c1.from.as_ref()), "{} {}", x.meta().id, c0.target);
            }
        }
        assert!(!t.path().join("run/gridlock/nft/gridlock_inbound.nft").exists());
        assert_eq!(fs::read_to_string(t.path().join("sim/power-profile")).unwrap(), "balanced");
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn io_scheduler_picks_nvme_none_and_hdd_bfq_only() {
        let t = fake_linux();
        let v = sched_targets(t.path());
        assert_eq!(v, vec![("nvme0n1".to_string(), "none"), ("sda".to_string(), "bfq")]);
    }

    #[test]
    fn conflicts_with_power_managers_and_firewalls() {
        let t = fake_linux();
        w(t.path(), "/proc/1234/comm", "power-profiles-\n");
        w(t.path(), "/etc/ufw/ufw.conf", "ENABLED=yes\n");
        let io = LinuxIo::simulated(t.path());
        let cat = catalog(t.path());
        let get = |id: &str| cat.iter().find(|x| x.meta().id == id).unwrap();
        assert!(matches!(get("linux.cpu.governor-performance").detect(&io), Detection::Refused { refusal: Refusal::Conflict(_) }));
        assert!(matches!(get("linux.fw.inbound-deny").detect(&io), Detection::Refused { refusal: Refusal::Conflict(_) }));
    }

    #[test]
    fn missing_kernel_features_are_unsupported_not_errors() {
        let t = fake_linux();
        fs::remove_file(t.path().join("proc/sys/kernel/split_lock_mitigate")).unwrap();
        fs::write(t.path().join("proc/sys/net/ipv4/tcp_available_congestion_control"), "reno cubic").unwrap();
        let io = LinuxIo::simulated(t.path());
        let cat = catalog(t.path());
        for id in ["linux.kernel.split-lock-off", "linux.net.bbr"] {
            let x = cat.iter().find(|x| x.meta().id == id).unwrap();
            assert!(matches!(x.detect(&io), Detection::Refused { refusal: Refusal::Unsupported(_) }), "{id}");
        }
    }

    #[test]
    fn max_map_count_never_lowers() {
        let t = fake_linux();
        fs::write(t.path().join("proc/sys/vm/max_map_count"), "2147483642").unwrap();
        let io = LinuxIo::simulated(t.path());
        let cat = catalog(t.path());
        let x = cat.iter().find(|x| x.meta().id == "linux.vm.max-map-count").unwrap();
        assert_eq!(x.detect(&io), Detection::Applied);
    }

    #[test]
    fn reads_the_profile_names_from_the_bus() {
        let list = serde_json::json!([{"Profile":{"type":"s","data":"balanced"},"Driver":{"type":"s","data":"multiple"}},{"Profile":{"type":"s","data":"performance"}}]);
        assert_eq!(profile_names(&list), Some(vec!["balanced".to_string(), "performance".to_string()]));
        assert_eq!(profile_names(&serde_json::json!([])), None);
        assert_eq!(profile_names(&serde_json::Value::Null), None);
    }

    #[test]
    fn parses_powerprofilesctl_list() {
        let s = "  performance:\n    CpuDriver:\tintel_pstate\n    Degraded:   no\n\n* balanced:\n    CpuDriver:\tintel_pstate\n\n  power-saver:\n    CpuDriver:\tintel_pstate\n";
        assert_eq!(parse_profiles(s), vec!["performance", "balanced", "power-saver"]);
    }
}
