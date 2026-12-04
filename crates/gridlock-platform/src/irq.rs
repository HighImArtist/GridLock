//! MSI / IRQ Affinity panel.
//!
//! * **Windows** (ported from the legacy `msimode.rs`): Message-Signaled
//!   Interrupts and an optional CPU affinity for display adapters and NVMe
//!   controllers, written under the device's `Enum\…\Interrupt Management`
//!   key. Reboot-to-revert, so the boot watchdog is armed with the exact undo
//!   writes before anything is written. Refused while a kernel anti-cheat is
//!   present (or detection is inconclusive), and never on the controller of
//!   the Windows boot disk (or on every NVMe controller when that can't be
//!   identified) — a bad interrupt setting there stops Windows reading its
//!   own disk, which no watchdog can recover from.
//! * **Linux**: `/proc/irq/N/smp_affinity_list` for the GPU, network, audio,
//!   USB and NVMe admin interrupts. Runtime only (a reboot resets it) and
//!   refused while irqbalance runs, since it would move them back.
//!
//! The device is always resolved from a list GridLock built itself; the lever
//! id is a hash of the device, never a path from the caller.

use crate::Platform;
use gridlock_core::lever::{Domain, Lever, parse_cpu_list};
use gridlock_core::tweak::{Category, Persistence, Privilege, Tier, Tweak, TweakMeta};
use gridlock_core::{Refusal, SystemIo, Target, Value};
use serde::Serialize;

/// What the panel lists (one row per lever).
#[derive(Debug, Clone, Serialize)]
pub struct IrqDevice {
    pub lever_id: String,
    pub kind: &'static str,
    pub desc: String,
    /// Windows: the PnP instance id. Linux: `IRQ <n>`.
    pub source: String,
    /// MSI on (Windows; `None` = not set / unknown).
    pub msi: Option<bool>,
    /// The CPUs it may use now (`0-11`), when known.
    pub cpus: Option<String>,
    /// Why it can't be changed, when it can't.
    pub locked: Option<String>,
}

/// Logical CPUs (`/sys/devices/system/cpu/online` under the root, else the
/// runtime's count), capped at 64 (one KAFFINITY word, as in the original).
pub fn cpu_count(p: &Platform) -> u32 {
    let from_sys = std::fs::read_to_string(p.root().join("sys/devices/system/cpu/online"))
        .ok()
        .and_then(|s| s.trim().rsplit([',', '-']).next().and_then(|n| n.parse::<u32>().ok()))
        .map(|max| max + 1);
    from_sys.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)).min(64)
}

/// FNV-1a: a short stable id from a device name.
#[cfg_attr(not(windows), allow(dead_code))]
fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.to_ascii_uppercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn meta(id: String, name: String, desc: &str, persistence: Persistence) -> TweakMeta {
    let mut m = TweakMeta::new(id, name, desc)
        .category(Category::Performance)
        .tier(Tier::Caution)
        .privilege(Privilege::Admin)
        .persistence(persistence)
        .place("msimode", "devices");
    m.needs_reboot = persistence == Persistence::Persistent;
    m
}

// ── Linux ───────────────────────────────────────────────────

/// Interrupt action names (`nvidia`, `nvme0q0`, `enp5s0`) → panel group.
pub fn classify(action: &str, nics: &[String]) -> Option<&'static str> {
    let a = action.to_ascii_lowercase();
    if ["nvidia", "amdgpu", "i915", "xe", "nouveau", "radeon"].contains(&a.as_str()) {
        return Some("GPU");
    }
    if let Some(rest) = a.strip_prefix("nvme") {
        // Only the admin queue: I/O queues use kernel-managed affinity and refuse writes.
        return rest.ends_with("q0").then_some("Storage");
    }
    if a.starts_with("snd_") {
        return Some("Audio");
    }
    if a.starts_with("xhci") || a.starts_with("ehci") {
        return Some("USB");
    }
    if nics.iter().any(|n| a == *n || a.starts_with(&format!("{n}-")))
        || ["iwlwifi", "r8169", "igc", "e1000e", "mt7921e", "ath11k_pci"].contains(&a.as_str())
    {
        return Some("Network");
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_irqs(p: &Platform) -> Vec<(u32, &'static str, String)> {
    let root = p.root();
    let nics: Vec<String> = std::fs::read_dir(root.join("sys/class/net"))
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "lo").collect())
        .unwrap_or_default();
    let Ok(rd) = std::fs::read_dir(root.join("proc/irq")) else { return Vec::new() };
    let mut v = Vec::new();
    for e in rd.filter_map(|e| e.ok()) {
        let Ok(irq) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        if !e.path().join("smp_affinity_list").exists() {
            continue;
        }
        // Each action registered on the IRQ is a subdirectory named after it.
        let Ok(sub) = std::fs::read_dir(e.path()) else { continue };
        let actions: Vec<String> = sub
            .filter_map(|s| s.ok())
            .filter(|s| s.file_type().is_ok_and(|t| t.is_dir()))
            .map(|s| s.file_name().to_string_lossy().into_owned())
            .collect();
        if let Some(kind) = actions.iter().find_map(|a| classify(a, &nics)) {
            v.push((irq, kind, actions.join(", ")));
        }
    }
    v.sort_by_key(|(irq, kind, _)| (["GPU", "Network", "Storage", "Audio", "USB"].iter().position(|k| k == kind), *irq));
    v
}

