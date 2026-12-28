//! Security: Security Center, EXE Interceptor, VPN Manager.

use super::*;
use crate::app::{Action, GridLockApp};
use eframe::egui::Margin;
use gridlock_core::protocol::Request;
use gridlock_platform::VpnStatus;

pub fn center(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let sub = match &app.scan {
        Some(s) => {
            use gridlock_platform::CheckState;
            let off: Vec<&str> = s.security.iter().filter(|c| c.state == CheckState::Fail).map(|c| c.name.as_str()).collect();
            let warn = s.security.iter().filter(|c| c.state == CheckState::Warn).count();
            if !off.is_empty() {
                format!("Needs attention: {}.", off.join(", "))
            } else if warn > 0 {
                format!("Nothing is switched off; {warn} item(s) to check.")
            } else {
                "Every check passes.".into()
            }
        }
        None => "Read-only posture checks, hardening switches GridLock can undo, and scans.".into(),
    };
    page_header(ui, "Security Center", &sub);
    app.banners(ui);
    let Some(s) = &app.scan else {
        loading(ui, "Reading the system");
        return;
    };
    let sc = gridlock_platform::hardening_score(&s.security);
    section(
        ui,
        if cfg!(windows) { "Windows Security" } else { "System security" },
        |ui| {
            score_tag(ui, &sc);
        },
        |ui| {
            row(ui, "Hardening score", &score_line(&sc), |_| {});
            check_rows(ui, &s.security);
        },
    );
    ui.add_space(10.0);
    tweak_section(app, ui, "Hardening", "security", "hardening", acts);
    #[cfg(windows)]
    {
        defender_scan(app, ui, acts);
        defender_boosters(app, ui, acts);
    }
    crate::panels::security::scanner_section(app, ui, acts);
}

/// Quick / full Defender scan with the legacy progress estimate (from the
/// length of the last scan of that type) and the scan's own result.
#[cfg(windows)]
fn defender_scan(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    use serde_json::json;
    const KEY: &str = "result:defender.scan";
    let running = app.loading(KEY);
    let eta = app.want("defender.eta", acts).cloned().unwrap_or(Value::Null);
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    let can = !running && helper_ok && app.busy.is_none();
    let started = app.draft("def.scan").unwrap_or("").to_string();
    let result = app.data.get(KEY).cloned();
    let mut head = Vec::new();
    section(
        ui,
        "Defender scan",
        |ui| {
            for (full, label) in [(true, "Full scan"), (false, "Quick scan")] {
                if ghost_button(ui, label, can).clicked() {
                    let id = if full { "win.defender.full-scan" } else { "win.defender.quick-scan" };
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    head.push(set_draft("def.scan", format!("{}:{now}", if full { "full" } else { "quick" })));
                    head.push(Action::Load(
                        KEY.into(),
                        Box::new(move |p| {
                            let r = gridlock_platform::actions::run(p, id, None, false);
                            let n = r.detail["threats"].as_array().map_or(0, Vec::len);
                            json!({ "ok": r.ok, "message": r.message, "threats": r.detail["threats"],
                                "audit": { "text": format!("Defender {}: {}", label.to_lowercase(), r.message), "ok": r.ok && n == 0 } })
                        }),
                    ));
                }
            }
        },
        |ui| {
            pad(ui, |ui| {
                ui.label(RichText::new("Runs a real Defender scan in the background; the Windows Security app never opens. Quick covers common locations, full checks every file. Each scan asks for administrator approval.").size(12.0).color(TEXT3));
                if running {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                    let (kind, start) = started.split_once(':').unwrap_or(("quick", "0"));
                    let est = eta[kind].as_f64().unwrap_or(if kind == "full" { 1800.0 } else { 120.0 }).max(1.0);
                    let now =
                        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
                    let elapsed = ((now - start.parse::<f64>().unwrap_or(now)) / 1000.0).max(0.0);
                    let left = (est - elapsed).max(0.0).ceil() as u64;
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if kind == "full" { "Full scan running…" } else { "Quick scan running…" })
                                .size(12.0)
                                .color(TEXT2),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!("{}:{:02}", left / 60, left % 60)).monospace().color(TEXT3));
                        });
                    });
                    ui.add(egui::ProgressBar::new((elapsed / est).min(0.95) as f32).desired_height(6.0));
                } else if let Some(r) = &result {
                    ui.add_space(6.0);
                    if r["ok"].as_bool().unwrap_or(false) {
                        let threats: Vec<String> = list(&r["threats"]).iter().filter_map(|t| t.as_str().map(str::to_string)).collect();
                        ui.horizontal_wrapped(|ui| {
                            if threats.is_empty() {
                                tag(ui, "no threats found", GREEN);
                            } else {
                                tag(ui, &format!("{} threat(s)", threats.len()), RED);
                                ui.label(RichText::new(threats.join(", ")).size(12.0).color(TEXT2));
                            }
                        });
                    } else {
                        callout(ui, ORANGE, r["message"].as_str().unwrap_or("The scan could not start."));
                    }
                }
            });
        },
    );
    acts.extend(head);
    ui.add_space(10.0);
}

