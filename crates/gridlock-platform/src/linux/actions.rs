//! Linux side of the action catalog (`crate::actions`). Every command is an
//! absolute path with literal arguments; a curated argument is one separate
//! argv entry. Admin actions run inside the helper (as root, environment
//! cleared); per-user ones run in the UI process with the session's bus.

use crate::Platform;
use crate::actions::{ActionSpec, tail};
use gridlock_core::protocol::Response;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// Run one tool. `session` keeps the user's bus/runtime variables (for
/// `systemctl --user`, flatpak --user) — never as root: the helper's tools
/// always get the cleared environment.
pub fn tool(exe: &str, args: &[&str], session: bool) -> Result<String, String> {
    let (out, err, ok) = run_tool(exe, args, session)?;
    let text = format!("{out}\n{err}");
    if ok { Ok(tail(&text, 40)) } else { Err(tail(&text, 20)) }
}

/// Like [`tool`], for output that is parsed instead of shown: everything the
/// tool wrote to standard output, without its messages on standard error.
pub fn tool_out(exe: &str, args: &[&str], session: bool) -> Result<String, String> {
    let (out, err, ok) = run_tool(exe, args, session)?;
    if ok { Ok(out) } else { Err(tail(&format!("{out}\n{err}"), 20)) }
}

fn run_tool(exe: &str, args: &[&str], session: bool) -> Result<(String, String, bool), String> {
    if !Path::new(exe).exists() {
        return Err(format!("{exe} is not installed"));
    }
    let mut c = Command::new(exe);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if !session || super::io::is_root() {
        c.env_clear().envs(super::HELPER_ENV.iter().copied()).env("DEBIAN_FRONTEND", "noninteractive");
    } else {
        c.env("LC_ALL", "C");
    }
    let out = c.output().map_err(|e| format!("{exe}: {e}"))?;
    Ok((String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned(), out.status.success()))
}

fn respond(label: &str, r: Result<String, String>) -> Response {
    match r {
        Ok(out) => Response::ok(format!("{label}: done"), serde_json::json!({ "output": out })),
        Err(e) => Response::err(format!("{label} failed: {e}")),
    }
}

/// The name of the account that started the helper (never root).
pub fn caller_account() -> Result<String, String> {
    use crate::games::{user_name, valid_name};
    let uid = super::caller_uid().filter(|u| *u != 0).ok_or("couldn't tell which account asked for this")?;
    user_name(Path::new("/"), uid)
        .or_else(|| tool_out("/usr/bin/id", &["-nu", &uid.to_string()], false).ok().map(|o| o.trim().to_string()).filter(|n| valid_name(n)))
        .ok_or_else(|| "couldn't find the name of your account".to_string())
}

const FLATPAK: &str = "/usr/bin/flatpak";
const RUNUSER: &str = "/usr/sbin/runuser";

/// Flatpak apps installed for one account live in that account's home
/// folder, where root's `flatpak` does not look. The helper runs those
/// commands as the account that asked.
pub fn flatpak_as_caller(args: &[&str]) -> Result<String, String> {
    let user = caller_account()?;
    let mut full = vec!["-u", user.as_str(), "--", FLATPAK];
    full.extend_from_slice(args);
    tool_out(RUNUSER, &full, false)
}

/// The app ids in a `flatpak list --columns=application` answer.
pub fn flatpak_ids(out: &str) -> Vec<String> {
    out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.contains(' ')).collect()
}

/// Uninstall one Flatpak app wherever it is installed: system-wide (as root)
/// or for the account that asked.
fn flatpak_uninstall(id: &str) -> Result<String, String> {
    let system =
        tool_out(FLATPAK, &["list", "--system", "--app", "--columns=application"], false).map(|o| flatpak_ids(&o)).unwrap_or_default();
    if system.iter().any(|a| a == id) {
        return tool(FLATPAK, &["uninstall", "--system", "--noninteractive", "-y", id], false);
    }
    if !super::io::is_root() {
        return tool(FLATPAK, &["uninstall", "--user", "--noninteractive", "-y", id], true);
    }
    flatpak_as_caller(&["uninstall", "--user", "--noninteractive", "-y", id])
}

