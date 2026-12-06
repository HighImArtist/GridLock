//! Windows side of the action catalog (`crate::actions`; command lines in
//! `crate::winscripts`), ported from the
//! legacy `tweaks.rs` (service/task switches, winget, restore point),
//! `troubleshoot.rs` (repairs, packs), `debloat.rs` (removal/installer),
//! `main.rs` (Defender scans) and `amd.rs` (V-Cache service). Every script is
//! a literal keyed by action id; the only argument an action takes is one
//! the caller already checked against a curated list (`actions::arg_allowed`),
//! and it reaches PowerShell as `$env:GL_ARG`, never spliced into the script.

use super::compat::{ps, ps_env};
use crate::Platform;
use crate::actions::{ActionSpec, tail};
use crate::winscripts::{RESTORE_POINT_PS, WinAction, interpret_restore_point};
use gridlock_core::protocol::Response;
use serde_json::{Value, json};

/// This user's temp and LocalAppData folders (shell known folders), for the
/// scripts that clean them. Empty when Windows can't say.
fn user_vars() -> (String, String) {
    let local = super::known_folder(&::windows::Win32::UI::Shell::FOLDERID_LocalAppData)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = if local.is_empty() { String::new() } else { format!("{local}\\Temp") };
    (temp, local)
}

/// System32 tools one after another, by absolute path, clean environment.
fn run_tools(label: &str, tools: &[(&str, &[&str])]) -> Response {
    let drive = super::win_paths().system_drive();
    // Every tool has to succeed, not only the last one.
    let (mut out, mut ok) = (String::new(), !tools.is_empty());
    for (exe, args) in tools {
        let args: Vec<String> = args.iter().map(|a| crate::winscripts::tool_arg(a, &drive)).collect();
        match super::sys_command(exe).args(&args).stdin(std::process::Stdio::null()).output() {
            Ok(o) => {
                out.push_str(&crate::winscripts::decode_tool_output(&o.stdout));
                out.push('\n');
                out.push_str(&crate::winscripts::decode_tool_output(&o.stderr));
                out.push('\n');
                ok &= o.status.success();
            }
            Err(e) => {
                out.push_str(&format!("{exe}: {e}\n"));
                ok = false;
            }
        }
    }
    from_ps(label, (out, String::new(), ok))
}

/// Flush DNS, reset Winsock, reset TCP/IP. On many PCs `netsh int ip reset`
/// ends with "Access is denied" for one protected setting and a failure code
/// while everything else was reset; that is reported as what it is, not as a
/// failed repair.
fn net_reset(label: &str) -> Response {
    let run = |exe: &str, args: &[&str]| match super::sys_command(exe).args(args).stdin(std::process::Stdio::null()).output() {
        Ok(o) => (
            o.status.success(),
            crate::winscripts::decode_tool_output(&o.stdout) + "\n" + &crate::winscripts::decode_tool_output(&o.stderr),
        ),
        Err(e) => (false, format!("{exe}: {e}")),
    };
    let (dns, dns_out) = run("ipconfig.exe", &["/flushdns"]);
    let (winsock, winsock_out) = run("netsh.exe", &["winsock", "reset"]);
    let (ip, ip_out) = run("netsh.exe", &["int", "ip", "reset"]);
    let out = tail(&format!("{dns_out}\n{winsock_out}\n{ip_out}"), 40);
    if !winsock {
        return Response::err(format!("{label} failed: {}", tail(&winsock_out, 10)));
    }
    let (steps, failed) = net_reset_counts(&ip_out);
    let msg = if ip && dns {
        format!("{label}: done. Restart the PC to finish.")
    } else if steps > failed && failed > 0 {
        format!(
            "{label}: done, except {failed} of {steps} settings that Windows refused to reset. That happens on many PCs and is harmless. Restart the PC to finish."
        )
    } else {
        format!(
            "{label}: Winsock was reset, but Windows reported a problem with the TCP/IP reset (see the output). Restart the PC and try again if the connection is still wrong."
        )
    };
    Response::ok(msg, json!({ "output": out, "partial": !(ip && dns) }))
}

