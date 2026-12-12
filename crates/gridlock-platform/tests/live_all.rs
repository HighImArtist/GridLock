//! Turns on, checks and undoes every switch, lever and action GridLock offers
//! on THIS machine, and checks each effect with the system's own tools
//! (`sysctl`, `reg query`, `powercfg`, `getent`, …) instead of GridLock's own
//! read-back.
//!
//! It changes real settings, removes packages and restarts services, so it is
//! only for a throwaway machine (a VM). It does nothing unless both variables
//! are set:
//!
//! `GRIDLOCK_LIVE_ALL=1 GRIDLOCK_THROWAWAY=yes cargo test -p gridlock-platform --test live_all -- --ignored --nocapture --test-threads=1`
//!
//! - `GRIDLOCK_ADMIN=helper`: admin requests go through the installed helper
//!   (pkexec / UAC), exactly as in the program. Default on Linux.
//! - `GRIDLOCK_ADMIN=direct`: admin requests run in this process, which must
//!   be root / elevated. Default on Windows.
//! - `GRIDLOCK_SLOW=1`: also the long repairs (sfc, DISM, scans).
//! - `GRIDLOCK_RISKY=1`: also the ones that can cut the network connection.
//! - `GRIDLOCK_ONLY=<text>`: only ids that contain the text.
//! - `GRIDLOCK_LIVE_OUT=<file>`: also write every row as JSON.

use gridlock_core::lever::{Domain, Lever, WithArg};
use gridlock_core::protocol::{Request, Response};
use gridlock_core::tweak::{Change, Detection, Privilege, Tweak};
use gridlock_core::{Target, Value};
use gridlock_platform::{Platform, actions, handle_request};
use serde_json::json;
use std::process::Command;

fn env_is(name: &str, value: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == value)
}

fn armed() -> bool {
    env_is("GRIDLOCK_LIVE_ALL", "1") && env_is("GRIDLOCK_THROWAWAY", "yes")
}

fn wanted(id: &str) -> bool {
    std::env::var("GRIDLOCK_ONLY").map_or(true, |only| only.split(',').any(|o| id.contains(o)))
}

fn direct() -> bool {
    match std::env::var("GRIDLOCK_ADMIN").as_deref() {
        Ok("helper") => false,
        Ok("direct") => true,
        _ => cfg!(windows),
    }
}

/// Run a command line with the system shell: (succeeded, output).
fn sh(cmd: &str) -> (bool, String) {
    #[cfg(windows)]
    let out = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", cmd]).output();
    #[cfg(not(windows))]
    let out = Command::new("/bin/sh").args(["-c", cmd]).output();
    match out {
        Ok(o) => {
            let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            (o.status.success(), text.trim().to_string())
        }
        Err(e) => (false, format!("could not start the shell: {e}")),
    }
}

fn short(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n { format!("{}…", one.chars().take(n).collect::<String>()) } else { one }
}

#[derive(Default)]
struct Log {
    rows: Vec<serde_json::Value>,
}

impl Log {
    fn add(&mut self, kind: &str, id: &str, result: &str, detail: impl Into<String>) {
        let detail = detail.into();
        println!("LIVE {result:<8} {kind:<6} {id}: {detail}");
        self.rows.push(json!({ "kind": kind, "id": id, "result": result, "detail": detail }));
    }

    fn count(&self, result: &str) -> usize {
        self.rows.iter().filter(|r| r["result"] == result).count()
    }

    /// Print the totals, write the file, and fail the test on any failure.
    fn finish(self, what: &str) {
        let line = ["pass", "fail", "refused", "already", "skip"].map(|k| format!("{k} {}", self.count(k))).join(", ");
        println!("LIVE TOTAL {what}: {line}");
        if let Ok(path) = std::env::var("GRIDLOCK_LIVE_OUT") {
            let name = format!("{path}.{what}.json");
            std::fs::write(&name, serde_json::to_string_pretty(&self.rows).unwrap()).expect("write the result file");
        }
        let fails: Vec<String> =
            self.rows.iter().filter(|r| r["result"] == "fail").map(|r| format!("{}: {}", r["id"], r["detail"])).collect();
        assert!(fails.is_empty(), "{} failed:\n{}", fails.len(), fails.join("\n"));
    }
}

fn admin(p: &Platform, req: Request) -> Response {
    if direct() { handle_request(p, req, || Err("this request takes no input".into())) } else { p.run_admin(req, None) }
}

// ── What the system's own tools say ─────────────────────────