#[cfg(target_os = "linux")]
struct LinuxIrq {
    meta: TweakMeta,
    irq: u32,
    cpus: u32,
    root: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl Lever for LinuxIrq {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let current = match io.read(&Target::IrqAffinity { irq: self.irq }).map_err(Refusal::Unknown)? {
            Some(v) => v.to_string(),
            None => return Err(Refusal::Unsupported(format!("IRQ {} is gone", self.irq))),
        };
        Ok(Domain::CpuSet { cpus: self.cpus, current })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        let owners = crate::linux::tweaks::running(&self.root, &["irqbalance"]);
        if !owners.is_empty() {
            return Err(Refusal::Conflict("irqbalance is running and would move this interrupt back; stop it first".into()));
        }
        let cpus = parse_cpu_list(arg, self.cpus)?;
        let t = Target::IrqAffinity { irq: self.irq };
        if io.read(&t).map_err(Refusal::Unknown)?.is_none() {
            return Err(Refusal::Unsupported(format!("IRQ {} is gone", self.irq)));
        }
        Ok(vec![(t, Some(Value::text(gridlock_core::lever::format_cpu_list(&cpus))))])
    }
}

// ── Windows ─────────────────────────────────────────────────

#[cfg(windows)]
fn enum_base(instance: &str) -> String {
    format!("HKLM\\SYSTEM\\CurrentControlSet\\Enum\\{instance}\\Device Parameters\\Interrupt Management")
}

#[cfg(windows)]
struct WinMsi {
    meta: TweakMeta,
    instance: String,
    cpus: u32,
    boot_disk: bool,
}

#[cfg(windows)]
impl WinMsi {
    fn targets(&self) -> (Target, Target, Target) {
        let im = enum_base(&self.instance);
        (
            Target::Registry { key: format!("{im}\\MessageSignaledInterruptProperties"), name: "MSISupported".into() },
            Target::Registry { key: format!("{im}\\Affinity Policy"), name: "DevicePolicy".into() },
            Target::Registry { key: format!("{im}\\Affinity Policy"), name: "AssignmentSetOverride".into() },
        )
    }
}

/// KAFFINITY (little-endian bitmask) → CPU list.
pub fn mask_to_list(bytes: &[u8]) -> String {
    let mut m = [0u8; 8];
    for (d, s) in m.iter_mut().zip(bytes) {
        *d = *s;
    }
    let mask = u64::from_le_bytes(m);
    let cpus: Vec<u32> = (0..64).filter(|i| mask & (1u64 << i) != 0).collect();
    gridlock_core::lever::format_cpu_list(&cpus)
}

/// `"1"`, `"0"`, `"1:2-3"` → (MSI on, CPUs to pin or none).
pub fn parse_msi_arg(arg: &str, cpus: u32) -> Result<(bool, Option<Vec<u32>>), Refusal> {
    let (m, c) = match arg.split_once(':') {
        Some((m, c)) => (m, Some(c)),
        None => (arg, None),
    };
    let msi = match m {
        "1" => true,
        "0" => false,
        _ => return Err(Refusal::NotAllowed("MSI must be 0 or 1".into())),
    };
    let list = match c {
        None | Some("") => None,
        Some(c) => Some(parse_cpu_list(c, cpus)?),
    };
    Ok((msi, list))
}

