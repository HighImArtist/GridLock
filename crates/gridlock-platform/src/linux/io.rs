//! `SystemIo` for Linux: sysfs/procfs files, power-profiles-daemon,
//! nftables tables and NVML, all resolved under a root directory.
//!
//! * Real system: root `/`, commands from absolute paths only.
//! * Simulation (`GRIDLOCK_SIM_ROOT`, tests): a directory tree that mirrors
//!   `/sys` and `/proc/sys`; the command-backed targets (power profile,
//!   nftables, NVIDIA power limit) are emulated with files under `<root>/sim/`.
//!   Nothing outside that directory is touched.

use super::allow;
use gridlock_core::target::parse_profile_table;
use gridlock_core::{AttrFormat, Refusal, SystemIo, Target, Value};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const NFT: &str = "/usr/sbin/nft";
pub const IW: &str = "/usr/sbin/iw";
pub const TC: &str = "/usr/sbin/tc";
pub const POWERPROFILESCTL: &str = "/usr/bin/powerprofilesctl";
const BUSCTL: &str = "/usr/bin/busctl";

/// A property of the power profile service, asked straight from it. powerprofilesctl gives the same answer, but is a
/// Python program that takes a tenth of a second to start.
pub(super) fn power_profile_property(name: &str) -> Option<serde_json::Value> {
    let out = Command::new(BUSCTL)
        .args(["--json=short", "get-property", "net.hadess.PowerProfiles", "/net/hadess/PowerProfiles", "net.hadess.PowerProfiles", name])
        .env_clear()
        .envs(super::HELPER_ENV.iter().copied())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    serde_json::from_slice::<serde_json::Value>(&out.stdout).ok().map(|mut v| v["data"].take())
}
/// Copies of the nftables rulesets GridLock loaded (tmpfs: gone at reboot,
/// like the tables themselves). World-readable so the UI can show status.
pub const NFT_RUN_DIR: &str = "/run/gridlock/nft";

pub struct LinuxIo {
    root: PathBuf,
    simulated: bool,
}