/// Create GameMode's group when it is missing and add the account that
/// started the helper to it. Both names are checked and passed as separate
/// arguments.
fn gamemode_group_setup() -> Result<String, String> {
    use crate::games::{gamemode_group, group_members};
    let root = Path::new("/");
    let Some(group) = gamemode_group(root) else {
        return Ok("This GameMode version needs no group.".into());
    };
    let user = caller_account()?;
    if group_members(root, &group).is_some_and(|m| m.contains(&user)) {
        return Ok(format!("{user} is already in the group {group}."));
    }
    if group_members(root, &group).is_none() {
        // The package ships the group's definition; some installs skip it.
        let conf = "/usr/lib/sysusers.d/gamemode.conf";
        let sysusers = "/usr/bin/systemd-sysusers";
        if Path::new(conf).exists() && Path::new(sysusers).exists() {
            let _ = tool(sysusers, &[conf], false);
        }
        if group_members(root, &group).is_none() {
            tool("/usr/sbin/groupadd", &["--system", &group], false)?;
        }
    }
    tool("/usr/sbin/usermod", &["-a", "-G", &group, &user], false)?;
    Ok(format!("{user} added to the group {group}; GameMode can now set the processor to full speed."))
}

fn my_uid() -> Option<u32> {
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Delete `uid`'s regular files older than `age` under `dir`, never following
/// a link and never entering a directory someone else owns.
pub fn clean_old_files(dir: &Path, uid: u32, age: Duration) -> (u64, u64, u64) {
    let (mut n, mut bytes, mut skipped) = (0u64, 0u64, 0u64);
    let cut = SystemTime::now() - age;
    let Ok(rd) = fs::read_dir(dir) else { return (0, 0, 0) };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = fs::symlink_metadata(&p) else { continue };
        if m.file_type().is_symlink() || m.uid() != uid {
            continue;
        }
        if m.is_dir() {
            let (a, b, c) = clean_old_files(&p, uid, age);
            n += a;
            bytes += b;
            skipped += c;
            if m.modified().is_ok_and(|t| t < cut) {
                let _ = fs::remove_dir(&p); // only succeeds when empty
            }
        } else if m.is_file() && m.modified().is_ok_and(|t| t < cut) {
            match fs::remove_file(&p) {
                Ok(()) => {
                    n += 1;
                    bytes += m.len();
                }
                Err(_) => skipped += 1,
            }
        }
    }
    (n, bytes, skipped)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute())
}