/// (steps, failed steps) of a `netsh int ip reset` report. Each step is one
/// line that ends in the result; a failed one is followed by the reason.
/// The count works in any display language: a step line ends with `!` or
/// `.` after a comma-separated result, and the failed ones do not end in `!`.
pub fn net_reset_counts(out: &str) -> (usize, usize) {
    let steps: Vec<&str> = out.lines().map(str::trim).filter(|l| l.contains(", ") || l.contains(",\u{a0}")).collect();
    let failed = steps.iter().filter(|l| !l.ends_with('!')).count();
    (steps.len(), failed)
}

fn pack(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "internet" => ("NetworkDiagnosticsWeb", "ms-settings:troubleshoot"),
        "adapter" => ("NetworkDiagnosticsNetworkAdapter", "ms-settings:network-status"),
        "audio" => ("AudioPlaybackDiagnostic", "ms-settings:troubleshoot"),
        "recording" => ("AudioRecordingDiagnostic", "ms-settings:troubleshoot"),
        "bluetooth" => ("BluetoothDiagnostic", "ms-settings:bluetooth"),
        "update" => ("WindowsUpdateDiagnostic", "ms-settings:troubleshoot"),
        "printer" => ("PrinterDiagnostic", "ms-settings:printers"),
        "power" => ("PowerDiagnostic", "ms-settings:powersleep"),
        "search" => ("SearchDiagnostic", "ms-settings:cortana-windowssearch"),
        "device" => ("DeviceDiagnostic", "ms-settings:troubleshoot"),
        "keyboard" => ("KeyboardDiagnostic", "ms-settings:typing"),
        _ => return None,
    })
}

fn from_ps(label: &str, (out, err, ok): (String, String, bool)) -> Response {
    if ok {
        Response::ok(format!("{label}: done"), json!({ "output": tail(&out, 40) }))
    } else {
        let e = if err.trim().is_empty() { tail(&out, 20) } else { tail(&err, 20) };
        Response::err(format!("{label} failed: {e}"))
    }
}

/// A legacy `{ok, msg|error, …}` value as a protocol response.
/// A booster write: success only for what Defender kept (read back).
fn booster(v: Value) -> Response {
    let n = v["applied"].as_array().map_or(0, Vec::len);
    if v["ok"].as_bool().unwrap_or(false) {
        Response::ok(format!("Defender kept {n} setting(s)"), v)
    } else {
        Response::err(v["error"].as_str().filter(|s| !s.is_empty()).unwrap_or("Windows refused the change").to_string())
    }
}

pub fn from_legacy(v: Value) -> Response {
    if v["ok"].as_bool().unwrap_or(false) {
        let msg = v["msg"].as_str().unwrap_or("Done").to_string();
        Response::ok(msg, v)
    } else {
        Response::err(v["error"].as_str().filter(|s| !s.is_empty()).unwrap_or("failed").to_string())
    }
}