impl LinuxIo {
    pub fn real() -> Self {
        LinuxIo { root: PathBuf::from("/"), simulated: false }
    }
    pub fn simulated(root: impl Into<PathBuf>) -> Self {
        LinuxIo { root: root.into(), simulated: true }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn resolve(&self, abs: &str) -> PathBuf {
        self.root.join(abs.trim_start_matches('/'))
    }
    fn sim(&self, name: &str) -> PathBuf {
        self.root.join("sim").join(name)
    }

    /// The user's NVIDIA application profiles file (`~/.nv/…-rc`); in
    /// simulation a file under the fake root.
    fn nv_profiles_path(&self) -> Result<PathBuf, String> {
        if self.simulated {
            return Ok(self.sim("nvidia-application-profiles-rc"));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute()).ok_or("no home folder")?;
        Ok(home.join(".nv/nvidia-application-profiles-rc"))
    }

    /// One of the user's desktop settings files and its text ("" when it
    /// does not exist yet). A link or folder in its place is refused.
    fn user_ini(&self, file: &str) -> Result<(PathBuf, String), String> {
        let path = super::kde::config_dir(&self.root, self.simulated)?.join(file);
        match fs::symlink_metadata(&path) {
            Ok(m) if !m.file_type().is_file() => Err(format!("{} isn't a regular file, so GridLock leaves it alone", path.display())),
            Ok(m) if m.len() > 4 * 1024 * 1024 => Err(format!("{} is too large to be a settings file", path.display())),
            Ok(_) => fs::read_to_string(&path).map(|t| (path, t)).map_err(|e| e.to_string()),
            Err(_) => Ok((path, String::new())),
        }
    }

    fn nv_profiles(&self) -> Result<serde_json::Value, String> {
        let f = self.nv_profiles_path()?;
        match fs::symlink_metadata(&f) {
            Ok(m) if !m.file_type().is_file() => {
                Err("the NVIDIA application profiles path isn't a regular file, so GridLock leaves it alone".into())
            }
            Ok(_) => crate::nvcpl::rc_parse(&fs::read_to_string(&f).map_err(|e| e.to_string())?),
            Err(_) => crate::nvcpl::rc_parse(""),
        }
    }

    fn write_nv_profiles(&self, doc: &serde_json::Value) -> Result<(), String> {
        let f = self.nv_profiles_path()?;
        if crate::nvcpl::rc_is_empty(doc) {
            return match fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let dir = f.parent().ok_or("no folder")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = dir.join(".nvidia-application-profiles-rc.gridlock-tmp");
        let text = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
        fs::write(&tmp, format!("{text}\n")).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &f).map_err(|e| e.to_string())
    }

    fn sysctl_path(key: &str) -> Result<String, String> {
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
            || key.contains("..")
        {
            return Err(format!("invalid sysctl key {key:?}"));
        }
        Ok(format!("/proc/sys/{}", key.replace('.', "/")))
    }

    /// The real file behind a kernel path must stay inside `/sys` or
    /// `/proc/sys` after following symlinks (sysfs is full of them).
    fn confined(&self, abs: &str) -> Result<PathBuf, String> {
        let p = self.resolve(abs);
        let real = fs::canonicalize(&p).map_err(|e| format!("{abs}: {e}"))?;
        let ok = [self.resolve("/sys"), self.resolve("/proc/sys"), self.resolve("/proc/irq")]
            .iter()
            .filter_map(|b| fs::canonicalize(b).ok())
            .any(|b| real.starts_with(b));
        if ok { Ok(real) } else { Err(format!("{abs} resolves outside /sys, /proc/sys and /proc/irq")) }
    }

    fn read_file(&self, abs: &str) -> Result<Option<String>, String> {
        match fs::read_to_string(self.resolve(abs)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{abs}: {e}")),
        }
    }

    fn write_kernel_file(&self, abs: &str, text: &str) -> Result<(), String> {
        let real = self.confined(abs)?;
        // No create, no truncate semantics games: sysfs/procfs take one write.
        let mut f = fs::OpenOptions::new().write(true).truncate(self.simulated).open(&real).map_err(|e| format!("{abs}: {e}"))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("{abs}: {e}"))
    }

    /// Simulation of a kernel selector file: writing a choice moves the
    /// `[brackets]` / the `*` marker, and an unknown choice is EINVAL.
    fn sim_selector_write(&self, abs: &str, format: AttrFormat, choice: &str) -> Result<(), String> {
        let real = self.confined(abs)?;
        let text = fs::read_to_string(&real).map_err(|e| format!("{abs}: {e}"))?;
        let new = match format {
            AttrFormat::Bracketed => {
                let opts: Vec<String> = text.split_whitespace().map(|o| o.trim_matches(['[', ']']).to_string()).collect();
                if !opts.iter().any(|o| o == choice) {
                    return Err(format!("{abs}: Invalid argument"));
                }
                opts.iter().map(|o| if o == choice { format!("[{o}]") } else { o.clone() }).collect::<Vec<_>>().join(" ") + "\n"
            }
            AttrFormat::StarredTable => {
                let rows = parse_profile_table(&text);
                let idx: u32 = choice.parse().map_err(|_| format!("{abs}: Invalid argument"))?;
                if !rows.iter().any(|r| r.0 == idx) {
                    return Err(format!("{abs}: Invalid argument"));
                }
                rows.iter().map(|r| format!("{:>3} {}{}:\n", r.0, r.1, if r.0 == idx { "*" } else { " " })).collect()
            }
            AttrFormat::Plain => choice.to_string(),
        };
        fs::write(&real, new).map_err(|e| format!("{abs}: {e}"))
    }