pub fn run(p: &Platform, s: &ActionSpec, arg: Option<&str>) -> Response {
    let label = s.label;
    match s.id {
        "linux.update.install" => match arg {
            Some(version) => crate::update::install_linux(version),
            None => Response::err("this action needs a version"),
        },
        "linux.clamav.scan-downloads" => {
            let Some(dl) = crate::scan::interceptor::watch_dirs(p).into_iter().next() else {
                return Response::err("No Downloads folder found");
            };
            crate::scan::engine::scan_folder(&dl)
        }
        "linux.repair.temp-clean" => {
            let Some(uid) = my_uid() else { return Response::err("couldn't tell which user this is") };
            if uid == 0 {
                return Response::err("refusing to clean temp folders as root");
            }
            let (mut n, mut b, mut k) = (0, 0, 0);
            for d in ["/tmp", "/var/tmp"] {
                let (a, bb, c) = clean_old_files(Path::new(d), uid, Duration::from_secs(86_400));
                n += a;
                b += bb;
                k += c;
            }
            Response::ok(
                format!("Removed {n} file(s), freed {:.1} MB. Skipped {k} in use or protected (normal).", b as f64 / 1_048_576.0),
                serde_json::Value::Null,
            )
        }
        "linux.repair.thumbnails" => {
            let Some(h) = home() else { return Response::err("HOME is not set") };
            let t = h.join(".cache/thumbnails");
            match fs::symlink_metadata(&t) {
                Ok(m) if m.file_type().is_symlink() => Response::err("~/.cache/thumbnails is a link; GridLock leaves it alone"),
                Ok(_) => match fs::remove_dir_all(&t) {
                    Ok(()) => Response::ok("Thumbnail cache deleted; it is rebuilt as you browse", serde_json::Value::Null),
                    Err(e) => Response::err(format!("couldn't delete the thumbnail cache: {e}")),
                },
                Err(_) => Response::ok("There was no thumbnail cache to delete", serde_json::Value::Null),
            }
        }
        "linux.repair.audio-restart" => respond(
            label,
            tool(SYSTEMCTL, &["--user", "restart", "pipewire.service", "pipewire-pulse.service", "wireplumber.service"], true),
        ),
        "linux.repair.plasma-restart" => respond(label, tool(SYSTEMCTL, &["--user", "restart", "plasma-plasmashell.service"], true)),
        "linux.repair.failed-reset" => respond(label, tool(SYSTEMCTL, &["reset-failed"], false)),
        "linux.repair.journal-vacuum" => respond(label, tool("/usr/bin/journalctl", &["--vacuum-time=14d"], false)),
        "linux.repair.dpkg-configure" => respond(label, tool("/usr/bin/dpkg", &["--configure", "-a"], false)),
        "linux.repair.dns-flush" => respond(label, tool("/usr/bin/resolvectl", &["flush-caches"], false)),
        // Desktops run NetworkManager; servers and cloud images systemd-networkd.
        "linux.repair.net-restart" => {
            match ["NetworkManager.service", "systemd-networkd.service"]
                .into_iter()
                .find(|unit| tool(SYSTEMCTL, &["is-active", "--quiet", unit], false).is_ok())
            {
                Some(unit) => respond(label, tool(SYSTEMCTL, &["restart", unit], false)),
                None => Response::err("Neither NetworkManager nor systemd-networkd is running here, so GridLock has nothing to restart."),
            }
        }
        "linux.repair.cups-restart" => respond(label, tool(SYSTEMCTL, &["restart", "cups.service"], false)),
        "linux.nvidia.driver-update" => match crate::nvdriver::linux::update() {
            Ok(note) => Response::ok(note, serde_json::Value::Null),
            Err(e) => Response::err(format!("{label} failed: {e}")),
        },
        "linux.fw.update" => match arg {
            Some(dev) => respond(label, tool("/usr/bin/fwupdmgr", &["update", dev, "--assume-yes", "--no-reboot-check"], false)),
            None => Response::err("no device"),
        },
        "linux.debloat.flatpak-remove" => match arg {
            Some(id) => respond(label, flatpak_uninstall(id)),
            None => Response::err("no app"),
        },
        "linux.debloat.snap-remove" => match arg {
            Some(id) => respond(label, tool("/usr/bin/snap", &["remove", id], false)),
            None => Response::err("no snap"),
        },
        "linux.debloat.apt-remove" => match arg {
            Some(id) => respond(label, tool("/usr/bin/apt-get", &["remove", "-y", id], false)),
            None => Response::err("no package"),
        },
        "linux.debloat.auto" => {
            let list = match crate::debloat::removable(p) {
                Ok(l) => l,
                Err(e) => return Response::err(e),
            };
            let (mut ok, mut failed) = (Vec::new(), Vec::new());
            for r in crate::debloat::auto_targets(&list) {
                let action = r.kind.action();
                if let Err(e) = crate::debloat::removal_allowed(p, action, &r.id) {
                    failed.push(format!("{}: {e}", r.name));
                    continue;
                }
                let res = match action {
                    "linux.debloat.flatpak-remove" => flatpak_uninstall(&r.id),
                    "linux.debloat.snap-remove" => tool("/usr/bin/snap", &["remove", &r.id], false),
                    _ => tool("/usr/bin/apt-get", &["remove", "-y", &r.id], false),
                };
                match res {
                    Ok(_) => ok.push(r.name.clone()),
                    Err(e) => failed.push(format!("{}: {}", r.name, e.lines().last().unwrap_or(""))),
                }
            }
            if failed.is_empty() {
                Response::ok(format!("Auto-delete finished — {} app(s) removed", ok.len()), serde_json::json!({ "removed": ok }))
            } else {
                Response::err(format!("Removed {}, failed: {}", ok.len(), failed.join("; ")))
            }
        }
        // The argument is one of the two curated package names.
        "linux.gaming.install" => match arg {
            Some(pkg) => match tool("/usr/bin/apt-get", &["install", "-y", "--no-install-recommends", pkg], false) {
                // GameMode 1.8+ only works fully for members of its group.
                Ok(out) if pkg == "gamemode" => match gamemode_group_setup() {
                    Ok(note) => Response::ok(format!("{label}: done. {note}"), serde_json::json!({ "output": out })),
                    Err(e) => Response::err(format!(
                        "GameMode is installed, but your account could not be added to its group: {e}. Try \"Add me\" on Game Profiles."
                    )),
                },
                r => respond(label, r),
            },
            None => Response::err("no package"),
        },
        "linux.gaming.gamemode-group" => match gamemode_group_setup() {
            Ok(note) => Response::ok(note, serde_json::Value::Null),
            Err(e) => Response::err(format!("{label} failed: {e}")),
        },
        "linux.app.flatpak-install" => match arg {
            Some(id) => {
                let fp = "/usr/bin/flatpak";
                let remote = tool(
                    fp,
                    &["remote-add", "--user", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"],
                    true,
                );
                if let Err(e) = remote {
                    return Response::err(format!("couldn't add the Flathub source: {e}"));
                }
                respond(label, tool(fp, &["install", "--user", "--noninteractive", "-y", "flathub", id], true))
            }
            None => Response::err("no app"),
        },
        other => Response::err(format!("{other} has no Linux implementation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn flatpak_list_lines_become_app_ids() {
        let out = "com.github.tchx84.Flatseal\n  org.kde.kmines  \n\nerror: something went wrong\n";
        assert_eq!(super::flatpak_ids(out), ["com.github.tchx84.Flatseal", "org.kde.kmines"]);
    }

    #[test]
    fn temp_clean_skips_links_new_files_and_other_owners() {
        let t = tempfile::tempdir().unwrap();
        let uid = my_uid().unwrap();
        let old = t.path().join("old.txt");
        fs::write(&old, "x").unwrap();
        let past = SystemTime::now() - Duration::from_secs(3 * 86_400);
        fs::File::options().write(true).open(&old).unwrap().set_modified(past).unwrap();
        let fresh = t.path().join("fresh.txt");
        fs::write(&fresh, "y").unwrap();
        // A link to a file outside must never be followed or removed through.
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("keep.txt");
        fs::write(&target, "z").unwrap();
        fs::File::options().write(true).open(&target).unwrap().set_modified(past).unwrap();
        symlink(&target, t.path().join("link")).unwrap();
        symlink(outside.path(), t.path().join("dirlink")).unwrap();
        let (n, _, _) = clean_old_files(t.path(), uid, Duration::from_secs(86_400));
        assert_eq!(n, 1);
        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(target.exists());
        // A different uid owns nothing here: nothing is removed.
        fs::write(&old, "x").unwrap();
        fs::File::options().write(true).open(&old).unwrap().set_modified(past).unwrap();
        assert_eq!(clean_old_files(t.path(), uid.wrapping_add(1), Duration::from_secs(86_400)).0, 0);
    }
}
