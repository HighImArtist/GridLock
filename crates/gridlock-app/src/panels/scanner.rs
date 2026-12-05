//! VirusTotal key and protections (Security Center) and the EXE Interceptor
//! page: real-time interceptor, manual file scan, quarantine, Policy Guard and
//! Malwarebytes (Windows) or ClamAV (Linux), URL scanner, interceptor events.
//! Same cards and order as the legacy `ExeInterceptor.tsx`.

use super::*;
use crate::app::{Action, GridLockApp};
use gridlock_platform::scan::{self, interceptor, quarantine, vt};

// ── Security Center part ─────────────────────────────────────

pub fn protections(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let vt_state = app.want("vt.key", acts).cloned();
    let armed = app.want("interceptor", acts).map(|v| v["running"].as_bool().unwrap_or(false));
    ui.add_space(10.0);
    let ks = app.scan.as_ref().map(|s| s.vpn.killswitch.clone());
    section(
        ui,
        "GridLock protections",
        |_| {},
        |ui| {
            let ks_desc = match &ks {
            Some(Some(t)) => format!("Blocks all internet traffic that is not going through your VPN, so nothing leaks if the VPN drops. Armed for {t}."),
            _ => "Blocks all internet traffic that is not going through your VPN, so nothing leaks if the VPN drops. Arm it in VPN Manager.".into(),
        };
            row(ui, "VPN kill switch", &ks_desc, |ui| {
                if ghost_button(ui, "Open", true).clicked() {
                    acts.push(Action::Nav(Panel::Vpn));
                }
                match &ks {
                    Some(Some(_)) => tag(ui, "armed", GREEN),
                    _ => tag(ui, "off", TEXT3),
                };
            });
            row(
                ui,
                "EXE / download interceptor",
                "Checks every new download that can run code and locks or quarantines what's dangerous. Switch it on in EXE Interceptor.",
                |ui| {
                    if ghost_button(ui, "Open", true).clicked() {
                        acts.push(Action::Nav(Panel::Exe));
                    }
                    match armed {
                        Some(true) => tag(ui, "armed", GREEN),
                        _ => tag(ui, "off", TEXT3),
                    };
                },
            );
            vt_row(app, ui, vt_state.as_ref(), busy, acts);
            row(
                ui,
                "Pinned, SHA256-verified updates",
                "Not built. GridLock has no auto-updater; updates are manual rebuilds from source, so nothing is downloaded or run on its behalf.",
                |ui| {
                    tag(ui, "not built", TEXT3);
                },
            );
        },
    );
    ui.add_space(10.0);
    section(
        ui,
        "Audit log",
        |ui| {
            if !app.events.is_empty() {
                ui.label(RichText::new(format!("{} of {}", app.events.len().min(50), app.events.len())).color(TEXT3).size(12.0));
            }
        },
        |ui| {
            if app.events.is_empty() {
                empty(ui, "No events yet.");
            }
            event_rows(ui, app.events.iter().rev().take(50));
        },
    );
}

fn vt_row(app: &GridLockApp, ui: &mut Ui, state: Option<&Value>, busy: bool, acts: &mut Vec<Action>) {
    let has_key = state.is_some_and(|v| v["has_key"].as_bool().unwrap_or(false));
    let store = state.map(|v| s(&v["store"])).unwrap_or_default();
    let err = state.map(|v| s(&v["error"])).unwrap_or_default();
    let desc = if has_key {
        format!("Key stored in {store}; file and URL reputation is on. The key never leaves your PC except to VirusTotal itself.")
    } else if !err.is_empty() {
        format!("Can't read the key store: {err}")
    } else {
        format!(
            "Add a free VirusTotal API key (virustotal.com, profile, API key) for file and URL reputation. Stored in {store}, never in a file or the app."
        )
    };
    row(ui, "VirusTotal (bring your own key)", &desc, |ui| {
        tag(ui, if has_key { "active" } else { "no key" }, if has_key { GREEN } else { TEXT3 });
        if has_key {
            if ghost_button(ui, "Remove", !busy).clicked() {
                acts.push(Action::Job("removing the VirusTotal key".into(), None, Box::new(vt::clear_key)));
            }
            return;
        }
        let cur = app.draft("vt.input").unwrap_or("").to_string();
        let ok = vt::valid_key(cur.trim());
        if ghost_button(ui, "Save", !busy && ok).clicked() {
            let key = cur.trim().to_string();
            acts.push(set_draft("vt.input", String::new()));
            acts.push(Action::Job("saving the VirusTotal key".into(), None, Box::new(move |p| vt::set_key(p, &key))));
        }
        let mut text = cur.clone();
        ui.add(egui::TextEdit::singleline(&mut text).password(true).hint_text("API key (64 hex characters)").desired_width(220.0));
        if text != cur {
            acts.push(set_draft("vt.input", text));
        }
    });
}