/// Protection boosters (legacy `DefenderBoosters.tsx`): stronger Defender
/// settings, each a switch showing what Defender actually has in effect;
/// off returns it to the Windows default. Changes go through the helper.
#[cfg(windows)]
fn defender_boosters(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let Some(v) = app.want("defender.boosters", acts).cloned() else { return };
    let ok = v["ok"].as_bool().unwrap_or(false);
    let helper = app.scan.as_ref().map(|s| s.helper.clone()).unwrap_or(Ok(()));
    let can = ok && helper.is_ok() && app.busy.is_none();
    let boosters = list(&v["boosters"]);
    let on = |b: &Value| b["on"].as_bool().unwrap_or(false);
    let rec_off = boosters.iter().filter(|b| b["recommended"].as_bool().unwrap_or(false) && !on(b)).count();
    let mut head = Vec::new();
    section(
        ui,
        "Protection boosters",
        |ui| {
            let text = if ok && rec_off == 0 { "Recommended set is on".to_string() } else { format!("Turn on recommended ({rec_off})") };
            if ink_button(ui, &text, can && rec_off > 0).clicked() {
                head.push(Action::RunAction("win.defender.boosters-recommended".into(), None));
            }
            if ghost_button(ui, "Re-read", !app.loading("defender.boosters")).on_hover_text("Re-read Defender settings").clicked() {
                head.push(Action::Refresh("defender.boosters".into()));
            }
        },
        |ui| {
            pad(ui, |ui| {
                ui.label(RichText::new("Protections already built into Microsoft Defender that Windows leaves off. Each switch shows what Defender actually has in effect; turning one off returns it to the Windows default.").size(12.0).color(TEXT3));
                if !ok {
                    return;
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let sig = v["signature_age_days"].as_u64().map(|d| format!("{d} day(s) old")).unwrap_or_else(|| "unknown".into());
                    for (k, val) in [
                        ("Smart App Control", s(&v["smart_app_control"])),
                        ("SmartScreen", s(&v["smartscreen"])),
                        ("Tamper protection", if v["tamper"].as_bool().unwrap_or(false) { "on".into() } else { "off".into() }),
                        ("Signatures", sig),
                    ] {
                        ui.label(RichText::new(k).size(12.0).color(TEXT3));
                        ui.label(RichText::new(val).strong().color(TEXT));
                        ui.add_space(8.0);
                    }
                    if ghost_button(ui, "Reputation settings", true).clicked() {
                        acts.push(Action::RunAction("win.open-page".into(), Some("reputation".into())));
                    }
                });
                let mode = s(&v["mode"]);
                if !mode.is_empty() && !mode.to_ascii_lowercase().contains("normal") {
                    callout(
                        ui,
                        ORANGE,
                        &format!("Defender is in {mode} mode — another antivirus is in charge, so these settings may have no effect."),
                    );
                }
                if let Err(e) = &helper {
                    callout(ui, ORANGE, &format!("Read-only: {e}"));
                }
            });
            if failed(ui, &v) {
                return;
            }
            let mut groups: Vec<String> = Vec::new();
            for b in &boosters {
                let g = s(&b["group"]);
                if !groups.contains(&g) {
                    groups.push(g);
                }
            }
            for g in &groups {
                pad(ui, |ui| {
                    ui.label(RichText::new(g).strong().color(TEXT2));
                });
                for b in boosters.iter().filter(|b| s(&b["group"]) == *g) {
                    let (id, name, recommended) = (s(&b["id"]), s(&b["name"]), b["recommended"].as_bool().unwrap_or(false));
                    let reversible = b["reversible"].as_bool().unwrap_or(true);
                    let caveat = s(&b["caveat"]);
                    let desc = if caveat.is_empty() { s(&b["desc"]) } else { format!("{} {caveat}", s(&b["desc"])) };
                    let is_on = on(b);
                    row(ui, &name, &desc, |ui| {
                        if switch(ui, is_on, can && !(is_on && !reversible), &name).clicked() {
                            acts.push(if is_on {
                                Action::RunAction("win.defender.booster-off".into(), Some(id.clone()))
                            } else if !recommended {
                                Action::AskActionWith {
                                    id: "win.defender.booster-on".into(),
                                    arg: Some(id.clone()),
                                    title: format!("Turn on \"{name}\"?"),
                                    body: format!("{}\n\nHeads-up: {caveat}", s(&b["desc"])),
                                }
                            } else {
                                Action::RunAction("win.defender.booster-on".into(), Some(id.clone()))
                            });
                        }
                        if !recommended {
                            tag(ui, "strict", ORANGE);
                        }
                    });
                }
            }
        },
    );
    acts.extend(head);
    ui.add_space(10.0);
}