/// The value of a target as an outside tool reports it.
fn outside(t: &Target) -> Option<String> {
    match t {
        #[cfg(not(windows))]
        Target::Sysctl { key } => Some(sh(&format!("/usr/sbin/sysctl -n {key}")).1),
        #[cfg(not(windows))]
        Target::KernelAttr { path, .. } => std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()),
        #[cfg(not(windows))]
        Target::PowerProfile => Some(sh("powerprofilesctl get").1),
        #[cfg(not(windows))]
        Target::UserIni { file, group, key } => sh("command -v kreadconfig6")
            .0
            .then(|| sh(&format!("LC_ALL=C.UTF-8 kreadconfig6 --file '{file}' --group '{group}' --key '{key}' 2>/dev/null")).1),
        #[cfg(not(windows))]
        Target::NftTable { family, name } => {
            Some(if sh(&format!("sudo -n nft list table {family} {name}")).0 { "present" } else { "absent" }.to_string())
        }
        #[cfg(not(windows))]
        Target::IrqAffinity { irq } => {
            std::fs::read_to_string(format!("/proc/irq/{irq}/smp_affinity_list")).ok().map(|s| s.trim().to_string())
        }
        #[cfg(not(windows))]
        Target::Qdisc { iface } => Some(sh(&format!("tc qdisc show dev {iface} root")).1),
        #[cfg(windows)]
        Target::Registry { key, name } => {
            let value = if name.is_empty() { "/ve".to_string() } else { format!("/v '{name}'") };
            Some(sh(&format!("reg query '{key}' {value}")).1)
        }
        #[cfg(windows)]
        Target::WindowsPowerScheme => Some(sh("powercfg /getactivescheme").1),
        #[cfg(windows)]
        Target::WindowsPowerSetting { subgroup, setting, .. } => {
            Some(sh(&format!("powercfg /query SCHEME_CURRENT {subgroup} {setting}")).1)
        }
        #[cfg(windows)]
        Target::TcpAutotuning => Some(sh("netsh interface tcp show global").1),
        _ => None,
    }
}

/// The data column of a `reg query` answer, with its type.
#[cfg(windows)]
fn reg_data(out: &str) -> Option<(String, String)> {
    out.lines().find_map(|l| {
        let i = l.find("REG_")?;
        let mut parts = l[i..].splitn(2, char::is_whitespace);
        let ty = parts.next()?.to_string();
        Some((ty, parts.next().unwrap_or("").trim().to_string()))
    })
}

/// Whether the outside tool's answer matches `want`. `None` = this harness
/// cannot judge that kind of value.
fn agrees(t: &Target, want: &Option<Value>, out: &str) -> Option<bool> {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match (t, want) {
        #[cfg(windows)]
        (Target::Registry { .. }, None) => Some(reg_data(out).is_none()),
        #[cfg(windows)]
        (Target::Registry { .. }, Some(Value::U32(n))) => {
            let (ty, data) = reg_data(out)?;
            (ty == "REG_DWORD").then(|| u32::from_str_radix(data.trim_start_matches("0x"), 16).ok() == Some(*n))
        }
        #[cfg(windows)]
        (Target::Registry { .. }, Some(Value::Text(s))) => reg_data(out).map(|(_, data)| data == s.trim()),
        #[cfg(windows)]
        (Target::WindowsPowerScheme, Some(Value::Text(s))) => Some(out.to_lowercase().contains(&s.to_lowercase())),
        #[cfg(windows)]
        (Target::WindowsPowerSetting { ac, .. }, Some(Value::U32(n))) => {
            let label = if *ac { "Current AC Power Setting Index:" } else { "Current DC Power Setting Index:" };
            let line = out.lines().find(|l| l.contains(label))?;
            let hex = line.rsplit("0x").next()?.trim();
            Some(u32::from_str_radix(hex, 16).ok() == Some(*n))
        }
        #[cfg(windows)]
        (Target::TcpAutotuning, Some(Value::Text(s))) => {
            let line = out.lines().find(|l| l.contains("Auto-Tuning Level"))?;
            Some(line.trim().to_lowercase().ends_with(&s.to_lowercase()))
        }
        (Target::Sysctl { .. } | Target::PowerProfile | Target::IrqAffinity { .. }, Some(Value::Text(s))) => Some(norm(out) == norm(s)),
        // sysfs lists mark the active choice: `[none] mq-deadline`.
        (Target::KernelAttr { .. }, Some(Value::Text(s))) => Some(norm(out) == norm(s) || out.contains(&format!("[{}]", s.trim()))),
        (Target::UserIni { .. }, Some(Value::Text(s))) => Some(out == s),
        (Target::UserIni { .. }, None) => Some(out.is_empty()),
        (Target::NftTable { .. }, v) => Some(out == if v.is_some() { "present" } else { "absent" }),
        (Target::Qdisc { .. }, Some(Value::Text(s))) => Some(out.contains(&format!("qdisc {} ", s.split(':').next().unwrap_or(s)))),
        _ => None,
    }
}

/// Check every change of a plan against the outside tools. Returns what was
/// seen and the list of disagreements.
fn check_outside(changes: &[Change], side: fn(&Change) -> &Option<Value>) -> (Vec<String>, Vec<String>) {
    let (mut seen, mut wrong) = (Vec::new(), Vec::new());
    for c in changes {
        let Some(out) = outside(&c.target) else {
            seen.push(format!("{}: no outside tool", c.target));
            continue;
        };
        match agrees(&c.target, side(c), &out) {
            Some(true) => seen.push(format!("{} = {}", c.target, short(&out, 70))),
            Some(false) => wrong.push(format!("{}: wanted {:?}, the system says {}", c.target, side(c), short(&out, 160))),
            None => seen.push(format!("{}: not compared ({})", c.target, short(&out, 60))),
        }
    }
    (seen, wrong)
}