fn event_rows<'a>(ui: &mut Ui, events: impl Iterator<Item = &'a (std::time::SystemTime, String, bool)>) {
    for (i, (t, msg, ok)) in events.enumerate() {
        let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        audit_row(ui, i > 0, &fmt_time(secs), if *ok { "ok" } else { "failed" }, if *ok { GREEN } else { RED }, msg);
    }
}

// ── EXE Interceptor page ─────────────────────────────────────

pub fn interceptor(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "EXE Interceptor",
        if cfg!(windows) {
            "Checks every new download that can run code — with Microsoft Defender, the file's origin, its signature and disguise checks — and quarantines what's dangerous."
        } else {
            "Checks every new download that can run code — with ClamAV, the file's origin, the publisher's checksum and disguise checks — and quarantines what's dangerous."
        },
    );
    app.banners(ui);
    // A file dropped on the window is scanned right away.
    if let Some(path) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| p.is_absolute())) {
        let path = path.display().to_string();
        acts.push(set_draft("scan.path", path.clone()));
        acts.push(scan_action(path, None));
    }
    // So is a file chosen with Browse and scan.
    if let Some(path) = take_pick(app, "scan") {
        acts.push(set_draft("scan.path", path.clone()));
        acts.push(scan_action(path, None));
    }
    let busy = app.busy.is_some();
    let (mut left, mut right) = (Vec::new(), Vec::new());
    {
        let app: &GridLockApp = app;
        grid2(ui, |ui| realtime_card(app, ui, busy, &mut left), |ui| manual_card(app, ui, busy, &mut right));
    }
    acts.extend(left);
    acts.extend(right);
    ui.add_space(12.0);
    quarantine_card(app, ui, busy, acts);
    ui.add_space(10.0);
    #[cfg(windows)]
    {
        policy_guard_card(app, ui, busy, acts);
        ui.add_space(10.0);
    }
    virus_card(app, ui, busy, acts);
    ui.add_space(10.0);
    url_card(app, ui, acts);
    ui.add_space(10.0);
    section(
        ui,
        "Interceptor events",
        |_| {},
        |ui| {
            let evs: Vec<_> = app
                .events
                .iter()
                .rev()
                .filter(|e| ["INTERCEPT", "FILE SCAN", "QUARANTINE", "quarantine"].iter().any(|k| e.1.contains(k)))
                .take(30)
                .collect();
            if evs.is_empty() {
                empty(ui, "No intercepts yet. Arm the interceptor, then download a program, script or archive into Downloads or Desktop.");
            }
            event_rows(ui, evs.into_iter());
            for v in app.intercepts.iter().take(3) {
                ui.add_space(6.0);
                if let Ok(v) = serde_json::to_value(v) {
                    verdict_view(ui, &v, true);
                }
            }
        },
    );
}