/// VirusTotal key + URL/file lookups (filled by the scanner module).
pub fn scanner_section(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    crate::panels::scanner::protections(app, ui, acts);
}

pub fn interceptor(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    crate::panels::scanner::interceptor(app, ui, acts);
}

/// What the VPN cards need to know.
struct Tunnels {
    status: VpnStatus,
    locations: Vec<Value>,
    pings: Value,
    pinging: bool,
    active: Option<gridlock_platform::Interface>,
    selected: Option<String>,
    admin_ok: bool,
}

impl Tunnels {
    fn ping_of(&self, name: &str) -> Option<i64> {
        self.pings[name].as_i64()
    }

    fn label_of(&self, name: &str) -> String {
        self.locations.iter().find(|l| l["name"] == name).map(|l| s(&l["label"])).unwrap_or_else(|| name.to_string())
    }
}

pub fn vpn(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "VPN Manager", "WireGuard tunnels with a kill switch that blocks all traffic outside the tunnel, DNS included.");
    app.banners(ui);
    let Some(sc) = &app.scan else {
        loading(ui, "Reading the system");
        return;
    };
    let mut vpn = sc.vpn.clone();
    let admin_ok = sc.helper.is_ok() && app.busy.is_none();
    refresh_tunnels(app, ui, &mut vpn, acts);
    let locations = app.want("vpn.locs", acts).map(|v| list(&v["locs"])).unwrap_or_default();
    let pings = app.want("vpn.pings", acts).map(|v| v["pings"].clone()).unwrap_or(Value::Null);
    let pinging = app.loading("vpn.pings");
    let active = vpn.interfaces.iter().find(|i| vpn.configs.contains(&i.name)).cloned();
    if app.ks_tunnel.as_ref().is_none_or(|t| !vpn.configs.contains(t)) {
        app.ks_tunnel = active.as_ref().map(|a| a.name.clone()).or_else(|| vpn.configs.first().cloned());
    }
    let t = Tunnels { status: vpn, locations, pings, pinging, active, selected: app.ks_tunnel.clone(), admin_ok };
    if let Some(m) = &t.status.missing_tools {
        callout(ui, ORANGE, m);
        ui.add_space(8.0);
    }

    connection_card(ui, &t, acts);
    ui.add_space(10.0);
    locations_card(app, ui, &t, acts);
    ui.add_space(10.0);
    kill_switch_card(ui, &t, acts);
    ui.add_space(10.0);
    import_card(app, ui, admin_ok, acts);
}