#[cfg(windows)]
impl Lever for WinMsi {
    fn meta(&self) -> &TweakMeta {
        &self.meta
    }
    fn domain(&self, io: &dyn SystemIo) -> Result<Domain, Refusal> {
        let (_, _, aso) = self.targets();
        let current = match io.read(&aso).map_err(Refusal::Unknown)? {
            Some(Value::Raw { bytes, .. }) => mask_to_list(&bytes),
            _ => String::new(),
        };
        Ok(Domain::CpuSet { cpus: self.cpus, current })
    }
    fn desired_for(&self, io: &dyn SystemIo, arg: &str) -> Result<Vec<(Target, Option<Value>)>, Refusal> {
        if self.boot_disk {
            return Err(Refusal::NotAllowed(
                "this is (or may be) the Windows boot disk controller — GridLock won't change its interrupt policy (a bad setting could prevent boot and isn't auto-recoverable)".into(),
            ));
        }
        let (msi, list) = parse_msi_arg(arg, self.cpus)?;
        if !io.is_simulated()
            && let Some(blocked) = crate::windows::anticheat::gate("MSI mode / interrupt affinity")
        {
            return Err(Refusal::Conflict(blocked["error"].as_str().unwrap_or("blocked by anti-cheat").to_string()));
        }
        let (m, pol, aso) = self.targets();
        let mut v = vec![(m, Some(Value::U32(msi as u32)))];
        if let Some(cpus) = list {
            let mask = gridlock_core::lever::cpu_mask(&cpus);
            v.push((pol, Some(Value::U32(4)))); // IRQ_POLICY_SPECIFIED_PROCESSORS
            v.push((aso, Some(Value::Raw { ty: 3, bytes: mask.to_le_bytes().to_vec() })));
        }
        Ok(v)
    }
}

/// Every device lever on this machine, with the registry key of its MSI
/// switch on Windows (for the panel's MSI column).
fn entries(p: &Platform) -> Vec<(Box<dyn Lever>, Option<Target>)> {
    let cpus = cpu_count(p);
    let mut v: Vec<(Box<dyn Lever>, Option<Target>)> = Vec::new();
    #[cfg(target_os = "linux")]
    for (irq, kind, actions) in linux_irqs(p) {
        v.push((
            Box::new(LinuxIrq {
                meta: meta(
                    format!("linux.irq.{irq}"),
                    format!("{kind}: {actions} (IRQ {irq})"),
                    "Which CPU cores service this device's interrupts. Pinning a game-critical device (GPU, network) away from the cores a game uses can smooth frame times. Resets on reboot; Restore puts the previous cores back now.",
                    Persistence::UntilReboot,
                ),
                irq,
                cpus,
                root: p.root().to_path_buf(),
            }),
            None,
        ));
    }
    #[cfg(windows)]
    if !p.is_simulated() {
        let boot = crate::windows::msimode::boot_controller();
        let mut add = |kind: &'static str, list: Vec<(String, String)>| {
            for (instance, desc) in list {
                let boot_disk = kind == "Storage" && boot.as_ref().is_none_or(|b| instance.eq_ignore_ascii_case(b));
                let label = if desc.is_empty() { instance.clone() } else { desc };
                let l = WinMsi {
                    meta: meta(
                        format!("win.msi.{}", short_hash(&instance)),
                        format!("{kind}: {label}"),
                        "Message-Signaled Interrupts and, optionally, which CPU cores service this device. Takes effect after a restart. A boot watchdog undoes it automatically if Windows then fails to start three times; Restore Points undo it any time.",
                        Persistence::Persistent,
                    ),
                    instance,
                    cpus,
                    boot_disk,
                };
                let msi = l.targets().0;
                v.push((Box::new(l), Some(msi)));
            }
        };
        add("GPU", crate::windows::msimode::enumerate(&crate::windows::msimode::GUID_DISPLAY));
        add("Storage", crate::windows::msimode::storage_controllers());
    }
    let _ = cpus;
    v
}

pub fn levers(p: &Platform) -> Vec<Box<dyn Lever>> {
    entries(p).into_iter().map(|(l, _)| l).collect()
}

/// The rows the panel shows.
pub fn devices(p: &Platform) -> Vec<IrqDevice> {
    let io = p.io();
    entries(p)
        .into_iter()
        .map(|(l, msi_target)| {
            let m = l.meta();
            let (kind, desc) = m.name.split_once(": ").map(|(k, d)| (k.to_string(), d.to_string())).unwrap_or_default();
            let kind = ["GPU", "Network", "Storage", "Audio", "USB"].into_iter().find(|k| *k == kind).unwrap_or("Device");
            let (cpus, locked) = match l.domain(io) {
                Ok(Domain::CpuSet { current, .. }) => ((!current.is_empty()).then_some(current), None),
                Ok(_) => (None, None),
                Err(e) => (None, Some(e.to_string())),
            };
            let msi = msi_target.and_then(|t| match io.read(&t) {
                Ok(Some(Value::U32(v))) => Some(v == 1),
                _ => None,
            });
            IrqDevice { lever_id: m.id.clone(), kind, source: m.id.clone(), desc, msi, cpus, locked }
        })
        .collect()
}