fn realtime_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let Some(st) = app.want("interceptor", acts).cloned() else {
        section(ui, "Real-time interceptor", |_| {}, |ui| loading(ui, "Reading the interceptor"));
        return;
    };
    let running = st["running"].as_bool().unwrap_or(false);
    let cfg: interceptor::Config = serde_json::from_value(st["config"].clone()).unwrap_or_default();
    let dirs = list(&st["dirs"]).iter().map(s).collect::<Vec<_>>().join(" and ");
    let mut hdr = Vec::new();
    section(
        ui,
        "Real-time interceptor",
        |ui| {
            if switch(ui, running, !busy, "Real-time interceptor").clicked() {
                hdr.push(Action::Interceptor(!running));
            }
            tag(ui, if running { "armed" } else { "off" }, if running { GREEN } else { TEXT3 });
        },
        |ui| {
            let what = if cfg!(windows) {
                "Each file is locked while it's checked: Microsoft Defender scans it (inside archives too), scripts go through the Windows script scanner (AMSI), and GridLock checks where it was downloaded from, its signature and publisher, disguised names like photo.jpg.exe, packers, password-protected archives and VirusTotal reputation."
            } else {
                "Each file is checked once it has finished downloading: ClamAV scans it when installed, and GridLock checks where it was downloaded from, the publisher's checksum (a SHA256SUMS or .sha256 file next to it), disguised names like photo.jpg.AppImage, Windows programs and scripts, password-protected archives and VirusTotal reputation."
            };
            ui.label(
                RichText::new(format!(
                    "Watches {} (including folders you extract into Downloads) for programs, installers, scripts, shortcuts, disk images and archives. {what}",
                    if dirs.is_empty() { "Downloads and Desktop".to_string() } else { dirs }
                ))
                .size(12.0)
                .color(TEXT2),
            );
            ui.add_space(6.0);
            let set = |c: interceptor::Config| {
                Action::Job("saving interceptor settings".into(), None, Box::new(move |p| interceptor::set_config(p, c)))
            };
            row(
                ui,
                "Quarantine malicious files automatically",
                "When the antivirus engine or VirusTotal says it's malware. Recommended.",
                |ui| {
                    if switch(ui, cfg.quarantine_malicious, !busy, "Quarantine malicious files automatically").clicked() {
                        acts.push(set(interceptor::Config { quarantine_malicious: !cfg.quarantine_malicious, ..cfg }));
                    }
                },
            );
            row(
                ui,
                "Strict mode: quarantine suspicious files too",
                "Also removes unsigned programs from the internet that nobody vouches for. Safest for friends and family; restore anything you trust from the quarantine below.",
                |ui| {
                    if switch(ui, cfg.quarantine_suspicious, !busy, "Strict mode").clicked() {
                        acts.push(set(interceptor::Config { quarantine_suspicious: !cfg.quarantine_suspicious, ..cfg }));
                    }
                },
            );
            ui.label(
                RichText::new("No scanner catches everything. A suspicious verdict means \"don't open this unless you trust exactly where it came from\".")
                    .color(TEXT3)
                    .size(12.0),
            );
        },
    );
    acts.extend(hdr);
}

/// The legacy picker's filter: what can run code, then everything.
const SCAN_FILTERS: PickFilters = if cfg!(windows) {
    &[
        (
            "Programs, installers, scripts & archives",
            &["exe", "msi", "msix", "dll", "scr", "bat", "cmd", "ps1", "vbs", "js", "hta", "lnk", "jar", "zip", "rar", "7z", "iso"],
        ),
        ("All files", &["*"]),
    ]
} else {
    // Linux runs files by permission, not by extension: show everything.
    &[]
};

fn scan_action(path: String, sum: Option<String>) -> Action {
    Action::Load(
        "result:scan.file".into(),
        Box::new(move |p| {
            let v = scan::scan_file(p, &path, sum.as_deref());
            gridlock_platform::scan::interceptor::note_scan(&v);
            v
        }),
    )
}