/// Folds the latest live reading into the scanned status, and asks for the next.
fn refresh_tunnels(app: &GridLockApp, ui: &Ui, vpn: &mut VpnStatus, acts: &mut Vec<Action>) {
    // Live state every 2 s (traffic counters, which tunnel is up).
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    if let Some(live) = app.data.get("vpn.live") {
        vpn.interfaces = list(&live["interfaces"])
            .iter()
            .map(|i| gridlock_platform::Interface {
                name: s(&i["name"]),
                rx_bytes: i["rx_bytes"].as_u64().unwrap_or(0),
                tx_bytes: i["tx_bytes"].as_u64().unwrap_or(0),
            })
            .collect();
        vpn.killswitch = live["killswitch"].as_str().map(str::to_string);
    }
    let live_at = app.data.get("vpn.live").and_then(|v| v["at"].as_u64()).unwrap_or(0);
    if now.saturating_sub(live_at) > 2000 && !app.loading("vpn.live") {
        acts.push(Action::Load("vpn.live".into(), Box::new(|p| crate::data::query(p, "vpn.live"))));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
}

fn connection_card(ui: &mut Ui, t: &Tunnels, acts: &mut Vec<Action>) {
    let connected = t.active.is_some();
    section(
        ui,
        "Connection",
        |ui| {
            tag(ui, if connected { "tunnel up" } else { "disconnected" }, if connected { GREEN } else { TEXT3 });
        },
        |ui| {
            let shown = t.active.as_ref().map(|a| a.name.clone()).or(t.selected.clone());
            let (pt, pc) = ping_text(shown.as_deref().and_then(|n| t.ping_of(n)));
            let cells: [(&str, String); 5] = [
                ("State", if connected { "up".into() } else { "down".into() }),
                (if connected { "Tunnel" } else { "Selected" }, shown.as_deref().map(|n| t.label_of(n)).unwrap_or_else(|| "—".into())),
                ("Down", t.active.as_ref().map(|a| fmt_bytes(a.rx_bytes)).unwrap_or_else(|| "—".into())),
                ("Up", t.active.as_ref().map(|a| fmt_bytes(a.tx_bytes)).unwrap_or_else(|| "—".into())),
                ("Ping", pt),
            ];
            let _ = pc;
            kv_strip(ui, &cells);
            pad(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let sel = t.selected.clone().unwrap_or_default();
                    if button(
                        ui,
                        Btn::Primary,
                        Some(crate::icons::PLUG),
                        "Connect",
                        t.admin_ok && !connected && t.selected.is_some() && t.status.missing_tools.is_none(),
                    )
                    .clicked()
                    {
                        acts.push(Action::Admin(Request::VpnUp { name: sel.clone() }, None));
                    }
                    if ghost_button(ui, "Disconnect", t.admin_ok && connected).clicked()
                        && let Some(a) = &t.active
                    {
                        acts.push(Action::Admin(Request::VpnDown { name: a.name.clone() }, None));
                    }
                    if ghost_button(ui, "Reconnect", t.admin_ok && connected).clicked()
                        && let Some(a) = &t.active
                    {
                        acts.push(Action::Admin(Request::VpnSwitch { from: a.name.clone(), to: a.name.clone() }, None));
                    }
                    let other = t.active.as_ref().is_some_and(|a| Some(&a.name) != t.selected.as_ref());
                    let b = ghost_button(ui, "Change location", t.admin_ok && other);
                    let b = if other { b } else { b.on_hover_text("Select another location below while connected") };
                    if b.clicked()
                        && let Some(a) = &t.active
                    {
                        acts.push(Action::Admin(Request::VpnSwitch { from: a.name.clone(), to: sel.clone() }, None));
                    }
                });
                ui.label(
                    RichText::new(if cfg!(windows) {
                        "Requires the official WireGuard client (wireguard.com/install). GridLock drives its tunnel service; each change asks for administrator approval."
                    } else {
                        "Uses wg-quick from wireguard-tools. Each change asks for administrator approval."
                    })
                    .size(12.0)
                    .color(TEXT3),
                );
            });
        },
    );
}