    fn run(&self, exe: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
        let mut cmd = Command::new(exe);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).env_clear().envs(super::HELPER_ENV.iter().copied());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().map_err(|e| format!("{exe}: {e}"))?;
        if let (Some(text), Some(mut si)) = (stdin, child.stdin.take()) {
            si.write_all(text.as_bytes()).map_err(|e| format!("{exe}: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("{exe}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("{exe} failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    fn nft_copy(&self, name: &str) -> PathBuf {
        self.resolve(&format!("{NFT_RUN_DIR}/{name}.nft"))
    }

    /// The loaded table as the kernel reports it (`nft list table`), never
    /// GridLock's copy. Root only; in simulation the copy is the table.
    pub fn nft_live(&self, family: &str, name: &str) -> Result<Option<String>, String> {
        if self.simulated {
            return Ok(fs::read_to_string(self.nft_copy(name)).ok());
        }
        if !is_root() {
            return Err("only the helper (root) can ask the kernel for nftables state".into());
        }
        match self.run(NFT, &["list", "table", family, name], None) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.contains("No such file or directory") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// GridLock's record of a table it loaded (`/run/gridlock/nft`).
    pub fn nft_record_path(&self, name: &str) -> PathBuf {
        self.nft_copy(name)
    }

    /// Whether the table is loaded. Real: `nft list table` (needs root, so an
    /// unprivileged caller gets an error and fails closed). Simulated: the
    /// copy file is the table.
    fn nft_exists(&self, family: &str, name: &str) -> Result<bool, String> {
        // Unprivileged (the UI) can't list nftables; GridLock's own copy in
        // /run says whether the helper loaded it. The helper, as root,
        // always asks the kernel.
        if self.simulated || !is_root() {
            return Ok(self.nft_copy(name).exists());
        }
        match self.run(NFT, &["list", "table", family, name], None) {
            Ok(_) => Ok(true),
            Err(e) if e.contains("No such file or directory") => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Effective UID 0, from /proc (no libc dependency).
pub fn is_root() -> bool {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(2).map(str::to_string)))
        .is_some_and(|euid| euid == "0")
}

/// `Power save: on` from `iw dev X get power_save`.
pub fn parse_power_save(out: &str) -> Option<bool> {
    let v = out.lines().find_map(|l| l.trim().strip_prefix("Power save:"))?.trim();
    match v {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// The root qdisc of `tc qdisc show dev X root`: its kind, or `cake:<Mbit/s>`
/// for a CAKE shaper with a bandwidth limit.
pub fn parse_root_qdisc(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.starts_with("qdisc ") && l.contains(" root"))?;
    let mut w = line.split_whitespace().skip(1);
    let kind = w.next()?.to_string();
    if kind == "cake" {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(i) = words.iter().position(|x| *x == "bandwidth")
            && let Some(bw) = words.get(i + 1)
        {
            let mbit = if let Some(m) = bw.strip_suffix("Mbit") {
                m.parse::<f64>().ok()
            } else if let Some(g) = bw.strip_suffix("Gbit") {
                g.parse::<f64>().ok().map(|g| g * 1000.0)
            } else {
                bw.strip_suffix("Kbit").and_then(|k| k.parse::<f64>().ok()).map(|k| k / 1000.0)
            };
            if let Some(m) = mbit {
                return Some(format!("cake:{}", m.round().max(1.0) as u32));
            }
        }
    }
    kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_').then_some(kind)
}

fn bracketed(s: &str) -> Option<String> {
    let a = s.find('[')?;
    let b = s[a..].find(']')? + a;
    Some(s[a + 1..b].to_string())
}

impl SystemIo for LinuxIo {
    fn read(&self, t: &Target) -> Result<Option<Value>, String> {
        match t {
            Target::KernelAttr { path, format } => {
                let Some(raw) = self.read_file(path)? else { return Ok(None) };
                let v = match format {
                    AttrFormat::Plain => raw.trim().to_string(),
                    AttrFormat::Bracketed => bracketed(&raw).ok_or_else(|| format!("{path}: no [active] entry"))?,
                    AttrFormat::StarredTable => parse_profile_table(&raw)
                        .into_iter()
                        .find(|r| r.2)
                        .map(|r| r.0.to_string())
                        .ok_or_else(|| format!("{path}: no active profile marked"))?,
                };
                Ok(Some(Value::Text(v)))
            }
            Target::Sysctl { key } => Ok(self.read_file(&Self::sysctl_path(key)?)?.map(|s| Value::Text(s.trim().to_string()))),
            Target::PowerProfile => {
                if self.simulated {
                    return Ok(fs::read_to_string(self.sim("power-profile")).ok().map(|s| Value::Text(s.trim().into())));
                }
                if !Path::new(POWERPROFILESCTL).exists() {
                    return Ok(None);
                }
                if let Some(now) = power_profile_property("ActiveProfile").as_ref().and_then(|v| v.as_str()) {
                    return Ok(Some(Value::Text(now.to_string())));
                }
                self.run(POWERPROFILESCTL, &["get"], None).map(|s| Some(Value::Text(s.trim().to_string())))
            }
            Target::NftTable { family, name } => {
                if !self.nft_exists(family, name)? {
                    return Ok(None);
                }
                Ok(Some(Value::Text(fs::read_to_string(self.nft_copy(name)).unwrap_or_else(|_| "<loaded, not by GridLock>".into()))))
            }
            Target::NvidiaPowerLimit { uuid } => {
                if self.simulated {
                    return Ok(fs::read_to_string(self.sim(&format!("nvidia-power-{uuid}")))
                        .ok()
                        .and_then(|s| s.trim().parse().ok())
                        .map(Value::U32));
                }
                gridlock_gpu::nvidia::power_limit(uuid).map(|p| Some(Value::U32(p.current_mw)))
            }
            Target::IrqAffinity { irq } => {
                Ok(self.read_file(&format!("/proc/irq/{irq}/smp_affinity_list"))?.map(|s| Value::Text(s.trim().to_string())))
            }
            Target::NvidiaClockOffset { uuid, domain } => {
                if self.simulated {
                    return Ok(Some(Value::Text(
                        fs::read_to_string(self.sim(&format!("nvidia-offset-{domain}-{uuid}")))
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|_| "0".into()),
                    )));
                }
                gridlock_gpu::oc::read_offset(uuid, domain)
            }
            Target::NvidiaFan { uuid, fan } => {
                if self.simulated {
                    return Ok(Some(Value::Text(
                        fs::read_to_string(self.sim(&format!("nvidia-fan{fan}-{uuid}")))
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|_| "auto".into()),
                    )));
                }
                gridlock_gpu::oc::read_fan(uuid, *fan)
            }
            Target::WifiPowerSave { iface } => {
                if self.simulated {
                    return Ok(fs::read_to_string(self.sim(&format!("wifi-powersave-{iface}")))
                        .ok()
                        .map(|s| Value::Text(s.trim().to_string())));
                }
                let out = self.run(IW, &["dev", iface, "get", "power_save"], None)?;
                Ok(parse_power_save(&out).map(|on| Value::text(if on { "on" } else { "off" })))
            }
            Target::Qdisc { iface } => {
                if self.simulated {
                    return Ok(fs::read_to_string(self.sim(&format!("qdisc-{iface}"))).ok().map(|s| Value::Text(s.trim().to_string())));
                }
                let out = self.run(TC, &["qdisc", "show", "dev", iface, "root"], None)?;
                Ok(parse_root_qdisc(&out).map(Value::Text))
            }
            Target::NvAppProfile { key } => {
                let doc = self.nv_profiles()?;
                Ok(crate::nvcpl::rc_get(&doc, key).map(Value::Text))
            }
            Target::UserIni { file, group, key } => {
                allow::check(t).map_err(|e| e.to_string())?;
                super::kde::ini_get(&self.user_ini(file)?.1, group, key).map(|v| v.map(Value::Text))
            }
            Target::Registry { .. }
            | Target::WindowsPowerScheme
            | Target::WindowsPowerSetting { .. }
            | Target::TcpAutotuning
            | Target::NvDrs { .. } => Err("not a Linux target".into()),
        }
    }

    fn write(&self, t: &Target, v: Option<&Value>) -> Result<(), String> {
        allow::check(t).map_err(|e| e.to_string())?;
        match (t, v) {
            (Target::KernelAttr { path, format }, Some(Value::Text(s)))
                if self.simulated && *format != AttrFormat::Plain && allow::kernel_value_ok(s) =>
            {
                self.sim_selector_write(path, *format, s)
            }
            (Target::KernelAttr { .. } | Target::Sysctl { .. }, Some(Value::Text(s))) if !allow::kernel_value_ok(s) => {
                Err(format!("{s:?} is not a value GridLock writes to {t}"))
            }
            (Target::KernelAttr { path, .. }, Some(Value::Text(s))) => self.write_kernel_file(path, s),
            (Target::Sysctl { key }, Some(Value::Text(s))) => self.write_kernel_file(&Self::sysctl_path(key)?, s),
            (Target::PowerProfile, Some(Value::Text(p))) => self.write_power_profile(p),
            (Target::WifiPowerSave { iface }, Some(Value::Text(s))) if s == "on" || s == "off" => {
                if self.simulated {
                    return fs::write(self.sim(&format!("wifi-powersave-{iface}")), s).map_err(|e| e.to_string());
                }
                self.run(IW, &["dev", iface, "set", "power_save", s], None).map(|_| ())
            }
            (Target::UserIni { file, group, key }, v) => self.write_user_ini(file, group, key, v),
            (Target::NvAppProfile { key }, v) => {
                let v = match v {
                    None => None,
                    Some(Value::Text(s)) if crate::nvcpl::profile_value_allowed(key, s) => Some(s.as_str()),
                    Some(other) => return Err(format!("{other:?} isn't an option for {key}")),
                };
                let mut doc = self.nv_profiles()?;
                crate::nvcpl::rc_set(&mut doc, key, v);
                self.write_nv_profiles(&doc)
            }
            (Target::Qdisc { iface }, Some(Value::Text(s))) if allow::qdisc_value_allowed(s) => self.write_qdisc(iface, s),
            (Target::NftTable { family, name }, v) => self.write_nft_table(t, family, name, v),
            (Target::NvidiaPowerLimit { uuid }, Some(Value::U32(mw))) => {
                if self.simulated {
                    fs::create_dir_all(self.sim("")).map_err(|e| e.to_string())?;
                    return fs::write(self.sim(&format!("nvidia-power-{uuid}")), mw.to_string()).map_err(|e| e.to_string());
                }
                gridlock_gpu::nvidia::set_power_limit(uuid, *mw)
            }
            (Target::IrqAffinity { irq }, Some(Value::Text(cpus))) => {
                if cpus.is_empty() || !cpus.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'-') {
                    return Err(format!("invalid CPU list {cpus:?}"));
                }
                self.write_kernel_file(&format!("/proc/irq/{irq}/smp_affinity_list"), cpus)
            }
            (Target::NvidiaClockOffset { uuid, domain }, Some(Value::Text(mhz))) => {
                if self.simulated {
                    fs::create_dir_all(self.sim("")).map_err(|e| e.to_string())?;
                    return fs::write(self.sim(&format!("nvidia-offset-{domain}-{uuid}")), mhz).map_err(|e| e.to_string());
                }
                gridlock_gpu::oc::write_offset(uuid, domain, mhz)
            }
            (Target::NvidiaFan { uuid, fan }, Some(Value::Text(want))) => {
                if self.simulated {
                    fs::create_dir_all(self.sim("")).map_err(|e| e.to_string())?;
                    return fs::write(self.sim(&format!("nvidia-fan{fan}-{uuid}")), want).map_err(|e| e.to_string());
                }
                gridlock_gpu::oc::write_fan(uuid, *fan, want)
            }
            (_, None) => Err(format!("{t} can't be deleted")),
            (_, Some(v)) => Err(format!("unexpected value {v} for {t}")),
        }
    }

    fn check(&self, t: &Target) -> Result<(), Refusal> {
        allow::check(t)
    }

    fn is_simulated(&self) -> bool {
        self.simulated
    }
}

impl LinuxIo {
    fn write_power_profile(&self, p: &str) -> Result<(), String> {
        if !p.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return Err(format!("invalid profile {p:?}"));
        }
        if self.simulated {
            fs::create_dir_all(self.sim("")).map_err(|e| e.to_string())?;
            return fs::write(self.sim("power-profile"), p).map_err(|e| e.to_string());
        }
        self.run(POWERPROFILESCTL, &["set", p], None).map(|_| ())
    }

    fn write_user_ini(&self, file: &str, group: &str, key: &str, v: Option<&Value>) -> Result<(), String> {
        let v = match v {
            None => None,
            // Restoring puts back whatever was there; a new value
            // must be one GridLock writes for this key.
            Some(Value::Text(s)) if !s.chars().any(char::is_control) => Some(s.as_str()),
            Some(other) => return Err(format!("{other:?} isn't a value for {key}")),
        };
        if is_root() {
            return Err("this is a setting of your own account; it is never changed as root".into());
        }
        let (path, text) = self.user_ini(file)?;
        let new = super::kde::ini_set(&text, group, key, v)?;
        let dir = path.parent().ok_or("no folder")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = dir.join(format!(".{file}.gridlock-tmp"));
        fs::write(&tmp, new).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    fn write_qdisc(&self, iface: &str, s: &str) -> Result<(), String> {
        if self.simulated {
            return fs::write(self.sim(&format!("qdisc-{iface}")), s).map_err(|e| e.to_string());
        }
        match s.strip_prefix("cake:") {
            Some(mbit) => {
                let bw = format!("{mbit}mbit");
                self.run(TC, &["qdisc", "replace", "dev", iface, "root", "cake", "bandwidth", &bw], None).map(|_| ())
            }
            // Back to a default kind: deleting the root qdisc makes the
            // kernel attach its default again (mq / fq_codel / noqueue).
            None => {
                let root = || self.run(TC, &["qdisc", "show", "dev", iface, "root"], None).ok().and_then(|o| parse_root_qdisc(&o));
                if root().as_deref() == Some(s) {
                    return Ok(());
                }
                self.run(TC, &["qdisc", "del", "dev", iface, "root"], None)?;
                // The kernel attached today's default, which is not
                // always what the interface had: one that came up
                // before `net.core.default_qdisc` was set keeps
                // pfifo_fast. Put the saved kind back by name.
                if root().as_deref() != Some(s) && matches!(s, "fq_codel" | "fq" | "pfifo_fast" | "noqueue") {
                    self.run(TC, &["qdisc", "replace", "dev", iface, "root", s], None)?;
                }
                Ok(())
            }
        }
    }

    fn write_nft_table(&self, t: &Target, family: &str, name: &str, v: Option<&Value>) -> Result<(), String> {
        let copy = self.nft_copy(name);
        match v {
            Some(Value::Text(rules)) if !allow::nft_table_text_ok(family, name, rules) => {
                Err(format!("refusing to load nftables text for {t}: it is not one {family} {name} table"))
            }
            Some(Value::Text(rules)) => {
                if !self.simulated {
                    // Create-then-delete-then-define in ONE transaction:
                    // never a moment with the old table gone and the
                    // new one missing.
                    let script = format!("table {family} {name} {{}}\ndelete table {family} {name}\n{rules}");
                    self.run(NFT, &["-f", "-"], Some(&script))?;
                }
                if let Some(dir) = copy.parent() {
                    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                fs::write(&copy, rules).map_err(|e| e.to_string())
            }
            None => {
                if !self.simulated && self.nft_exists(family, name)? {
                    self.run(NFT, &["delete", "table", family, name], None)?;
                }
                match fs::remove_file(&copy) {
                    Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
                    _ => Ok(()),
                }
            }
            Some(other) => Err(format!("unexpected value {other} for {t}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(root: &Path, p: &str, s: &str) {
        let f = root.join(p.trim_start_matches('/'));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, s).unwrap();
    }

    #[test]
    fn reads_formats_and_writes_inside_root() {
        let t = tempfile::tempdir().unwrap();
        w(t.path(), "/sys/block/sda/queue/scheduler", "none [mq-deadline] bfq\n");
        w(t.path(), "/proc/sys/vm/swappiness", "60\n");
        let io = LinuxIo::simulated(t.path());
        let sched = Target::KernelAttr { path: "/sys/block/sda/queue/scheduler".into(), format: AttrFormat::Bracketed };
        assert_eq!(io.read(&sched).unwrap(), Some(Value::text("mq-deadline")));
        let sw = Target::Sysctl { key: "vm.swappiness".into() };
        assert_eq!(io.read(&sw).unwrap(), Some(Value::text("60")));
        io.write(&sw, Some(&Value::text("10"))).unwrap();
        assert_eq!(io.read(&sw).unwrap(), Some(Value::text("10")));
        // Not allowlisted: refused even in simulation.
        assert!(io.write(&Target::Sysctl { key: "kernel.modules_disabled".into() }, Some(&Value::text("1"))).is_err());
        assert_eq!(io.read(&Target::Sysctl { key: "vm.nope".into() }).unwrap(), None);
        // Selector files behave like the kernel's.
        io.write(&sched, Some(&Value::text("bfq"))).unwrap();
        assert_eq!(io.read(&sched).unwrap(), Some(Value::text("bfq")));
        assert!(io.write(&sched, Some(&Value::text("cfq"))).is_err());
    }

    #[test]
    fn symlink_out_of_sys_is_refused() {
        let t = tempfile::tempdir().unwrap();
        w(t.path(), "/etc/victim", "x");
        fs::create_dir_all(t.path().join("sys/block/sda/queue")).unwrap();
        std::os::unix::fs::symlink(t.path().join("etc/victim"), t.path().join("sys/block/sda/queue/scheduler")).unwrap();
        let io = LinuxIo::simulated(t.path());
        let sched = Target::KernelAttr { path: "/sys/block/sda/queue/scheduler".into(), format: AttrFormat::Bracketed };
        assert!(io.write(&sched, Some(&Value::text("bfq"))).is_err());
        assert_eq!(fs::read_to_string(t.path().join("etc/victim")).unwrap(), "x");
    }

    #[test]
    fn simulated_nft_and_profile() {
        let t = tempfile::tempdir().unwrap();
        let io = LinuxIo::simulated(t.path());
        let tab = Target::NftTable { family: "inet".into(), name: "gridlock_inbound".into() };
        assert_eq!(io.read(&tab).unwrap(), None);
        io.write(&tab, Some(&Value::text("table inet gridlock_inbound {}"))).unwrap();
        // Finding 9: a crafted store entry is refused at the write.
        assert!(io.write(&tab, Some(&Value::text("flush ruleset\ninclude \"/etc/shadow\"\n"))).is_err());
        let sw = Target::Sysctl { key: "vm.swappiness".into() };
        fs::create_dir_all(t.path().join("proc/sys/vm")).unwrap();
        fs::write(t.path().join("proc/sys/vm/swappiness"), "60").unwrap();
        assert!(io.write(&sw, Some(&Value::text("10\n$(reboot)"))).is_err());
        assert_eq!(fs::read_to_string(t.path().join("proc/sys/vm/swappiness")).unwrap(), "60");
        assert!(io.read(&tab).unwrap().is_some());
        io.write(&tab, None).unwrap();
        assert_eq!(io.read(&tab).unwrap(), None);
        assert!(io.write(&Target::PowerProfile, Some(&Value::text("perf; rm -rf"))).is_err());
    }
}