fn manual_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let scanning = app.loading("result:scan.file");
    let recent = app.want("scan.recent", acts).cloned();
    let path = app.draft("scan.path").unwrap_or("").to_string();
    let sum = app.draft("scan.sum").unwrap_or("").to_string();
    section(
        ui,
        "Manual file scan",
        |_| {},
        |ui| {
            ui.label(
            RichText::new(if cfg!(windows) {
                "Runs the same checks as the interceptor on any file: Defender engine (archives included), script scan, download origin, signature and publisher, disguise and structure checks, and VirusTotal reputation. Drop a file on the window, type its path, or pick a recent download."
            } else {
                "Runs the same checks as the interceptor on any file: ClamAV, download origin, the publisher's checksum, disguise and structure checks, and VirusTotal reputation. Drop a file on the window, type its path, or pick a recent download."
            })
            .size(12.0)
            .color(TEXT2),
        );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let mut p = path.clone();
                input(ui, &mut p, "Full path of the file", 260.0);
                if p != path {
                    acts.push(set_draft("scan.path", p));
                }
                let mut c = sum.clone();
                input(ui, &mut c, "Publisher's SHA-256 (optional)", 200.0);
                if c != sum {
                    acts.push(set_draft("scan.sum", c));
                }
                if ink_button(ui, if scanning { "Scanning…" } else { "Scan" }, !scanning && !path.trim().is_empty()).clicked() {
                    acts.push(scan_action(path.clone(), Some(sum.clone()).filter(|s| !s.trim().is_empty())));
                }
                let choosing = picking(app, "scan");
                if button(ui, Btn::Ghost, Some(crate::icons::FOLDER_OPEN), "Browse and scan…", !scanning && !choosing).clicked() {
                    acts.push(pick_file("scan", "Choose a file to scan", SCAN_FILTERS));
                }
            });
            if let Some(r) = &recent {
                let items = list(&r["items"]);
                if !items.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Recent downloads").font(medium(11.0)).color(TEXT3));
                    for it in items.iter().take(6) {
                        row(ui, &s(&it["name"]), &format!("{} · {}", fmt_bytes(it["size"].as_u64().unwrap_or(0)), s(&it["path"])), |ui| {
                            if ghost_button(ui, "Scan", !scanning).clicked() {
                                acts.push(set_draft("scan.path", s(&it["path"])));
                                acts.push(scan_action(s(&it["path"]), None));
                            }
                        });
                    }
                }
            }
            if scanning {
                loading(ui, "Scanning");
            } else if let Some(v) = app.data.get("result:scan.file") {
                ui.add_space(8.0);
                if !v["ok"].as_bool().unwrap_or(false) {
                    callout(ui, RED, &format!("Scan failed: {}", s(&v["error"])));
                } else {
                    let level = s(&v["level"]);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(s(&v["name"])).strong().color(TEXT));
                        if level != "clean" {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if danger_button(ui, "Quarantine", !busy).clicked() {
                                    let (path, level) = (s(&v["path"]), level.clone());
                                    let reason: String = list(&v["reasons"])
                                        .iter()
                                        .filter(|r| matches!(r["tone"].as_str(), Some("bad" | "warn")))
                                        .map(|r| s(&r["text"]))
                                        .take(3)
                                        .collect::<Vec<_>>()
                                        .join(" · ");
                                    acts.push(Action::Job(
                                        "quarantining".into(),
                                        None,
                                        Box::new(move |p| quarantine::quarantine_file(p, &path, &level, &reason)),
                                    ));
                                }
                            });
                        }
                    });
                    verdict_view(ui, v, false);
                }
            }
        },
    );
}

pub fn level_color(level: &str) -> Color32 {
    match level {
        "clean" => GREEN,
        "caution" => ORANGE,
        _ => RED,
    }
}

fn engine_text(e: &Value) -> String {
    match e["state"].as_str() {
        Some("clean") => "no threats".into(),
        Some("detected") => format!("DETECTED — {}", list(&e["threats"]).iter().map(s).collect::<Vec<_>>().join(", ")),
        Some("unavailable") => format!("unavailable ({})", s(&e["error"])),
        _ => "not applicable to this file".into(),
    }
}