// ── Switches and levers ─────────────────────────────────────

/// Apply one tweak (or a lever with its argument), check it, undo it, check
/// that the originals are back.
fn round_trip(p: &Platform, kind: &str, t: &dyn Tweak, apply: impl FnOnce() -> Result<String, String>, log: &mut Log) {
    let io = p.io();
    let id = t.meta().id.clone();
    let is_admin = t.meta().privilege == Privilege::Admin;
    match t.detect(io) {
        Detection::Refused { refusal } => return log.add(kind, &id, "refused", refusal.to_string()),
        Detection::Applied => return log.add(kind, &id, "already", "already at the wanted value on this machine, so nothing to apply"),
        Detection::NotApplied { .. } => {}
    }
    let changes: Vec<Change> = match t.preview(io) {
        Ok(plan) => plan.pending().cloned().collect(),
        Err(e) => return log.add(kind, &id, "fail", format!("no plan: {e}")),
    };
    let mut problems = Vec::new();
    let applied = apply();
    if let Err(e) = &applied {
        return log.add(kind, &id, "fail", format!("apply failed: {e}"));
    }
    if t.detect(io) != Detection::Applied {
        problems.push(format!("after applying, GridLock reads it as {:?}", t.detect(io)));
    }
    let (seen_on, wrong_on) = check_outside(&changes, |c| &c.to);
    problems.extend(wrong_on.into_iter().map(|w| format!("after applying: {w}")));

    let undo = if is_admin {
        let r = admin(p, Request::RollbackTweak { id: id.clone() });
        if r.ok { Ok(r.message) } else { Err(r.message) }
    } else {
        gridlock_core::engine::rollback_tweak(&id, io, &p.user_store()).map(|r| format!("{r:?}")).map_err(|e| e.to_string())
    };
    if let Err(e) = &undo {
        problems.push(format!("undo failed: {e}"));
    }
    for c in &changes {
        match io.read(&c.target) {
            Ok(now) if now == c.from => {}
            Ok(now) => problems.push(format!("after undo, {} is {now:?}, not the original {:?}", c.target, c.from)),
            Err(e) => problems.push(format!("after undo, {} can't be read: {e}", c.target)),
        }
    }
    let (_, wrong_off) = check_outside(&changes, |c| &c.from);
    problems.extend(wrong_off.into_iter().map(|w| format!("after undo: {w}")));

    if problems.is_empty() {
        log.add(kind, &id, "pass", format!("{} change(s) applied, checked, undone, originals back. {}", changes.len(), seen_on.join("; ")));
    } else {
        log.add(kind, &id, "fail", problems.join(" | "));
    }
}

#[test]
#[ignore]
fn every_switch() {
    if !armed() {
        return;
    }
    let p = Platform::real();
    let gpus = p.gpus();
    let mut log = Log::default();
    let ids: Vec<String> = p.catalog(&gpus).iter().map(|t| t.meta().id.clone()).collect();
    for id in ids.iter().filter(|id| wanted(id)) {
        // A fresh catalog each time: one change can alter what another sees.
        let cat = p.catalog(&gpus);
        let Some(t) = cat.iter().find(|t| &t.meta().id == id) else {
            log.add("switch", id, "fail", "gone from the catalog after an earlier switch was undone");
            continue;
        };
        let is_admin = t.meta().privilege == Privilege::Admin;
        let apply = || {
            if is_admin {
                let r = admin(&p, Request::ApplyTweak { id: id.clone() });
                if r.ok { Ok(r.message) } else { Err(r.message) }
            } else {
                t.apply(p.io(), &p.user_store()).map(|r| format!("{r:?}")).map_err(|e| e.to_string())
            }
        };
        round_trip(&p, "switch", t.as_ref(), apply, &mut log);
    }
    println!(
        "LIVE store entries left: user {:?}, admin {:?}",
        p.user_store().list().map(|v| v.len()),
        p.admin_store().list().map(|v| v.len())
    );
    log.finish("switches");
}

/// A value to try for a lever that is different from what it has now.
fn lever_arg(id: &str, d: &Domain) -> Option<String> {
    if id == "linux.cpu.tune" {
        return Some("1:90".into());
    }
    if id == "win.cpu.tune" {
        return Some("2:90".into());
    }
    if id.starts_with("win.msi.") {
        return Some("1:0".into());
    }
    match d {
        Domain::Range { min, max, step, current, .. } => {
            let step = (*step).max(1);
            let mid = min + ((max - min) / 2 / step) * step;
            Some(if *current == Some(mid) { (mid + step).min(*max) } else { mid }.to_string())
        }
        Domain::CpuSet { cpus, current } => Some(if current.trim() == "0" && *cpus > 1 { "1" } else { "0" }.to_string()),
        Domain::Choice { options, current } => options.iter().find(|o| Some(*o) != current.as_ref()).cloned(),
    }
}