/// Before a lever is applied in the helper: arm the boot watchdog with the
/// true originals when the change only takes effect at the next boot.
/// Returns whether this call armed it.
pub fn before_apply(p: &Platform, t: &dyn Tweak) -> Result<bool, String> {
    if !t.meta().needs_reboot {
        return Ok(false);
    }
    let io = p.io();
    let plan = t.desired(io).map_err(|e| e.to_string())?;
    let mut undo = Vec::new();
    for (target, _) in plan {
        // An unreadable original must never be recorded as "absent" (the undo
        // would then delete a value that existed): refuse instead.
        let value = io.read(&target).map_err(|e| format!("couldn't back up {target}, so nothing was changed: {e}"))?;
        undo.push(gridlock_core::watchdog::UndoOp { target, value });
    }
    #[cfg(windows)]
    if !p.is_simulated() {
        // Elevated here: make sure the service that replays the undo at boot is registered.
        crate::windows::ensure_watchdog_service();
    }
    p.watchdog()
        .arm(&t.meta().name, undo, gridlock_core::watchdog::DEFAULT_THRESHOLD)
        .map_err(|e| format!("couldn't arm the boot watchdog, so nothing was changed: {e}"))?;
    Ok(true)
}

/// A note for the success message.
pub fn after_apply(p: &Platform, t: &dyn Tweak) -> Option<String> {
    t.meta().needs_reboot.then(|| {
        format!(
            " — restart to apply. {}",
            if p.watchdog_service_ready() {
                "A boot watchdog will undo it automatically if the next boots fail."
            } else {
                "The boot watchdog service isn't installed (GridLock isn't running from Program Files), so undo it from Restore Points if the restart misbehaves."
            }
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_keeps_useful_devices_only() {
        let nics = vec!["enp5s0".to_string()];
        assert_eq!(classify("nvidia", &nics), Some("GPU"));
        assert_eq!(classify("nvme0q0", &nics), Some("Storage"));
        assert_eq!(classify("nvme0q3", &nics), None);
        assert_eq!(classify("enp5s0", &nics), Some("Network"));
        assert_eq!(classify("enp5s0-rx-0", &nics), Some("Network"));
        assert_eq!(classify("snd_hda_intel:card0", &nics), Some("Audio"));
        assert_eq!(classify("acpi", &nics), None);
        assert_eq!(classify("i8042", &nics), None);
    }

    #[test]
    fn msi_args_and_masks() {
        assert_eq!(parse_msi_arg("1", 12).unwrap(), (true, None));
        assert_eq!(parse_msi_arg("0:", 12).unwrap(), (false, None));
        assert_eq!(parse_msi_arg("1:2-3", 12).unwrap(), (true, Some(vec![2, 3])));
        assert!(parse_msi_arg("2", 12).is_err());
        assert!(parse_msi_arg("1:12", 12).is_err());
        assert_eq!(mask_to_list(&0b1100u64.to_le_bytes()), "2-3");
        assert_eq!(short_hash("PCI\\VEN_10DE"), short_hash("pci\\ven_10de"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_irq_lever_on_a_fake_root() {
        use gridlock_core::SnapshotStore;
        use gridlock_core::lever::WithArg;
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let w = |p: &str, s: &str| {
            let f = r.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        w("sys/devices/system/cpu/online", "0-11\n");
        w("proc/irq/150/smp_affinity_list", "0-11\n");
        std::fs::create_dir_all(r.join("proc/irq/150/nvidia")).unwrap();
        w("proc/irq/9/smp_affinity_list", "0-11\n");
        std::fs::create_dir_all(r.join("proc/irq/9/acpi")).unwrap();
        let p = Platform::simulated(r.to_path_buf());
        let lv = levers(&p);
        assert_eq!(lv.len(), 1);
        assert_eq!(lv[0].meta().id, "linux.irq.150");
        let store = SnapshotStore::open(r.join("snap.json"));
        assert!(lv[0].desired_for(p.io(), "12").is_err());
        WithArg { lever: lv[0].as_ref(), arg: "2-3".into() }.apply(p.io(), &store).unwrap();
        assert_eq!(std::fs::read_to_string(r.join("proc/irq/150/smp_affinity_list")).unwrap().trim(), "2-3");
        gridlock_core::engine::rollback_tweak("linux.irq.150", p.io(), &store).unwrap();
        assert_eq!(std::fs::read_to_string(r.join("proc/irq/150/smp_affinity_list")).unwrap().trim(), "0-11");
    }
}