/// One verdict: level + headline, the reasons worst first, then the facts.
pub fn verdict_view(ui: &mut Ui, v: &Value, compact: bool) {
    let level = s(&v["level"]);
    ui.horizontal_wrapped(|ui| {
        tag(ui, &level, level_color(&level));
        ui.label(RichText::new(s(&v["headline"])).strong().color(TEXT));
        if compact {
            ui.label(RichText::new(s(&v["name"])).size(12.0).color(TEXT3));
        }
    });
    for r in list(&v["reasons"]) {
        let tone = match r["tone"].as_str() {
            Some("bad") => RED,
            Some("warn") => ORANGE,
            Some("good") => GREEN,
            _ => TEXT3,
        };
        ui.horizontal_wrapped(|ui| {
            dot(ui, tone);
            ui.label(RichText::new(s(&r["text"])).size(12.0).color(TEXT2));
        });
    }
    if compact {
        return;
    }
    ui.add_space(6.0);
    let vt = match v["vt_status"].as_str() {
        Some("found") => format!("{}/{} engines flagged", v["vt_malicious"], v["vt_total"]),
        Some("unknown") => "never seen".into(),
        Some("rate_limited") => "skipped (4/min limit)".into(),
        _ => "off (add a key in Security Center)".into(),
    };
    let zones = ["this computer", "local network", "trusted site", "internet", "restricted site"];
    let origin = match &v["motw"] {
        Value::Object(m) => {
            let zone = m.get("zone").and_then(Value::as_u64).and_then(|z| zones.get(z as usize)).copied().unwrap_or("unknown");
            let url = m.get("host_url").or(m.get("referrer_url")).map(s).filter(|u| !u.is_empty());
            format!("{zone}{}", url.map(|u| format!(" · {u}")).unwrap_or_default())
        }
        _ if v["internet"].as_bool().unwrap_or(false) => "new download (no web mark yet)".into(),
        _ => "no download mark".into(),
    };
    kv(ui, "File", &s(&v["path"]));
    kv(ui, "Size", &format!("{:.2} MB", v["size"].as_f64().unwrap_or(0.0) / 1_048_576.0));
    kv(ui, &s(&v["engine_name"]), &engine_text(&v["defender"]));
    if v["amsi"]["state"].as_str() != Some("skipped") {
        kv(ui, "Script scan", &engine_text(&v["amsi"]));
    }
    let sig = if v["signed"].as_bool().unwrap_or(false) {
        format!("valid · {}", Some(s(&v["signer"])).filter(|x| !x.is_empty()).unwrap_or_else(|| "publisher".into()))
    } else {
        s(&v["signature"])
    };
    kv(ui, "Signature", &sig);
    let sum = match v["checksum"]["state"].as_str() {
        Some("match") => format!("matches ({})", s(&v["checksum"]["source"])),
        Some("mismatch") => format!("DOES NOT MATCH ({})", s(&v["checksum"]["source"])),
        _ => "none found (paste one to verify)".into(),
    };
    kv(ui, "Publisher checksum", &sum);
    kv(ui, "Origin", &origin);
    kv(ui, "VirusTotal", &vt);
    if let Value::Object(pe) = &v["pe"] {
        let mut parts = vec![if pe.get("dll").and_then(Value::as_bool).unwrap_or(false) { "DLL".to_string() } else { "EXE".into() }];
        if pe.get("dotnet").and_then(Value::as_bool).unwrap_or(false) {
            parts.push(".NET".into());
        }
        if let Some(pk) = pe.get("packer").and_then(Value::as_str) {
            parts.push(format!("packed: {pk}"));
        }
        kv(ui, "Program", &parts.join(" · "));
    }
    if let Value::Object(a) = &v["archive"] {
        let n = |k: &str| a.get(k).and_then(Value::as_u64).unwrap_or(0);
        let enc = if n("encrypted") > 0 { format!(" · {} password-protected", n("encrypted")) } else { String::new() };
        kv(ui, "Archive", &format!("{} files · {} can run code{enc}", n("entries"), n("runnable")));
    }
    kv(ui, "Entropy", &format!("{}", v["entropy"].as_f64().unwrap_or(0.0)));
    kv(ui, "SHA256", &s(&v["sha256"]));
}