#[test]
#[ignore]
fn every_lever() {
    if !armed() {
        return;
    }
    let p = Platform::real();
    let gpus = p.gpus();
    let io = p.io();
    let mut log = Log::default();
    let ids: Vec<String> = p.levers(&gpus).iter().map(|l| l.meta().id.clone()).collect();
    for id in ids.iter().filter(|id| wanted(id)) {
        let levers = p.levers(&gpus);
        let Some(l) = levers.iter().find(|l| &l.meta().id == id) else {
            log.add("lever", id, "fail", "gone from the list after an earlier lever was undone");
            continue;
        };
        let l: &dyn Lever = l.as_ref();
        let dom = match l.domain(io) {
            Ok(d) => d,
            Err(refusal) => {
                log.add("lever", id, "refused", refusal.to_string());
                continue;
            }
        };
        let Some(arg) = lever_arg(id, &dom) else {
            log.add("lever", id, "fail", format!("no other value to try in {dom:?}"));
            continue;
        };
        println!("LIVE lever {id}: {} — trying {arg} in {dom:?}", l.meta().name);
        let t = WithArg { lever: l, arg: arg.clone() };
        let is_admin = l.meta().privilege == Privilege::Admin;
        let apply = || {
            if is_admin {
                let r = admin(&p, Request::ApplyLever { id: id.clone(), arg: arg.clone() });
                if r.ok { Ok(r.message) } else { Err(r.message) }
            } else {
                t.apply(io, &p.user_store()).map(|r| format!("{r:?}")).map_err(|e| e.to_string())
            }
        };
        round_trip(&p, "lever", &t, apply, &mut log);
    }
    // Levers that only take effect after a restart arm the boot watchdog.
    if p.watchdog().status().ok().flatten().is_some() {
        let r = admin(&p, Request::WatchdogDisarm);
        println!("LIVE watchdog disarm: ok={} {}", r.ok, r.message);
    }
    log.finish("levers");
}

// ── Actions ─────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct Case {
    id: &'static str,
    arg: Option<&'static str>,
    /// Shell command that sets the scene.
    pre: &'static str,
    /// Shell command that must succeed if the action did its job.
    post: &'static str,
    /// The answer the action must give; `None` = either is acceptable here.
    ok: Option<bool>,
    /// Text the answer must contain.
    says: &'static str,
    slow: bool,
    risky: bool,
}

const fn case(id: &'static str) -> Case {
    Case { id, arg: None, pre: "", post: "", ok: Some(true), says: "", slow: false, risky: false }
}

#[allow(dead_code)]
impl Case {
    const fn arg(mut self, a: &'static str) -> Self {
        self.arg = Some(a);
        self
    }
    const fn pre(mut self, c: &'static str) -> Self {
        self.pre = c;
        self
    }
    const fn post(mut self, c: &'static str) -> Self {
        self.post = c;
        self
    }
    const fn fails(mut self) -> Self {
        self.ok = Some(false);
        self
    }
    const fn either(mut self) -> Self {
        self.ok = None;
        self
    }
    const fn says(mut self, s: &'static str) -> Self {
        self.says = s;
        self
    }
    const fn slow(mut self) -> Self {
        self.slow = true;
        self
    }
    const fn risky(mut self) -> Self {
        self.risky = true;
        self
    }
}