fn open_uri(uri: &str) -> Result<(), String> {
    // explorer.exe from the Windows directory hands a URI to its registered handler.
    super::clean_command(format!("{}\\explorer.exe", super::windows_dir())).arg(uri).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// winget's exit code when nothing installed matches the id
/// (APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND).
const WINGET_NOT_FOUND: i32 = 0x8A15_0014_u32 as i32;

/// Uninstall one program by its exact winget id, with its own uninstaller.
fn winget_uninstall(name: &str, pkg: &str) -> Response {
    let exe = match super::apps::winget_exe() {
        Ok(e) => e,
        Err(e) => return Response::err(e),
    };
    // `--source winget` keeps the Microsoft Store agreement prompt out of it
    // (Microsoft Learn, winget uninstall).
    let args = ["uninstall", "--id", pkg, "-e", "--silent", "--source", "winget", "--accept-source-agreements", "--disable-interactivity"];
    match super::clean_command(exe).args(args).output() {
        Ok(o) if o.status.success() => Response::ok(format!("Removed {name}"), Value::Null),
        Ok(o) if o.status.code() == Some(WINGET_NOT_FOUND) => Response::ok(format!("{name} is not installed"), Value::Null),
        Ok(o) => {
            let (so, se) = (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string());
            Response::err(format!("Couldn't remove {name}: {}", tail(if se.trim().is_empty() { &so } else { &se }, 10)))
        }
        Err(e) => Response::err(format!("couldn't start winget: {e}")),
    }
}

fn winget(label: &str, args: &[&str]) -> Response {
    let exe = match super::apps::winget_exe() {
        Ok(e) => e,
        Err(e) => return Response::err(e),
    };
    let out = super::clean_command(exe).args(args).output();
    match out {
        Ok(o) => {
            let (so, se) = (String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string());
            let already = so.contains("already installed") || se.contains("already installed") || so.contains("No available upgrade found");
            if already {
                Response::ok(format!("{label} is already installed"), Value::Null)
            } else if o.status.success() {
                Response::ok(format!("{label} installed successfully"), Value::Null)
            } else {
                Response::err(format!("{label} install failed: {}", tail(if se.trim().is_empty() { &so } else { &se }, 10)))
            }
        }
        Err(e) => Response::err(format!("couldn't start winget: {e}")),
    }
}

pub fn run(p: &Platform, s: &ActionSpec, arg: Option<&str>) -> Response {
    let label = s.label;
    if s.admin && !super::is_elevated() {
        return Response::err(format!("{label} needs administrator rights"));
    }
    match crate::winscripts::action(s.id) {
        Some(WinAction::Ps(sc)) => {
            let (temp, local) = user_vars();
            return from_ps(label, ps_env(sc, &[("GL_USER_TEMP", &temp), ("GL_USER_LOCALAPPDATA", &local)]));
        }
        Some(WinAction::Tools(tools)) => return run_tools(label, tools),
        None => {}
    }
    match (s.id, arg) {
        ("win.policy-guard.audit", _) => from_legacy(super::compat::block_on(super::policy_guard::policy_guard_arm(false))),
        ("win.policy-guard.enforce", _) => from_legacy(super::compat::block_on(super::policy_guard::policy_guard_arm(true))),
        ("win.policy-guard.disarm", _) => from_legacy(super::compat::block_on(super::policy_guard::policy_guard_disarm())),
        ("win.latency.qos-on", Some(m)) => match m.parse::<u32>() {
            Ok(m) => crate::latency::detect::qos_on(m),
            Err(_) => Response::err("upload speed must be whole Mbit/s"),
        },
        ("win.latency.qos-off", _) => match crate::latency::detect::remove_qos_policies() {
            Ok(()) => Response::ok("GridLock upload throttles removed", Value::Null),
            Err(e) => Response::err(e),
        },
        ("win.defender.booster-on", Some(id)) => booster(super::defense::defender_booster_set(id.into(), true)),
        ("win.defender.booster-off", Some(id)) => booster(super::defense::defender_booster_set(id.into(), false)),
        ("win.defender.boosters-recommended", _) => booster(super::defense::defender_boosters_recommended()),
        ("win.open-page", Some(page)) => match super::defense::open_windows_page(page.into())["ok"].as_bool() {
            Some(true) => Response::ok("Opened", Value::Null),
            _ => Response::err("couldn't open that Windows page"),
        },
        ("win.mb.open", _) => from_legacy(super::malwarebytes::mb_launch_scan()),
        ("win.act.restore-point", _) => {
            let (o, e, _) = ps(RESTORE_POINT_PS);
            interpret_restore_point(&o, &e)
        }
        ("win.act.open-system-restore", _) => match super::sys_command("rstrui.exe").spawn() {
            Ok(_) => Response::ok("System Restore opened", Value::Null),
            Err(e) => Response::err(format!("couldn't open System Restore: {e}")),
        },
        ("win.act.winget-install", Some(id)) => {
            let name = crate::actions::CURATED_ARGS.iter().find(|(a, v, _)| *a == s.id && *v == id).map(|t| t.2).unwrap_or(id);
            winget(name, &["install", "--id", id, "-e", "--silent", "--accept-source-agreements", "--accept-package-agreements"])
        }
        ("win.debloat.install", Some(id)) => {
            let Some((_, pkg, name, _, _)) = crate::debloat::WIN_CATALOG.iter().find(|(k, ..)| *k == id) else {
                return Response::err("App not in the curated catalog");
            };
            match crate::debloat::parse_source(pkg) {
                Some(crate::debloat::Source::Winget(w)) => winget(
                    name,
                    &[
                        "install",
                        "--id",
                        w,
                        "-e",
                        "--silent",
                        "--source",
                        "winget",
                        "--accept-source-agreements",
                        "--accept-package-agreements",
                    ],
                ),
                Some(crate::debloat::Source::Store(st)) => winget(
                    name,
                    &["install", "--id", st, "-e", "--source", "msstore", "--accept-source-agreements", "--accept-package-agreements"],
                ),
                Some(crate::debloat::Source::Steam(app)) => match open_uri(&format!("steam://install/{app}")) {
                    Ok(()) => Response::ok(format!("Opened Steam to install {name} — confirm in Steam"), Value::Null),
                    Err(_) => Response::err("Couldn't open Steam. Install Steam first."),
                },
                // GitHub releases: GridLock opens the release page instead of
                // downloading and running an installer itself (see STATUS.md).
                Some(crate::debloat::Source::GitHub(owner, repo)) => {
                    match open_uri(&format!("https://github.com/{owner}/{repo}/releases/latest")) {
                        Ok(()) => Response::ok(format!("Opened {name}'s download page"), Value::Null),
                        Err(e) => Response::err(e),
                    }
                }
                Some(crate::debloat::Source::Page(url)) => match open_uri(url) {
                    Ok(()) => Response::ok(format!("Opened {name}'s download page"), Value::Null),
                    Err(e) => Response::err(e),
                },
                None => Response::err("Invalid package id in catalog"),
            }
        }
        ("win.debloat.winget-remove", Some(key)) => match crate::debloat::winget_package(key) {
            Some((pkg, name)) => winget_uninstall(name, pkg),
            None => Response::err("That program is not one GridLock removes"),
        },
        ("win.debloat.remove", Some(appx)) => {
            let (_, err, ok) = ps_env("Get-AppxPackage -Name $env:GL_ARG | Remove-AppxPackage -ErrorAction Stop", &[("GL_ARG", appx)]);
            if ok {
                let name = crate::debloat::WIN_REMOVABLE.iter().find(|(a, ..)| *a == appx).map(|t| t.1).unwrap_or(appx);
                Response::ok(format!("Removed {name}"), Value::Null)
            } else if err.is_empty() {
                Response::err("Removal failed (the app may be provisioned system-wide or in use)")
            } else {
                Response::err(err)
            }
        }
        ("win.debloat.auto", _) => {
            let list = match crate::debloat::removable(p) {
                Ok(l) => l,
                Err(e) => return Response::err(e),
            };
            let (mut ok, mut failed) = (Vec::new(), Vec::new());
            for r in crate::debloat::auto_targets(&list) {
                if let Err(e) = crate::debloat::removal_allowed(p, "win.debloat.remove", &r.id) {
                    failed.push(format!("{}: {e}", r.name));
                    continue;
                }
                let (_, err, done) =
                    ps_env("Get-AppxPackage -Name $env:GL_ARG | Remove-AppxPackage -ErrorAction Stop", &[("GL_ARG", &r.id)]);
                if done { ok.push(r.name.clone()) } else { failed.push(format!("{}: {}", r.name, err.lines().next().unwrap_or("failed"))) }
            }
            if failed.is_empty() {
                Response::ok(format!("Auto-Delete finished — {} bloatware app(s) removed", ok.len()), json!({ "removed": ok }))
            } else {
                Response::err(format!("Removed {}, failed: {}", ok.len(), failed.join("; ")))
            }
        }
        ("win.drivers.install", Some(id)) => {
            let v = super::drivers::drv_wu_install(vec![id.to_string()]);
            // "ok" with nothing installed: the update is not on offer (any more).
            let installed = v["results"].as_array().is_some_and(|r| !r.is_empty());
            if v["ok"].as_bool().unwrap_or(false) && !installed {
                return Response::err(
                    "Windows Update does not offer that driver update (any more). Search again and pick one from the new list.",
                );
            }
            from_legacy(v)
        }
        ("win.repair.net-reset", _) => net_reset(label),
        ("win.nvidia.driver-install", _) => crate::nvdriver::install_windows(p),
        ("win.pack", Some(id)) => {
            let Some((msdt_id, fallback)) = pack(id) else { return Response::err("Unknown troubleshooter") };
            let msdt = format!("{}\\msdt.exe", super::system_dir());
            if std::path::Path::new(&msdt).exists() && super::sys_command("msdt.exe").args(["/id", msdt_id]).spawn().is_ok() {
                return Response::ok(format!("Launched the {msdt_id} troubleshooter"), json!({ "via": "msdt" }));
            }
            match open_uri(fallback) {
                Ok(()) => {
                    Response::ok("Opened Windows Settings troubleshooters (msdt retired on this build)", json!({ "via": "settings" }))
                }
                Err(e) => Response::err(e),
            }
        }
        ("win.repair.driver-scan", _) => {
            let _ = super::sys_command("pnputil.exe").arg("/scan-devices").output();
            let (out, err, ok) = ps("Get-PnpDevice -ErrorAction SilentlyContinue | \
                 Where-Object { $_.Status -eq 'Error' -or $_.Status -eq 'Degraded' } | \
                 ForEach-Object { \"$($_.Status)`t$($_.Class)`t$($_.FriendlyName)\" }");
            if !ok {
                return Response::err(err);
            }
            let devices: Vec<Value> = out
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| {
                    let mut parts = l.splitn(3, '\t');
                    json!({ "status": parts.next().unwrap_or("").trim(), "class": parts.next().unwrap_or("").trim(), "name": parts.next().unwrap_or("").trim() })
                })
                .collect();
            let n = devices.len();
            Response::ok(
                if n == 0 {
                    "Devices rescanned — no device is flagged as broken".to_string()
                } else {
                    format!("Devices rescanned — {n} device(s) need attention")
                },
                json!({ "problem_devices": devices }),
            )
        }
        ("win.repair.memory-test", _) => from_legacy(super::diagnose::diag_memory_test()),
        ("win.defender.quick-scan" | "win.defender.full-scan", _) => {
            let full = s.id.ends_with("full-scan");
            let cmd = format!(
                "$start = (Get-Date).AddSeconds(-5); \
                 Start-MpScan -ScanType {} -ErrorAction Stop; \
                 $t = Get-MpThreatDetection -ErrorAction SilentlyContinue | \
                      Where-Object {{ $_.InitialDetectionTime -ge $start }} | \
                      Sort-Object InitialDetectionTime -Descending; \
                 ($t | Select-Object -First 10 -ExpandProperty ThreatID | \
                      ForEach-Object {{ (Get-MpThreat -ThreatID $_).ThreatName }}) -join '|'",
                if full { "FullScan" } else { "QuickScan" }
            );
            let (out, err, ok) = ps(&cmd);
            if !ok {
                return Response::err(if err.contains("already in progress") {
                    "A Defender scan is already running — wait for it to finish."
                } else {
                    "Scan could not start (admin rights / Defender required)."
                });
            }
            let threats: Vec<&str> = out.trim().split('|').filter(|t| !t.is_empty()).collect();
            Response::ok(
                if threats.is_empty() {
                    "Scan complete — no threats found".to_string()
                } else {
                    format!("Scan complete — {} threat(s) found", threats.len())
                },
                json!({ "threats": threats }),
            )
        }
        ("win.amd.vcache-start", _) => from_legacy(super::compat::block_on(super::amd::amd_vcache_start_service())),
        (other, _) => Response::err(format!("{other} has no Windows implementation")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tcp_ip_reset_with_one_refused_setting_is_counted_not_failed() {
        // What `netsh int ip reset` printed on Windows Server 2025 (build 26100).
        let out = "Resetting Compartment Forwarding, OK!\nResetting Compartment, OK!\nResetting Control Protocol, OK!\nResetting Echo Sequence Request, OK!\nResetting Global, OK!\nResetting Interface, OK!\nResetting Anycast Address, OK!\nResetting , failed.\nAccess is denied.\n\nResetting , OK!\nResetting , OK!\nRestart the computer to complete this action.\n";
        assert_eq!(super::net_reset_counts(out), (10, 1));
        assert_eq!(super::net_reset_counts(""), (0, 0));
    }
}