fn quarantine_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let q = app.want("quarantine", acts).cloned();
    let items = q.as_ref().map(|v| list(&v["items"])).unwrap_or_default();
    let confirm = app.draft("q.confirm").unwrap_or("").to_string();
    section(
        ui,
        "Quarantine",
        |ui| {
            ui.label(
                RichText::new(if items.is_empty() {
                    "empty".to_string()
                } else {
                    format!("{} item{}", items.len(), if items.len() == 1 { "" } else { "s" })
                })
                .color(TEXT3)
                .size(12.0),
            );
        },
        |ui| {
            ui.label(
                RichText::new(if cfg!(windows) {
                    "Files GridLock removed are stored scrambled so they can't run. Detections Microsoft Defender removed itself are in Windows Security → Protection history."
                } else {
                    "Files GridLock removed are stored scrambled so they can't run. A restored file comes back without its run permission; set it again only if you trust it."
                })
                .size(12.0).color(TEXT2),
            );
            let Some(q) = &q else {
                loading(ui, "Reading the quarantine");
                return;
            };
            if failed(ui, q) {
                return;
            }
            if items.is_empty() {
                empty(ui, "Nothing in quarantine.");
            }
            for it in &items {
                let id = s(&it["id"]);
                let reason = s(&it["reason"]);
                let desc = format!(
                    "{} · {}{}",
                    fmt_time(it["when"].as_u64().unwrap_or(0)),
                    s(&it["original_path"]),
                    if reason.is_empty() { String::new() } else { format!(" · {reason}") }
                );
                row(ui, &s(&it["name"]), &desc, |ui| {
                    tag(ui, &s(&it["level"]), level_color(&s(&it["level"])));
                    if confirm == id {
                        if danger_button(ui, "Delete for good", !busy).clicked() {
                            let id = id.clone();
                            acts.push(set_draft("q.confirm", String::new()));
                            acts.push(Action::Job("deleting from quarantine".into(), None, Box::new(move |p| quarantine::delete(p, &id))));
                        }
                        if ghost_button(ui, "Keep", true).clicked() {
                            acts.push(set_draft("q.confirm", String::new()));
                        }
                    } else {
                        if ghost_button(ui, "Delete", !busy).clicked() {
                            acts.push(set_draft("q.confirm", id.clone()));
                        }
                        if ghost_button(ui, "Restore", !busy).clicked() {
                            let id = id.clone();
                            acts.push(Action::Job(
                                "restoring from quarantine".into(),
                                None,
                                Box::new(move |p| quarantine::restore(p, &id)),
                            ));
                        }
                    }
                });
            }
        },
    );
}

#[cfg(windows)]
fn policy_guard_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let st = app.want("policy_guard", acts).cloned();
    let mode = st.as_ref().map(|v| s(&v["mode"])).unwrap_or_default();
    section(
        ui,
        "Policy Guard (WDAC)",
        |ui| {
            let (t, c) = match mode.as_str() {
                "enforce" => ("enforcing", RED),
                "audit" => ("audit", ORANGE),
                _ => ("off", TEXT3),
            };
            tag(ui, t, c);
        },
        |ui| {
            ui.label(
                RichText::new(
                    "System-wide signed-code-only execution via Windows App Control. GridLock deploys Microsoft's Signed and Reputable code-integrity policy (SRP is deprecated since Windows 11 22H2). Audit only logs would-be blocks to the CodeIntegrity event log; start there. Enforce blocks unsigned executables and can break legitimate unsigned apps. Rollback is one click (CiTool, no reboot), and the policy is unsigned so an administrator can always delete it from CiPolicies\\Active.",
                )
                .size(12.0).color(TEXT2),
            );
            if let Some(v) = &st
                && !v["ok"].as_bool().unwrap_or(true)
            {
                callout(ui, ORANGE, &s(&v["error"]));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ghost_button(ui, "Arm in audit mode", !busy && mode != "audit").clicked() {
                    acts.push(Action::RunAction("win.policy-guard.audit".into(), None));
                }
                if danger_button(ui, "Enforce", !busy && mode != "enforce").clicked() {
                    acts.push(Action::AskAction("win.policy-guard.enforce".into(), None));
                }
                if ghost_button(ui, "Disarm", !busy && (mode == "audit" || mode == "enforce")).clicked() {
                    acts.push(Action::RunAction("win.policy-guard.disarm".into(), None));
                }
            });
        },
    );
    ui.add_space(10.0);
}