#[cfg(target_os = "linux")]
fn cases() -> Vec<Case> {
    vec![
        case("linux.repair.temp-clean")
            .pre("touch -d '3 days ago' /tmp/gl-old.tmp; touch /tmp/gl-new.tmp; sudo -n touch -d '3 days ago' /tmp/gl-root-old.tmp; ln -sf /etc/hostname /tmp/gl-link.tmp; touch -h -d '3 days ago' /tmp/gl-link.tmp")
            .post("test ! -e /tmp/gl-old.tmp && test -e /tmp/gl-new.tmp && test -e /tmp/gl-root-old.tmp && test -s /etc/hostname"),
        case("linux.repair.thumbnails")
            .pre("mkdir -p ~/.cache/thumbnails/normal && echo x > ~/.cache/thumbnails/normal/a.png")
            .post("test ! -e ~/.cache/thumbnails/normal/a.png"),
        case("linux.repair.audio-restart")
            .pre("systemctl --user show pipewire -p ActiveEnterTimestampMonotonic --value > /tmp/gl-pw-before; cat /tmp/gl-pw-before")
            .post("systemctl --user is-active pipewire wireplumber && test \"$(systemctl --user show pipewire -p ActiveEnterTimestampMonotonic --value)\" != \"$(cat /tmp/gl-pw-before)\""),
        // No Plasma session in the VM: it must say so instead of pretending.
        case("linux.repair.plasma-restart").fails(),
        case("linux.repair.failed-reset")
            .pre("sudo -n systemd-run --quiet --unit=gl-fail-test /bin/false; sleep 1; systemctl is-failed gl-fail-test")
            .post("! systemctl is-failed gl-fail-test"),
        case("linux.repair.journal-vacuum"),
        case("linux.repair.dpkg-configure"),
        case("linux.repair.dns-flush")
            .pre("resolvectl query ubuntu.com >/dev/null 2>&1; resolvectl query archive.ubuntu.com >/dev/null 2>&1; sudo -n resolvectl statistics | grep -i 'cache size'")
            .post("sudo -n resolvectl statistics | grep -iE 'current cache size: *0'"),
        // The cloud image uses systemd-networkd, not NetworkManager.
        case("linux.repair.net-restart")
            .pre("systemctl show systemd-networkd -p ActiveEnterTimestampMonotonic --value > /tmp/gl-net-before; cat /tmp/gl-net-before")
            .post("systemctl is-active systemd-networkd && test \"$(systemctl show systemd-networkd -p ActiveEnterTimestampMonotonic --value)\" != \"$(cat /tmp/gl-net-before)\" && ip -4 addr show scope global | grep -q inet")
            .risky(),
        case("linux.repair.cups-restart")
            .pre("systemctl show cups -p ActiveEnterTimestampMonotonic --value > /tmp/gl-cups-before; cat /tmp/gl-cups-before")
            .post("systemctl is-active cups && test \"$(systemctl show cups -p ActiveEnterTimestampMonotonic --value)\" != \"$(cat /tmp/gl-cups-before)\""),
        // A real upgrade of a real NVIDIA package set: the release's 580.142
        // is put in place, GridLock brings it to what Ubuntu offers now. The
        // packages that came in as dependencies stay marked that way.
        case("linux.nvidia.driver-update")
            .pre("sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends --allow-downgrades nvidia-utils-580=580.142-0ubuntu3 libnvidia-compute-580=580.142-0ubuntu3 nvidia-kernel-common-580=580.142-0ubuntu3 >/dev/null 2>&1; sudo -n apt-mark auto libnvidia-compute-580 nvidia-kernel-common-580 >/dev/null; dpkg-query -W -f='${Package} ${Version}\n' nvidia-utils-580 libnvidia-compute-580 nvidia-kernel-common-580; dpkg-query -W -f='${Version}' nvidia-utils-580 | grep -q '^580.142-'")
            .post("dpkg-query -W -f='${Package} ${Version}\n' nvidia-utils-580 libnvidia-compute-580 nvidia-kernel-common-580; want=$(apt-cache policy nvidia-utils-580 | awk '/Candidate:/ {print $2}'); test \"$want\" != 580.142-0ubuntu3 && for p in nvidia-utils-580 libnvidia-compute-580 nvidia-kernel-common-580; do test \"$(dpkg-query -W -f='${Version}' $p)\" = \"$want\" || exit 1; done; apt-mark showauto libnvidia-compute-580 nvidia-kernel-common-580 | sort | tr '\n' ' '; test \"$(apt-mark showauto libnvidia-compute-580 nvidia-kernel-common-580 nvidia-utils-580 | wc -l)\" = 2")
            .says("NVIDIA driver updated from 580.142 to"),
        // Nothing newer left: it says so and changes nothing.
        case("linux.nvidia.driver-update").says("already the newest your distribution offers"),
        // No such firmware device: refused before anything runs.
        case("linux.fw.update").arg("0000000000000000000000000000000000000000").fails(),
        case("linux.debloat.apt-remove")
            .arg("popularity-contest")
            .pre("sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y -q popularity-contest >/dev/null 2>&1; dpkg -s popularity-contest | grep Status")
            .post("! dpkg -s popularity-contest 2>/dev/null | grep -q 'Status: install ok installed'"),
        // A package that is essential, and one that is not on the list.
        case("linux.debloat.apt-remove").arg("sudo").fails(),
        case("linux.debloat.apt-remove").arg("openssh-server").fails().post("dpkg -s openssh-server | grep -q 'install ok installed'"),
        case("linux.app.flatpak-install").arg("com.github.tchx84.Flatseal").post("flatpak list --user --app --columns=application | grep -qx com.github.tchx84.Flatseal"),
        case("linux.debloat.auto")
            .pre("sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends ubuntu-report >/dev/null 2>&1; flatpak install --user --noninteractive -y flathub org.kde.kmahjongg 2>&1 | tail -1; dpkg -s ubuntu-report | grep Status; flatpak list --user --app --columns=application")
            .post("! dpkg -s ubuntu-report 2>/dev/null | grep -q 'install ok installed' && ! flatpak list --user --app --columns=application | grep -q org.kde.kmahjongg && flatpak list --user --app --columns=application | grep -q Flatseal"),
        case("linux.debloat.snap-remove")
            .arg("thunderbird")
            .pre("sudo -n snap install thunderbird 2>&1 | tail -1; snap list thunderbird | tail -1")
            .post("! snap list thunderbird 2>/dev/null | grep -q thunderbird"),
        case("linux.debloat.snap-remove").arg("snapd").fails().post("snap list snapd | grep -q snapd"),
        case("linux.debloat.flatpak-remove")
            .arg("org.kde.kmines")
            .pre("flatpak install --user --noninteractive -y flathub org.kde.kmines 2>&1 | tail -1; flatpak list --user --app --columns=application | grep kmines")
            .post("! flatpak list --user --app --columns=application | grep -q org.kde.kmines"),
        // Not newer than this build: refused before anything is downloaded.
        // The real update is in live_update.rs.
        case("linux.update.install").arg("1.0.0").fails(),
        case("linux.clamav.scan-downloads")
            .pre("mkdir -p ~/Downloads && printf 'X5O!P%%@AP[4\\\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*' > ~/Downloads/gl-eicar-test.com && echo hello > ~/Downloads/gl-clean.txt && ls -la ~/Downloads")
            // A find is reported as a problem (ok=false) with the file named; nothing is deleted.
            .fails()
            .says("gl-eicar-test.com")
            .post("test -e ~/Downloads/gl-eicar-test.com && test -e ~/Downloads/gl-clean.txt"),
        case("linux.clamav.scan-downloads").pre("rm -f ~/Downloads/gl-eicar-test.com; ls ~/Downloads").post("test -e ~/Downloads/gl-clean.txt"),
        case("linux.gaming.install")
            .arg("gamemode")
            .pre("sudo -n apt-get remove -y -q gamemode gamemode-daemon >/dev/null 2>&1; sudo -n groupdel gamemode 2>/dev/null; getent group gamemode || echo 'no gamemode group'")
            .post("dpkg -s gamemode-daemon | grep -q 'install ok installed' && getent group gamemode | grep -qE \"[:,]$(id -un)(,|$)\""),
        case("linux.gaming.gamemode-group")
            .pre("sudo -n gpasswd -d \"$(id -un)\" gamemode")
            .post("getent group gamemode | grep -qE \"[:,]$(id -un)(,|$)\""),
        case("linux.gaming.gamemode-group").says("already in the group"),
        case("linux.gaming.install").arg("mangohud").post("dpkg -s mangohud | grep -q 'install ok installed' && command -v mangohud"),
        // Not one of the two packages on the list.
        case("linux.gaming.install").arg("nmap").fails().post("! command -v nmap"),
    ]
}