/// The imported servers, fastest first.
fn locations_card(app: &mut GridLockApp, ui: &mut Ui, t: &Tunnels, acts: &mut Vec<Action>) {
    let mut ranked = t.status.configs.clone();
    ranked.sort_by_key(|n| t.ping_of(n).filter(|m| *m >= 0).unwrap_or(i64::MAX));
    let mut head = Vec::new();
    section(
        ui,
        "Locations",
        |ui| {
            if button(
                ui,
                Btn::Quiet,
                Some(crate::icons::REFRESH_CW),
                if t.pinging { "Pinging…" } else { "Refresh pings" },
                !t.pinging && !t.status.configs.is_empty(),
            )
            .clicked()
            {
                head.push(Action::Refresh("vpn.pings".into()));
            }
            meta(ui, "fastest first");
        },
        |ui| {
            if t.status.configs.is_empty() {
                empty(ui, "No servers yet. Import a WireGuard .conf below.");
            }
            for name in &ranked {
                let loc = t.locations.iter().find(|l| &l["name"] == name).cloned().unwrap_or(Value::Null);
                let code = s(&loc["country"]);
                let country = gridlock_platform::vpnloc::country_name(&code).unwrap_or("");
                let host = s(&loc["host"]);
                let desc = [country, host.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                let is_active = t.active.as_ref().is_some_and(|a| &a.name == name);
                let title = if code.is_empty() { t.label_of(name) } else { format!("{code}  {}", t.label_of(name)) };
                row(ui, &title, &desc, |ui| {
                    if !is_active {
                        let n = name.clone();
                        if ghost_button(ui, "Forget", t.admin_ok).on_hover_text("Delete this imported config").clicked() {
                            acts.push(Action::Job(
                                format!("forgetting {n}"),
                                None,
                                Box::new(move |p| {
                                    let r = p.run_admin(Request::VpnForget { name: n.clone() }, None);
                                    if r.ok {
                                        gridlock_platform::vpnloc::forget(p, &n);
                                    }
                                    r
                                }),
                            ));
                        }
                    }
                    let (pt, pc) = ping_text(t.ping_of(name));
                    ui.label(RichText::new(pt).monospace().color(pc));
                    if is_active {
                        tag(ui, "active", GREEN);
                    }
                    if ui.radio(t.selected.as_ref() == Some(name), "").on_hover_text("Select").clicked() {
                        app.ks_tunnel = Some(name.clone());
                    }
                });
            }
        },
    );
    acts.extend(head);
}

#[cfg(windows)]
fn kill_switch_card(ui: &mut Ui, t: &Tunnels, acts: &mut Vec<Action>) {
    let sel = t.selected.clone().unwrap_or_default();
    let blocks = t.locations.iter().find(|l| l["name"] == sel.as_str()).and_then(|l| l["blocks"].as_bool());
    section(
        ui,
        "Kill switch",
        |ui| {
            meta(ui, "WireGuard · block untunneled traffic");
        },
        |ui| {
            // GridLock's record of the config (the config itself is
            // admin-only), so it says "set", not "active".
            let desc = match blocks {
                _ if sel.is_empty() => "Import a tunnel first.".to_string(),
                Some(true) => format!(
                    "Set to on for {} (as GridLock configured it). While that tunnel is connected, WireGuard blocks every packet that doesn't go through it, DNS included. It does not block while the tunnel is disconnected, and there is a short unprotected moment while GridLock changes location or restarts the tunnel.",
                    t.label_of(&sel)
                ),
                Some(false) => format!("Set to off for {}: if the tunnel drops, traffic can go out unprotected.", t.label_of(&sel)),
                None => format!("Unknown for {} (imported before GridLock recorded it). Switch it to set it.", t.label_of(&sel)),
            };
            row_icon(ui, crate::icons::SHIELD_CHECK, TEXT3, "Block traffic outside the tunnel", &desc, |ui| {
                if ghost_button(ui, "Check", t.admin_ok).on_hover_text("Read the running tunnel's config").clicked() {
                    acts.push(Action::Admin(Request::KillSwitchStatus, None));
                }
                let on = blocks == Some(true);
                if switch(ui, on, t.admin_ok && !sel.is_empty(), "Kill switch").clicked() {
                    let n = sel.clone();
                    acts.push(Action::Job(
                        "changing WireGuard's kill switch".into(),
                        None,
                        Box::new(move |p| {
                            let r = p.run_admin(Request::VpnBlockUntunneled { name: n.clone(), on: !on }, None);
                            if r.ok {
                                gridlock_platform::vpnloc::set_blocks(p, &n, !on);
                            }
                            r
                        }),
                    ));
                }
            });
            pad(ui, |ui| {
                ui.label(RichText::new("This is WireGuard for Windows' own kill switch (the \"Block untunneled traffic\" box in its tunnel editor): WireGuard installs Windows Filtering Platform rules only while the tunnel runs, so it is not a kill switch for a disconnected tunnel. GridLock makes the same edit to the config: it applies only to tunnels that route all traffic through one server, and a running tunnel is restarted to pick it up.").size(12.0).color(TEXT3));
            });
        },
    );
}

#[cfg(not(windows))]
fn kill_switch_card(ui: &mut Ui, t: &Tunnels, acts: &mut Vec<Action>) {
    section(
        ui,
        "Kill switch",
        |ui| {
            meta(ui, "nftables");
        },
        |ui| {
            let armed = t.status.killswitch.clone();
            let target = t.active.as_ref().map(|a| a.name.clone()).or(t.selected.clone());
            let desc = match (&armed, &target) {
                (Some(tunnel), _) => format!(
                    "Armed for {} (GridLock's record of what it loaded; a firewall reload can remove it, so use Check to ask the kernel). Only that tunnel, the VPN endpoints, loopback and DHCP can reach the network, forwarded traffic (VMs, containers) included. Stays armed if GridLock closes; a reboot clears it.",
                    t.label_of(tunnel)
                ),
                (None, Some(tunnel)) => format!(
                    "Off. Arming it for {} blocks everything outside that tunnel — even if the tunnel drops. Host-name endpoints are resolved before arming.",
                    t.label_of(tunnel)
                ),
                (None, None) => "Off. Import a tunnel first.".into(),
            };
            row_icon(ui, crate::icons::SHIELD_CHECK, TEXT3, "Block traffic outside the tunnel", &desc, |ui| {
                if ghost_button(ui, "Check", t.admin_ok).on_hover_text("Ask the kernel whether the kill switch is loaded").clicked() {
                    acts.push(Action::Admin(Request::KillSwitchStatus, None));
                }
                let r = switch(ui, armed.is_some(), t.admin_ok && (armed.is_some() || target.is_some()), "Kill switch");
                if r.clicked() {
                    match (&armed, &target) {
                        (Some(_), _) => acts.push(Action::Admin(Request::KillSwitchDisarm, None)),
                        (None, Some(tunnel)) => acts.push(Action::Admin(Request::KillSwitchArm { tunnel: tunnel.clone() }, None)),
                        _ => {}
                    }
                }
            });
        },
    );
}

fn import_card(app: &mut GridLockApp, ui: &mut Ui, admin_ok: bool, acts: &mut Vec<Action>) {
    section(
        ui,
        "Import a WireGuard config",
        |_| {},
        |ui| {
            pad(ui, |ui| {
                ui.label(RichText::new("Paste a .conf from your provider (Mullvad, ProtonVPN, a self-hosted peer…). It is checked, stored readable by administrators only, and its keys never leave this PC. The endpoint is remembered so its latency can be measured.").size(12.0).color(TEXT3));
                ui.add_space(6.0);
                let country = app.draft("vpn.country").unwrap_or("").to_string();
                let label = app.draft("vpn.label").unwrap_or("").to_string();
                // Labelled fields (`.hw-fields`): three columns, 11px label above.
                ui.columns(3, |cols| {
                    field_label(&mut cols[0], "Server name", "");
                    input(&mut cols[0], &mut app.import_name, "e.g. mullvad-ams", f32::INFINITY);
                    field_label(&mut cols[1], "Country", "");
                    let shown = gridlock_platform::vpnloc::country_name(&country).unwrap_or("Choose…");
                    egui::ComboBox::from_id_salt("vpn-country").selected_text(shown).width(cols[1].available_width()).show_ui(
                        &mut cols[1],
                        |ui| {
                            for (c, n) in gridlock_platform::vpnloc::COUNTRIES {
                                if ui.selectable_label(country == *c, *n).clicked() {
                                    acts.push(set_draft("vpn.country", c.to_string()));
                                }
                            }
                        },
                    );
                    field_label(&mut cols[2], "City / label", "optional");
                    let mut l = label.clone();
                    cols[2].add(
                        egui::TextEdit::singleline(&mut l)
                            .hint_text(RichText::new("e.g. Amsterdam").color(TEXT4))
                            .font(regular(12.0))
                            .margin(Margin::symmetric(9, 6))
                            .min_size(egui::vec2(0.0, 28.0))
                            .desired_width(f32::INFINITY)
                            .char_limit(60),
                    );
                    if l != label {
                        acts.push(set_draft("vpn.label", l));
                    }
                });
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::multiline(&mut app.import_text)
                        .code_editor()
                        .hint_text("[Interface]\nPrivateKey = …\nAddress = …\n\n[Peer]\nPublicKey = …\nEndpoint = host:51820\nAllowedIPs = 0.0.0.0/0")
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                );
                let name = gridlock_core::vpn::tunnel_name(&app.import_name);
                let check = if app.import_text.trim().is_empty() {
                    Err(String::new())
                } else {
                    gridlock_core::vpn::validate_config(&app.import_text).map(|_| ())
                };
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let ok = check.is_ok() && name.is_some();
                    if ink_button(ui, "Import", ok && admin_ok).clicked()
                        && let Some(n) = &name
                    {
                        let (n, text, country, label) = (n.clone(), app.import_text.clone(), country.clone(), label.clone());
                        acts.push(Action::Job(
                            format!("importing {n}"),
                            None,
                            Box::new(move |p| {
                                let sha256 = gridlock_platform::config_digest(&text);
                                let r = p.run_admin(Request::VpnImport { name: n.clone(), sha256 }, Some(&text));
                                if r.ok {
                                    let _ = gridlock_platform::vpnloc::remember(p, &n, &text, &country, &label);
                                }
                                r
                            }),
                        ));
                    }
                    match (&check, &name) {
                        (Err(e), _) if !e.is_empty() => {
                            ui.label(RichText::new(e).color(RED).size(12.0));
                        }
                        (Ok(()), None) => {
                            ui.label(RichText::new("Give it a name (letters, digits, - and _).").color(ORANGE).size(12.0));
                        }
                        (Ok(()), Some(n)) => {
                            ui.label(
                                RichText::new(format!("Valid config — will be saved as {n}, readable by admins only."))
                                    .color(TEXT3)
                                    .size(12.0),
                            );
                        }
                        _ => {}
                    }
                });
            });
        },
    );
}

fn ping_text(ms: Option<i64>) -> (String, Color32) {
    match ms {
        None => ("…".into(), TEXT3),
        Some(m) if m < 0 => ("no reply".into(), TEXT3),
        Some(m) => (
            format!("{m} ms"),
            if m < 60 {
                GREEN
            } else if m < 120 {
                ORANGE
            } else {
                RED
            },
        ),
    }
}