#[cfg(windows)]
fn virus_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let mb = app.want("mb.status", acts).cloned();
    let installed = mb.as_ref().is_some_and(|v| v["installed"].as_bool().unwrap_or(false));
    let det = if installed { app.want("mb.detections", acts).cloned() } else { None };
    section(
        ui,
        "Virus scan and Malwarebytes",
        |ui| {
            let running = mb.as_ref().is_some_and(|v| v["service_running"].as_bool().unwrap_or(false));
            let ver = mb.as_ref().map(|v| s(&v["version"])).filter(|v| !v.is_empty()).map(|v| format!(" · v{v}")).unwrap_or_default();
            match (installed, running) {
                (false, _) => tag(ui, "malwarebytes not found", TEXT3),
                (true, true) => tag(ui, &format!("malwarebytes active{ver}"), GREEN),
                (true, false) => tag(ui, &format!("malwarebytes installed, service stopped{ver}"), ORANGE),
            };
        },
        |ui| {
            ui.label(
                RichText::new(
                    "The quick virus scan runs a signature scan headlessly on the Windows Defender engine; no window opens. Malwarebytes is an optional extra layer: GridLock reads its detection logs and quarantine from disk (read-only), but its consumer engine has no API, so its scans can only be started from the Malwarebytes window.",
                )
                .size(12.0).color(TEXT2),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ink_button(ui, "Quick virus scan", !busy).clicked() {
                    acts.push(Action::RunAction("win.defender.quick-scan".into(), None));
                }
                if ghost_button(ui, "Open Malwarebytes", !busy && installed).clicked() {
                    acts.push(Action::RunAction("win.mb.open".into(), None));
                }
                if ghost_button(ui, "Refresh detections", installed).clicked() {
                    acts.push(Action::Refresh("mb.detections".into()));
                }
            });
            if !installed {
                ui.label(
                    RichText::new("Malwarebytes not detected. Install it from malwarebytes.com to add its detections here.")
                        .size(12.0)
                        .color(TEXT3),
                );
                return;
            }
            let Some(d) = det else {
                loading(ui, "Reading Malwarebytes");
                return;
            };
            if failed(ui, &d) {
                return;
            }
            ui.label(
                RichText::new(format!(
                    "{} item(s) in quarantine · parsed {} recent scan log(s)",
                    d["quarantine_count"].as_u64().unwrap_or(0),
                    d["scans_parsed"].as_u64().unwrap_or(0)
                ))
                .size(12.0)
                .color(TEXT2),
            );
            let dets = list(&d["detections"]);
            if dets.is_empty() {
                ui.label(RichText::new("No detections in recent scan logs.").size(12.0).color(TEXT3));
            }
            for t in dets {
                row(ui, &s(&t["name"]), &format!("{} {}", s(&t["when"]), s(&t["path"])), |_| {});
            }
        },
    );
}