#[cfg(windows)]
fn cases() -> Vec<Case> {
    const OLD_TEMP: &str = "$f = Join-Path $env:TEMP 'gl-old.tmp'; 'x' | Set-Content $f; (Get-Item $f).LastWriteTime = (Get-Date).AddDays(-3); $n = Join-Path $env:TEMP 'gl-new.tmp'; 'x' | Set-Content $n; Get-Item $f,$n | ForEach-Object { $_.Name + ' ' + $_.LastWriteTime }";
    vec![
        case("win.act.temp-clean").pre(OLD_TEMP).post("if (Test-Path (Join-Path $env:TEMP 'gl-old.tmp')) { 'old file still there'; exit 1 }"),
        case("win.repair.temp-clean")
            .pre(OLD_TEMP)
            .post("if ((Test-Path (Join-Path $env:TEMP 'gl-old.tmp')) -or -not (Test-Path (Join-Path $env:TEMP 'gl-new.tmp'))) { 'wrong files left'; exit 1 }"),
        case("win.act.diagtrack-off")
            .pre("Get-Service DiagTrack | Format-List Status,StartType")
            .post("$s = Get-Service DiagTrack; \"$($s.Status) $($s.StartType)\"; if ($s.StartType -ne 'Disabled' -or $s.Status -ne 'Stopped') { exit 1 }"),
        case("win.act.diagtrack-on").post("$s = Get-Service DiagTrack; \"$($s.Status) $($s.StartType)\"; if ($s.StartType -ne 'Automatic' -or $s.Status -ne 'Running') { exit 1 }"),
        case("win.act.telemetry-tasks-off")
            .pre("Get-ScheduledTask -TaskPath '\\Microsoft\\Windows\\Application Experience\\','\\Microsoft\\Windows\\Customer Experience Improvement Program\\' | ForEach-Object { $_.TaskName + ' ' + $_.State }")
            .post("$t = Get-ScheduledTask -TaskName 'Microsoft Compatibility Appraiser','Consolidator' -ErrorAction SilentlyContinue; $t | ForEach-Object { $_.TaskName + ' ' + $_.State }; if (($t | Where-Object TaskName -eq 'Consolidator').State -ne 'Disabled') { exit 1 }; (Get-ScheduledTask -TaskPath '\\Microsoft\\Windows\\Application Experience\\' | Where-Object State -eq 'Disabled' | Measure-Object).Count"),
        case("win.act.telemetry-tasks-on")
            .post("$t = Get-ScheduledTask -TaskName 'Microsoft Compatibility Appraiser','Consolidator' -ErrorAction SilentlyContinue; $t | ForEach-Object { $_.TaskName + ' ' + $_.State }; if (($t | Where-Object TaskName -eq 'Consolidator').State -eq 'Disabled') { exit 1 }"),
        case("win.act.sysmain-off")
            .pre("Get-Service SysMain | Format-List Status,StartType")
            .post("$s = Get-Service SysMain; \"$($s.Status) $($s.StartType)\"; if ($s.StartType -ne 'Disabled' -or $s.Status -ne 'Stopped') { exit 1 }"),
        case("win.act.sysmain-on").post("$s = Get-Service SysMain; \"$($s.Status) $($s.StartType)\"; if ($s.StartType -ne 'Automatic') { exit 1 }"),
        case("win.act.hibernate-off").pre("powercfg /a").post("powercfg /a"),
        // A VM has no hibernation to turn back on.
        case("win.act.hibernate-on").either().post("powercfg /a"),
        // Windows Server has no System Restore.
        case("win.act.restore-point").either().post("Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Select-Object -Last 2 | Format-List Description,CreationTime; exit 0"),
        case("win.act.open-system-restore").either().post("Start-Sleep 2; Get-Process rstrui -ErrorAction SilentlyContinue | Stop-Process -Force; exit 0"),
        case("win.act.winget-install")
            .arg("OO-Software.ShutUp10")
            .post("winget list --id OO-Software.ShutUp10 -e --accept-source-agreements --disable-interactivity | Select-Object -Last 2; if ($LASTEXITCODE -ne 0) { exit 1 }"),
        case("win.act.winget-install").arg("Mozilla.Firefox").fails(),
        case("win.repair.dism-check"),
        case("win.repair.sfc").slow(),
        case("win.repair.dism-scan").slow(),
        case("win.repair.dism-restore").slow(),
        case("win.repair.dism-cleanup").slow(),
        case("win.repair.chkdsk").slow(),
        case("win.repair.wu-reset")
            .pre("Get-Service wuauserv,bits,cryptsvc | ForEach-Object { $_.Name + ' ' + $_.Status }; Test-Path C:\\Windows\\SoftwareDistribution")
            .post("Get-Service wuauserv,bits,cryptsvc | ForEach-Object { $_.Name + ' ' + $_.Status }; Get-ChildItem C:\\Windows -Filter 'SoftwareDistribution*' | ForEach-Object Name; if (-not (Test-Path C:\\Windows\\SoftwareDistribution*)) { exit 1 }"),
        // Windows Server has no Microsoft Store.
        case("win.repair.store-reset").either().post("Start-Sleep 3; Get-Process WinStore.App,wsreset -ErrorAction SilentlyContinue | Stop-Process -Force; exit 0"),
        case("win.repair.audio-restart").either().post("Get-Service Audiosrv,AudioEndpointBuilder | ForEach-Object { $_.Name + ' ' + $_.Status + ' ' + $_.StartType }"),
        case("win.repair.spooler-reset").either().post("Get-Service Spooler | ForEach-Object { $_.Name + ' ' + $_.Status + ' ' + $_.StartType }"),
        case("win.repair.shell-reregister").either(),
        case("win.repair.icon-cache").either().post("Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { 'explorer ' + $_.Id }; exit 0"),
        case("win.repair.driver-scan"),
        case("win.repair.memory-test").post("Start-Sleep 2; $p = Get-Process MdSched -ErrorAction SilentlyContinue; if (-not $p) { 'MdSched did not start'; exit 1 }; $p | Stop-Process -Force"),
        case("win.pack").arg("audio").either().post("Start-Sleep 3; Get-Process msdt,SystemSettings -ErrorAction SilentlyContinue | ForEach-Object { $_.Name; Stop-Process -Id $_.Id -Force }; exit 0"),
        case("win.open-page").arg("windows_update").either().post("Start-Sleep 3; Get-Process SystemSettings -ErrorAction SilentlyContinue | ForEach-Object { $_.Name; Stop-Process -Id $_.Id -Force }; exit 0"),
        case("win.open-page").arg("device_manager").either().post("Start-Sleep 3; Get-Process mmc -ErrorAction SilentlyContinue | ForEach-Object { $_.Name; Stop-Process -Id $_.Id -Force }; exit 0"),
        case("win.open-page").arg("C:\\Windows\\System32\\cmd.exe").fails(),
        case("win.debloat.install")
            .arg("notepadpp")
            .post("winget list --id Notepad++.Notepad++ -e --accept-source-agreements --disable-interactivity | Select-Object -Last 2; if ($LASTEXITCODE -ne 0) { exit 1 }"),
        // The full Remove round trip is in live_windows.rs (program_remove_round_trip).
        case("win.debloat.uninstall").arg("m64-00000000000000000000").fails(),
        case("win.debloat.uninstall").arg("vcredist64").fails(),
        // Not newer than this build: refused before anything is downloaded.
        case("win.update.install").arg("1.0.0").fails(),
        case("win.debloat.auto").either().pre("(Get-AppxPackage | Measure-Object).Count"),
        case("win.debloat.remove").arg("Microsoft.BingWeather").either(),
        case("win.debloat.remove").arg("Microsoft.WindowsStore").fails(),
        // Not an update Windows Update offers.
        case("win.drivers.install").arg("00000000-0000-0000-0000-000000000000").fails(),
        // This machine has no NVIDIA card: it says so and downloads nothing.
        // The download, the signature check and the installer are in live_nvidia.rs.
        case("win.nvidia.driver-install").fails().says("No NVIDIA graphics card"),
        case("win.defender.booster-on").arg("pua").either().post("'PUAProtection ' + (Get-MpPreference).PUAProtection"),
        case("win.defender.booster-off").arg("pua").either().post("'PUAProtection ' + (Get-MpPreference).PUAProtection"),
        case("win.defender.boosters-recommended")
            .either()
            .post("$m = Get-MpPreference; 'PUA ' + $m.PUAProtection + ' NP ' + $m.EnableNetworkProtection + ' cloud ' + $m.CloudBlockLevel + ' ASR ' + ($m.AttackSurfaceReductionRules_Ids | Measure-Object).Count"),
        case("win.defender.quick-scan").either().slow(),
        case("win.policy-guard.enforce").fails().post("CiTool -lp | Select-String -Pattern 'GridLock' ; exit 0"),
        case("win.policy-guard.audit").either().post("CiTool -lp | Select-String -Pattern 'GridLock' -Context 0,6; exit 0"),
        case("win.policy-guard.disarm").either().post("CiTool -lp | Select-String -Pattern 'GridLock'; exit 0"),
        case("win.latency.qos-on").arg("20").either().post("Get-NetQosPolicy -ErrorAction SilentlyContinue | ForEach-Object { $_.Name + ' ' + $_.ThrottleRateActionBitsPerSecond }; exit 0"),
        case("win.latency.qos-off").post("if (Get-NetQosPolicy -ErrorAction SilentlyContinue | Where-Object Name -like 'GridLock-Throttle*') { exit 1 }"),
        // Not installed on this machine: it must say so.
        case("win.mb.open").fails(),
        case("win.amd.vcache-start").fails(),
        case("win.repair.dns-renew").risky().post("Test-Connection -Count 1 -Quiet 1.1.1.1"),
        case("win.repair.net-reset").risky(),
    ]
}

