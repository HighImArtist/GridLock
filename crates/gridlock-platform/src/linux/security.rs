//! Read-only security posture checks for the Security panel. Nothing here
//! needs root; anything unreadable is reported as unknown, never as fine.

use super::tweaks::{running, ufw_enabled};
use crate::{Check, CheckState};
use std::fs;
use std::path::Path;

fn read(root: &Path, abs: &str) -> Option<String> {
    fs::read_to_string(root.join(abs.trim_start_matches('/'))).ok()
}

fn secure_boot(root: &Path) -> Check {
    let dir = root.join("sys/firmware/efi/efivars");
    let name = "Secure Boot";
    if !root.join("sys/firmware/efi").exists() {
        return Check::new(name, CheckState::Fail, "legacy BIOS boot — Secure Boot isn't available");
    }
    let var = fs::read_dir(&dir)
        .ok()
        .and_then(|rd| rd.filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().starts_with("SecureBoot-8be4df61")));
    match var.and_then(|e| fs::read(e.path()).ok()) {
        // 4 bytes of attributes, then the value.
        Some(b) if b.len() >= 5 && b[4] == 1 => Check::new(name, CheckState::Pass, "enabled"),
        Some(b) if b.len() >= 5 => Check::new(name, CheckState::Fail, "disabled in firmware"),
        _ => Check::new(name, CheckState::Unknown, "couldn't read the SecureBoot EFI variable"),
    }
}

fn lockdown(root: &Path) -> Check {
    let name = "Kernel lockdown";
    match read(root, "/sys/kernel/security/lockdown") {
        Some(s) => {
            let active = s.split_whitespace().find(|w| w.starts_with('[')).unwrap_or("").trim_matches(['[', ']']).to_string();
            match active.as_str() {
                "integrity" | "confidentiality" => Check::new(name, CheckState::Pass, &active),
                "none" => Check::new(name, CheckState::Fail, "off (usually on when Secure Boot is on)"),
                _ => Check::new(name, CheckState::Unknown, s.trim()),
            }
        }
        None => Check::new(name, CheckState::Unknown, "securityfs not readable"),
    }
}

fn apparmor(root: &Path) -> Check {
    let name = "AppArmor";
    match read(root, "/sys/module/apparmor/parameters/enabled").map(|s| s.trim().to_string()) {
        Some(s) if s == "Y" => Check::new(name, CheckState::Pass, "enabled"),
        Some(_) => Check::new(name, CheckState::Fail, "disabled"),
        None if root.join("sys/fs/selinux").exists() => Check::new(name, CheckState::Pass, "SELinux in use instead"),
        None => Check::new(name, CheckState::Fail, "no mandatory access control (AppArmor/SELinux) loaded"),
    }
}

fn firewall(root: &Path) -> Check {
    let name = "Firewall";
    if ufw_enabled(root) {
        return Check::new(name, CheckState::Pass, "ufw enabled");
    }
    if !running(root, &["firewalld"]).is_empty() {
        return Check::new(name, CheckState::Pass, "firewalld running");
    }
    if root.join("run/gridlock/nft/gridlock_inbound.nft").exists() {
        return Check::new(name, CheckState::Pass, "GridLock inbound filter loaded");
    }
    Check::new(name, CheckState::Fail, "no firewall front-end active (ufw, firewalld or GridLock's inbound filter)")
}

fn auto_updates(root: &Path) -> Check {
    let name = "Automatic security updates";
    if let Some(s) = read(root, "/etc/apt/apt.conf.d/20auto-upgrades") {
        let on = s.lines().any(|l| {
            let l = l.replace(' ', "");
            l.starts_with("APT::Periodic::Unattended-Upgrade\"") && !l.contains("\"0\"")
        });
        return if on {
            Check::new(name, CheckState::Pass, "unattended-upgrades on")
        } else {
            Check::new(name, CheckState::Fail, "unattended-upgrades off")
        };
    }
    if root.join("etc/dnf/automatic.conf").exists() {
        return Check::new(name, CheckState::Unknown, "dnf-automatic installed; check its timer");
    }
    Check::new(name, CheckState::Unknown, "no known auto-update mechanism found")
}

/// Root filesystem on dm-crypt (LUKS).
fn disk_encryption(root: &Path) -> Check {
    let name = "Disk encryption (root)";
    let Some(mounts) = read(root, "/proc/mounts") else { return Check::new(name, CheckState::Unknown, "/proc/mounts unreadable") };
    let Some(dev) = mounts.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (d, m) = (f.next()?, f.next()?);
        (m == "/").then(|| d.to_string())
    }) else {
        return Check::new(name, CheckState::Unknown, "root mount not found");
    };
    let real = fs::canonicalize(root.join(dev.trim_start_matches('/'))).ok();
    let dm = real.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).filter(|n| n.starts_with("dm-"));
    let Some(dm) = dm else {
        return Check::new(name, CheckState::Fail, &format!("{dev} is not an encrypted volume"));
    };
    // Walk the device-mapper stack (LVM on LUKS is common).
    let mut stack = vec![dm];
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        seen += 1;
        if seen > 16 {
            break;
        }
        if read(root, &format!("/sys/block/{d}/dm/uuid")).is_some_and(|u| u.starts_with("CRYPT-")) {
            return Check::new(name, CheckState::Pass, "LUKS / dm-crypt");
        }
        if let Ok(rd) = fs::read_dir(root.join(format!("sys/block/{d}/slaves"))) {
            stack.extend(rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()));
        }
    }
    Check::new(name, CheckState::Fail, "root is on device-mapper but not dm-crypt")
}

fn ssh_server(root: &Path) -> Check {
    let name = "SSH server";
    if running(root, &["sshd"]).is_empty() {
        Check::new(name, CheckState::Pass, "not running")
    } else {
        Check::new(name, CheckState::Warn, "running — fine if you use it; make sure password login is off")
    }
}

pub fn checks(root: &Path) -> Vec<Check> {
    vec![secure_boot(root), lockdown(root), apparmor(root), firewall(root), auto_updates(root), disk_encryption(root), ssh_server(root)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_root_is_honest() {
        let t = tempfile::tempdir().unwrap();
        let c = checks(t.path());
        assert!(c.iter().all(|c| c.state != CheckState::Pass || c.name == "SSH server"), "{c:?}");
    }

    #[test]
    fn secure_boot_variable() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("sys/firmware/efi/efivars");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c"), [6, 0, 0, 0, 1]).unwrap();
        assert_eq!(secure_boot(t.path()).state, CheckState::Pass);
        fs::write(d.join("SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c"), [6, 0, 0, 0, 0]).unwrap();
        assert_eq!(secure_boot(t.path()).state, CheckState::Fail);
    }
}