#[cfg(not(windows))]
fn virus_card(app: &GridLockApp, ui: &mut Ui, busy: bool, acts: &mut Vec<Action>) {
    let st = app.want("clamav", acts).cloned();
    let installed = st.as_ref().is_some_and(|v| v["installed"].as_bool().unwrap_or(false));
    let daemon = st.as_ref().is_some_and(|v| v["daemon_running"].as_bool().unwrap_or(false));
    let result = app.data.get("result:linux.clamav.scan-downloads").cloned();
    section(
        ui,
        "Virus scan",
        |ui| {
            match (installed, daemon) {
                (false, _) => tag(ui, "ClamAV not installed", TEXT3),
                (true, true) => tag(ui, "ClamAV · daemon running", GREEN),
                (true, false) => tag(ui, "ClamAV · no daemon", ORANGE),
            };
        },
        |ui| {
            ui.label(
                RichText::new(
                    "Linux has no built-in antivirus. GridLock uses ClamAV when it's installed: the interceptor asks its daemon (clamd), and the scan below checks your whole Downloads folder, report-only. Install it with your package manager (clamav and clamav-daemon); freshclam keeps its signatures current.",
                )
                .size(12.0).color(TEXT2),
            );
            if let Some(age) = st.as_ref().and_then(|v| v["db_age_days"].as_u64()) {
                let c = if age > 7 { ORANGE } else { TEXT3 };
                ui.label(RichText::new(format!("Signatures updated {age} day(s) ago")).color(c).size(12.0));
            }
            ui.add_space(6.0);
            if ink_button(ui, "Scan Downloads", !busy && installed).clicked() {
                acts.push(Action::RunAction("linux.clamav.scan-downloads".into(), None));
            }
            if let Some(r) = result {
                ui.add_space(6.0);
                let threats = list(&r["detail"]["threats"]);
                callout(ui, if r["ok"].as_bool().unwrap_or(false) { GREEN } else { RED }, &s(&r["message"]));
                for t in threats {
                    row(ui, &s(&t["name"]), &s(&t["path"]), |_| {});
                }
            }
        },
    );
}

fn url_card(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let url = app.draft("scan.url").unwrap_or("").to_string();
    let scanning = app.loading("result:scan.url");
    section(
        ui,
        "URL scanner",
        |ui| {
            ui.label(RichText::new("VirusTotal · key set in Security Center").color(TEXT3).size(12.0));
        },
        |ui| {
            ui.horizontal(|ui| {
                let mut u = url.clone();
                let r = ui.add(egui::TextEdit::singleline(&mut u).hint_text("https://example.com").desired_width(360.0));
                if u != url {
                    acts.push(set_draft("scan.url", u));
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ghost_button(ui, if scanning { "Scanning…" } else { "Scan URL" }, !scanning && !url.trim().is_empty()).clicked()
                    || enter)
                    && !scanning
                {
                    let target = url.trim().to_string();
                    acts.push(Action::Load("result:scan.url".into(), Box::new(move |p| vt::scan_url(p, &target))));
                }
            });
            let Some(r) = app.data.get("result:scan.url") else { return };
            if scanning {
                return;
            }
            if !r["ok"].as_bool().unwrap_or(false) || r["status"] != "completed" {
                callout(ui, ORANGE, &Some(s(&r["error"])).filter(|e| !e.is_empty()).unwrap_or_else(|| "Scan unavailable.".into()));
                return;
            }
            let verdict = s(&r["verdict"]).to_lowercase();
            ui.horizontal_wrapped(|ui| {
                tag(
                    ui,
                    &verdict,
                    match verdict.as_str() {
                        "malicious" => RED,
                        "suspicious" => ORANGE,
                        _ => GREEN,
                    },
                );
                ui.label(RichText::new(s(&r["url"])).monospace().color(TEXT2));
            });
            ui.label(
                RichText::new(format!(
                    "malicious {} · suspicious {} · harmless {}",
                    r["malicious"].as_u64().unwrap_or(0),
                    r["suspicious"].as_u64().unwrap_or(0),
                    r["harmless"].as_u64().unwrap_or(0)
                ))
                .size(12.0)
                .color(TEXT2),
            );
        },
    );
}