/// Actions with no case, and why.
#[cfg(target_os = "linux")]
const UNTESTED: &[(&str, &str)] = &[];
#[cfg(windows)]
const UNTESTED: &[(&str, &str)] = &[("win.defender.full-scan", "takes about an hour; the quick scan goes through the same Defender call")];

#[test]
#[ignore]
fn every_action() {
    if !armed() {
        return;
    }
    let p = Platform::real();
    let mut log = Log::default();
    let cases = cases();
    for a in actions::for_this_os() {
        if !cases.iter().any(|c| c.id == a.id) {
            match UNTESTED.iter().find(|(id, _)| *id == a.id) {
                Some((_, why)) => log.add("action", a.id, "skip", *why),
                None => log.add("action", a.id, "fail", "no live case for this action"),
            }
        }
    }
    for c in cases.iter().filter(|c| wanted(c.id)) {
        let name = match c.arg {
            Some(a) => format!("{} [{a}]", c.id),
            None => c.id.to_string(),
        };
        if c.slow && !env_is("GRIDLOCK_SLOW", "1") {
            log.add("action", &name, "skip", "long repair: runs with GRIDLOCK_SLOW=1");
            continue;
        }
        if c.risky && !env_is("GRIDLOCK_RISKY", "1") {
            log.add("action", &name, "skip", "can cut the connection: runs with GRIDLOCK_RISKY=1");
            continue;
        }
        let Some(spec) = actions::spec(c.id) else {
            log.add("action", &name, "fail", "not in the action list");
            continue;
        };
        if !c.pre.is_empty() {
            println!("LIVE before {name}: {}", short(&sh(c.pre).1, 400));
        }
        let started = std::time::Instant::now();
        let r = if spec.admin {
            admin(&p, Request::RunAction { id: c.id.into(), arg: c.arg.map(str::to_string) })
        } else {
            actions::run(&p, c.id, c.arg, false)
        };
        let mut problems = Vec::new();
        if c.ok.is_some_and(|want| want != r.ok) {
            problems.push(format!("answered ok={}, expected ok={}", r.ok, !r.ok));
        }
        let all = format!("{} {}", r.message, r.detail);
        if !c.says.is_empty() && !all.contains(c.says) {
            problems.push(format!("the answer does not mention {:?}", c.says));
        }
        if r.message.trim().is_empty() {
            problems.push("the answer has no message".into());
        }
        let mut effect = String::new();
        if !c.post.is_empty() {
            let (ok, out) = sh(c.post);
            effect = format!(" | check: {}", short(&out, 300));
            if !ok {
                problems.push(format!("the effect check failed: {}", short(&out, 300)));
            }
        }
        let said = format!(
            "ok={} in {:.1}s: {} {}{effect}",
            r.ok,
            started.elapsed().as_secs_f32(),
            short(&r.message, 260),
            short(&r.detail.to_string(), 500)
        );
        if problems.is_empty() {
            log.add("action", &name, "pass", said);
        } else {
            log.add("action", &name, "fail", format!("{} || {said}", problems.join(" | ")));
        }
    }
    log.finish("actions");
}
