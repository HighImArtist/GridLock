//! Hardware: Overclock Suite, NVIDIA Optimizer, AMD Optimizer, Display &
//! Monitors, MSI / IRQ Affinity.

use super::*;
use crate::app::{Action, GridLockApp, LeverView, Panel};

// Overclock Suite
pub fn overclock(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "Overclock Suite",
        "Hardware-scanned, clamped GPU profiles and CPU limits. No voltage changes; every value can be put back from Restore Points.",
    );
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Scanning hardware");
        return;
    }
    let busy = app.busy.is_some();
    match app.want("oc", acts).cloned() {
        None => {
            section(ui, "Graphics card", |_| {}, |ui| loading(ui, "Scanning the GPU envelope"));
            ui.add_space(10.0);
        }
        Some(v) => {
            let gpus = list(&v["gpus"]);
            if gpus.is_empty() {
                section(
                    ui,
                    "Graphics card",
                    |_| {},
                    |ui| {
                        row(
                            ui,
                            "No adjustable GPU",
                            "Clock offsets, power limits and fan control are available for NVIDIA cards through the driver's NVML interface. AMD and Intel cards are shown read-only on their own panels.",
                            |_| {},
                        );
                    },
                );
                ui.add_space(10.0);
            }
            for g in gpus {
                gpu_oc(app, ui, &g, busy, acts);
            }
        }
    }
    cpu_section(app, ui, acts);
    ui.add_space(10.0);
    crate::panels::proofrun::section(app, ui, "overclock", "Overclock", acts);
}

fn gpu_oc(app: &GridLockApp, ui: &mut Ui, g: &Value, busy: bool, acts: &mut Vec<Action>) {
    let name = s(&g["name"]);
    let suffix = s(&g["suffix"]);
    let oc_id = format!("gpu.nvidia.oc.{suffix}");
    let fan_id = format!("gpu.nvidia.fan.{suffix}");
    if g["ok"] == Value::Bool(false) {
        section(
            ui,
            &name,
            |_| {},
            |ui| {
                callout(ui, ORANGE, &format!("GPU scan failed: {}", s(&g["error"])));
            },
        );
        ui.add_space(10.0);
        return;
    }
    profiles_card(app, ui, g, &oc_id, busy, acts);
    ui.add_space(10.0);
    overclock_card(app, ui, g, &oc_id, busy, acts);
    ui.add_space(10.0);
    fan_card(app, ui, &fan_id, busy, acts);
    limits_cards(app, ui, g);
    ui.add_space(10.0);
}

fn profiles_card(app: &GridLockApp, ui: &mut Ui, g: &Value, oc_id: &str, busy: bool, acts: &mut Vec<Action>) {
    let name = s(&g["name"]);
    let i = |v: &Value| v.as_i64().unwrap_or(0);
    let held = app.lever(oc_id).is_some_and(|l| l.has_snapshot);
    let mut hdr: Vec<Action> = Vec::new();
    section(
        ui,
        &format!("{name} · safe profiles"),
        |ui| {
            if held && ghost_button(ui, "Restore stock", !busy).clicked() {
                hdr.push(Action::OpenRestore(oc_id.to_string()));
            }
        },
        |ui| {
            for p in list(&g["profiles"]) {
                let arg = format!("{}:{}:{}", i(&p["core"]), i(&p["mem"]), i(&p["power_w"]));
                let desc =
                    format!("{}\ncore {:+} MHz · memory {:+} MHz · {} W", s(&p["desc"]), i(&p["core"]), i(&p["mem"]), i(&p["power_w"]));
                row(ui, &s(&p["name"]), &desc, |ui| {
                    if ghost_button(ui, "Apply", !busy).clicked() {
                        acts.push(Action::PreviewLever(oc_id.to_string(), arg.clone()));
                    }
                });
            }
        },
    );
    acts.extend(hdr);
}

fn overclock_card(app: &GridLockApp, ui: &mut Ui, g: &Value, oc_id: &str, busy: bool, acts: &mut Vec<Action>) {
    let i = |v: &Value| v.as_i64().unwrap_or(0);
    let l = &g["limits"];
    let suffix = s(&g["suffix"]);
    section(
        ui,
        "Precision overclocking",
        |_| {},
        |ui| {
            let (cc, mc) = (i(&l["core_cap"]), i(&l["mem_cap"]));
            let (pmin, pmax) = (i(&l["power_min_w"]), i(&l["power_max_w"]));
            let k = |n: &str| format!("oc.{suffix}.{n}");
            let get = |n: &str, d: i64| app.draft(&k(n)).and_then(|s| s.parse().ok()).unwrap_or(d);
            let (mut core, mut mem, mut pw) = (
                get("core", l["core_now"].as_i64().unwrap_or(0)),
                get("mem", l["mem_now"].as_i64().unwrap_or(0)),
                get("power", i(&l["power_now_w"])),
            );
            note(
                ui,
                &format!(
                    "Envelope for this card: core up to +{cc} MHz, memory up to +{mc} MHz, power {pmin}–{pmax} W. Values outside it are refused, not clamped."
                ),
            );
            ui.add_space(4.0);
            let changed = slider_strip(
                ui,
                &mut [
                    SliderCell::new("Core clock offset", &mut core, -cc / 2, cc, 5, "MHz"),
                    SliderCell::new("Memory clock offset", &mut mem, -mc / 2, mc, 10, "MHz"),
                    SliderCell::new("Power limit", &mut pw, pmin, pmax, 1, "W"),
                ],
            );
            if changed {
                acts.push(set_draft(&k("core"), core.to_string()));
                acts.push(set_draft(&k("mem"), mem.to_string()));
                acts.push(set_draft(&k("power"), pw.to_string()));
            }
            pad(ui, |ui| {
                ui.add_space(6.0);
                if ink_button(ui, "Preview & apply", !busy).clicked() {
                    acts.push(Action::PreviewLever(oc_id.to_string(), format!("{core}:{mem}:{pw}")));
                }
            });
        },
    );
}

fn fan_card(app: &GridLockApp, ui: &mut Ui, fan_id: &str, busy: bool, acts: &mut Vec<Action>) {
    if let Some(fan) = app.lever(fan_id).cloned() {
        section(
            ui,
            "Fan control",
            |_| {},
            |ui| {
                lever_row(app, ui, &fan, acts);
                row(ui, "Automatic fan curve", "Hands the fans back to the driver's own curve.", |ui| {
                    if ghost_button(ui, "Set automatic", !busy && fan.domain.is_ok()).clicked() {
                        acts.push(Action::PreviewLever(fan_id.to_string(), "auto".into()));
                    }
                });
            },
        );
        ui.add_space(10.0);
    }
}

/// What limits the clocks right now, next to what the card allows.
fn limits_cards(app: &GridLockApp, ui: &mut Ui, g: &Value) {
    let i = |v: &Value| v.as_i64().unwrap_or(0);
    let name = s(&g["name"]);
    let suffix = s(&g["suffix"]);
    let l = &g["limits"];
    let t = &g["throttle"];
    let vram = app.scan.as_ref().and_then(|sc| sc.gpus.iter().find(|x| x.name == name)).and_then(|x| x.vram_total_mb);
    // The legacy pair: what limits the clocks now, next to the card's limits.
    grid2(
        ui,
        |ui| {
            section_tags(
                ui,
                Some(crate::icons::THERMOMETER),
                "Throttle status",
                &[("live", TEXT3)],
                |_| {},
                |ui| {
                    let reasons: Vec<String> = list(&t["reasons"]).iter().map(s).collect();
                    let pstate = s(&t["pstate"]);
                    row(
                        ui,
                        "What is holding clocks back",
                        &if reasons.is_empty() {
                            "Nothing — the GPU is free to boost (or idle).".to_string()
                        } else {
                            reasons.join(", ")
                        },
                        |ui| {
                            if !pstate.is_empty() {
                                tag(ui, &pstate, TEXT2);
                            }
                            tag(ui, if reasons.is_empty() { "clear" } else { "limited" }, if reasons.is_empty() { GREEN } else { ORANGE });
                        },
                    );
                },
            );
        },
        |ui| {
            section_tags(
                ui,
                Some(crate::icons::CIRCUIT_BOARD),
                "Safe envelope",
                &[("hardware-scanned", GREEN)],
                |_| {},
                |ui| {
                    pad(ui, |ui| {
                        egui::Grid::new(("envelope", &suffix)).num_columns(2).spacing(egui::vec2(24.0, 6.0)).show(ui, |ui| {
                            kv(ui, "GPU", &name);
                            if let Some(v) = vram {
                                kv(ui, "VRAM", &format!("{:.0} GB", v as f32 / 1024.0));
                            }
                            kv(ui, "Power limit range", &format!("{}–{} W", i(&l["power_min_w"]), i(&l["power_max_w"])));
                            kv(ui, "Core clock offset", &format!("up to +{} MHz", i(&l["core_cap"])));
                            kv(ui, "Memory clock offset", &format!("up to +{} MHz", i(&l["mem_cap"])));
                        });
                    });
                },
            );
        },
    );
}

fn cpu_section(app: &GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let tune: Vec<LeverView> = levers_at(app, "overclock", "cpu").into_iter().cloned().collect();
    let tweaks = tweaks_at(app, "overclock", "cpu");
    section(
        ui,
        "Processor",
        |_| {},
        |ui| {
            for l in &tune {
                if l.id.ends_with(".cpu.tune") {
                    cpu_tune_row(app, ui, l, acts);
                } else {
                    lever_row(app, ui, l, acts);
                }
            }
            for t in tweaks {
                tweak_row(app, ui, t, acts);
            }
            row(
                ui,
                "Multiplier and voltage",
                "Need firmware-level access that GridLock never uses (no kernel driver, no MSR writes). Set those in the BIOS / UEFI.",
                |ui| {
                    tag(ui, "bios only", TEXT3);
                },
            );
        },
    );
    ui.add_space(10.0);
    let Some(t) = app.want("cpu.throttle", acts).cloned() else { return };
    section(
        ui,
        "CPU throttle status",
        |_| {},
        |ui| {
            if failed(ui, &t) {
                return;
            }
            for r in list(&t["rows"]) {
                let sev = s(&r["severity"]);
                row(ui, &s(&r["name"]), &s(&r["detail"]), |ui| {
                    tag(ui, &s(&r["state"]), severity_color(&sev));
                });
            }
        },
    );
}

/// "boost:max" editor: boost mode + maximum processor state (50–100 %).
fn cpu_tune_row(app: &GridLockApp, ui: &mut Ui, l: &LeverView, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let modes: Vec<&str> = if cfg!(windows) { gridlock_platform::winpower::BOOST_MODES.to_vec() } else { vec!["Turbo off", "Turbo on"] };
    let (cur_text, cur_max) = match &l.domain {
        Ok(gridlock_core::lever::Domain::Range { current, .. }) => {
            (current.map(|c| format!("max {c}%")).unwrap_or_default(), current.unwrap_or(100))
        }
        Ok(gridlock_core::lever::Domain::Choice { current, .. }) => {
            let c = current.clone().unwrap_or_default();
            let m = c.rsplit("max ").next().and_then(|x| x.trim_end_matches('%').parse().ok()).unwrap_or(100);
            (c, m)
        }
        _ => (String::new(), 100),
    };
    let mut boost: usize = app.draft("cputune.boost").and_then(|s| s.parse().ok()).unwrap_or(1).min(modes.len() - 1);
    let mut max: i64 = app.draft("cputune.max").and_then(|s| s.parse().ok()).unwrap_or(cur_max);
    let desc = format!("{}\nNow: {}", l.desc, if cur_text.is_empty() { "unknown".into() } else { cur_text });
    let desc = match &l.domain {
        Err(r) => format!("{desc}\n→ {}", r.to_string().split_once(": ").map(|x| x.1.to_string()).unwrap_or_else(|| r.to_string())),
        Ok(_) => desc,
    };
    row(ui, &l.name, &desc, |ui| match &l.domain {
        Err(r) => {
            let short = match r {
                gridlock_core::Refusal::Unsupported(_) => "not supported",
                gridlock_core::Refusal::Conflict(_) => "managed elsewhere",
                gridlock_core::Refusal::Unknown(_) => "can't verify",
                gridlock_core::Refusal::NotAllowed(_) => "blocked",
            };
            tag(ui, short, TEXT3);
        }
        Ok(_) => {
            if l.has_snapshot && ghost_button(ui, "Restore", !busy).clicked() {
                acts.push(Action::OpenRestore(l.id.clone()));
            }
            if ink_button(ui, "Preview & apply", !busy).clicked() {
                acts.push(Action::PreviewLever(l.id.clone(), format!("{boost}:{max}")));
            }
            let (b0, m0) = (boost, max);
            ui.add(egui::Slider::new(&mut max, 50..=100).step_by(5.0).suffix(" %"));
            egui::ComboBox::from_id_salt("cputune-boost").selected_text(modes[boost]).show_ui(ui, |ui| {
                for (i, m) in modes.iter().enumerate() {
                    ui.selectable_value(&mut boost, i, *m);
                }
            });
            if (b0, m0) != (boost, max) {
                acts.push(set_draft("cputune.boost", boost.to_string()));
                acts.push(set_draft("cputune.max", max.to_string()));
            }
        }
    });
}

// NVIDIA Optimizer
pub fn nvidia(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "NVIDIA Optimizer", "Driver-level settings for NVIDIA cards, each one reversible.");
    app.banners(ui);
    let Some(scan) = &app.scan else {
        loading(ui, "Reading the GPU");
        return;
    };
    let gpus: Vec<(usize, gridlock_gpu::GpuInfo)> =
        scan.gpus.iter().cloned().enumerate().filter(|(_, g)| g.vendor == gridlock_gpu::Vendor::Nvidia).collect();
    let items: &[(&'static str, &str)] = &[
        ("cpl", "Control Panel"),
        ("performance", "Performance"),
        ("quality", "Image quality"),
        ("selector", "GPU selector"),
        ("driver", "Driver"),
    ];
    match tabs(ui, app, Panel::Nvidia, items, acts) {
        "cpl" => crate::panels::nvcpl::show(app, ui, acts),
        "performance" => {
            tweak_section(app, ui, "GPU", "nvidia", "perf_gpu", acts);
            tweak_section(app, ui, "Windows graphics", "nvidia", "perf_win", acts);
            if tweaks_at(app, "nvidia", "perf_gpu").is_empty() && tweaks_at(app, "nvidia", "perf_win").is_empty() {
                callout(ui, TEXT3, "No performance switches apply to this card and driver.");
            }
        }
        "quality" => {
            if tweak_section(app, ui, "Image quality", "nvidia", "quality", acts) == 0 {
                callout(
                    ui,
                    TEXT3,
                    if cfg!(windows) {
                        "No image-quality switches found for this driver."
                    } else {
                        "Image-quality settings live in the driver's per-application profiles, which only the Windows driver exposes to other programs. On Linux use nvidia-settings or a game's own options."
                    },
                );
            }
        }
        "selector" => crate::panels::nvcpl::gpu_selector(app, ui, acts),
        _ => {
            for (i, g) in &gpus {
                section(
                    ui,
                    &g.name,
                    |ui| {
                        tag(ui, g.vendor.label(), TEXT2);
                    },
                    |ui| {
                        pad(ui, |ui| {
                            egui::Grid::new(("nvdrv", *i)).num_columns(2).spacing(egui::vec2(24.0, 6.0)).show(ui, |ui| {
                                kv(
                                    ui,
                                    "Driver",
                                    &format!("{} {}", g.driver.clone().unwrap_or_default(), g.driver_version.clone().unwrap_or_default()),
                                );
                                if let Some(v) = g.vram_total_mb {
                                    kv(ui, "VRAM", &format!("{:.1} GiB", v as f32 / 1024.0));
                                }
                                if let Some(p) = &g.pci_slot {
                                    kv(ui, "PCI", p);
                                }
                                kv(ui, "Source", &g.source);
                                let live = app.telemetry.get(*i).and_then(|t| t.as_ref()).map(telemetry_line).unwrap_or_else(|| "—".into());
                                kv(ui, "Live", &live);
                            });
                        });
                        hairline(ui);
                        for c in scan.caps.get(*i).into_iter().flatten() {
                            let (col, word, note) = match &c.support {
                                gridlock_gpu::Support::Available(n) => (GREEN, "available", n.as_str()),
                                gridlock_gpu::Support::ReadOnly(n) => (TEXT2, "read-only", n.as_str()),
                                gridlock_gpu::Support::Unsupported(n) => (TEXT3, "not supported", n.as_str()),
                            };
                            row(ui, &c.name, note, |ui| {
                                tag(ui, word, col);
                            });
                        }
                    },
                );
                ui.add_space(10.0);
            }
        }
    }
    ui.add_space(10.0);
    crate::panels::proofrun::section(app, ui, "nvidia_perf", "NVIDIA Optimizer", acts);
}

pub fn telemetry_line(t: &gridlock_gpu::Telemetry) -> String {
    let mut parts = Vec::new();
    if let Some(v) = t.temp_c {
        parts.push(format!("{v:.0}°C"));
    }
    if let Some(v) = t.util_pct {
        parts.push(format!("{v}% load"));
    }
    if let Some(v) = t.power_w {
        match t.power_limit_w {
            Some(l) => parts.push(format!("{v:.0}/{l:.0} W")),
            None => parts.push(format!("{v:.0} W")),
        }
    }
    if let (Some(u), Some(tot)) = (t.vram_used_mb, t.vram_total_mb) {
        parts.push(format!("{:.1}/{:.1} GiB VRAM", u as f32 / 1024.0, tot as f32 / 1024.0));
    }
    if let Some(v) = t.core_mhz {
        parts.push(format!("{v} MHz"));
    }
    if let Some(v) = t.fan_pct {
        parts.push(format!("fan {v}%"));
    }
    if !t.limiters.is_empty() {
        parts.push(format!("limited by {}", t.limiters.join(", ")));
    }
    if parts.is_empty() { "no live data".into() } else { parts.join("  ·  ") }
}

// AMD Optimizer
pub fn amd(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(ui, "AMD Optimizer", "Ryzen and Radeon: detection, health checks and the few switches that are safe from user mode.");
    app.banners(ui);
    if app.scan.is_none() {
        loading(ui, "Reading the system");
        return;
    }
    let items: &[(&'static str, &str)] = &[("cpu", "Processor"), ("gpu", "Graphics"), ("checks", "Checks")];
    match tabs(ui, app, Panel::Amd, items, acts) {
        "cpu" => {
            if let Some(v) = app.want("amd.cpu", acts).cloned() {
                status_section(ui, "Processor", &v);
            }
            tweak_section(app, ui, "Switches", "amd", "cpu", acts);
            action_section(app, ui, "Repairs", "amd", "cpu", acts);
        }
        "gpu" => {
            if let Some(v) = app.want("amd.gpu", acts).cloned() {
                status_section(ui, "Radeon", &v);
            }
            if tweak_section(app, ui, "Switches", "amd", "gpu", acts) == 0 {
                callout(ui, TEXT3, "No Radeon switches apply here.");
            }
        }
        _ => {
            if let Some(v) = app.want("amd.checks", acts).cloned() {
                status_section(ui, "Checks", &v);
            }
        }
    }
}

/// A generic `{rows:[{name,detail,state,severity}]}` / `{checks:[…]}` status card.
pub fn status_section(ui: &mut Ui, title: &str, v: &Value) {
    section(
        ui,
        title,
        |_| {},
        |ui| {
            if failed(ui, v) {
                return;
            }
            let rows = if v["rows"].is_array() { list(&v["rows"]) } else { list(&v["checks"]) };
            if rows.is_empty() {
                row(ui, "Nothing to show", "", |_| {});
            }
            for r in rows {
                let name = if r["name"].is_null() { s(&r["label"]) } else { s(&r["name"]) };
                let detail = if r["detail"].is_null() { s(&r["note"]) } else { s(&r["detail"]) };
                let state = if r["state"].is_null() { s(&r["value"]) } else { s(&r["state"]) };
                let sev = match r["ok"].as_bool() {
                    Some(true) => "ok".to_string(),
                    Some(false) => "warn".to_string(),
                    None => s(&r["severity"]),
                };
                row(ui, &name, &detail, |ui| {
                    if !state.is_empty() {
                        tag(ui, &state, severity_color(&sev));
                    }
                });
            }
        },
    );
    ui.add_space(10.0);
}

// Display & Monitors
pub fn display(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    crate::panels::displays::show(app, ui, acts);
}

// MSI / IRQ Affinity
pub fn msi(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header(
        ui,
        "MSI / IRQ Affinity",
        if cfg!(windows) {
            "Message-Signaled Interrupts and interrupt affinity for the GPU and NVMe controllers. Takes effect after a restart; a boot watchdog undoes it if Windows can't start."
        } else {
            "Which CPU cores handle each device's interrupts. Runtime only — a reboot resets it, Restore Points put it back now."
        },
    );
    app.banners(ui);
    #[cfg(windows)]
    if let Some(ac) = app.want("anticheat", acts).cloned()
        && ac["blocked"].as_bool().unwrap_or(true)
    {
        let names: Vec<String> = list(&ac["blocked_anticheat"]).iter().map(s).collect();
        callout(
            ui,
            RED,
            &if names.is_empty() {
                "Blocked: GridLock couldn't confirm this PC is free of kernel anti-cheat, so interrupt changes are withheld (fail closed)."
                    .to_string()
            } else {
                format!(
                    "Blocked: {} detected. Changing interrupt affinity is exactly what kernel anti-cheats flag, so GridLock never does it while one is installed.",
                    names.join(", ")
                )
            },
        );
        ui.add_space(8.0);
    }
    let Some(v) = app.want("irq", acts).cloned() else {
        loading(ui, "Enumerating devices");
        return;
    };
    if failed(ui, &v) {
        return;
    }
    let busy = app.busy.is_some();
    let devices = list(&v["devices"]);
    section(
        ui,
        "Devices",
        |_| {},
        |ui| {
            if devices.is_empty() {
                row(
                    ui,
                    "No supported device found",
                    if cfg!(windows) {
                        "GridLock lists display adapters and NVMe controllers."
                    } else {
                        "GridLock lists GPU, network, NVMe admin, audio and USB interrupts."
                    },
                    |_| {},
                );
            }
            for d in &devices {
                let id = s(&d["lever_id"]);
                let Some(l) = app.lever(&id).cloned() else { continue };
                // The lever's name already says "<kind>: <device>"; don't repeat it.
                let what = format!("{}: {}", s(&d["kind"]), s(&d["desc"]));
                let mut desc = if l.name.contains(&what) { String::new() } else { what };
                if let Some(c) = d["cpus"].as_str() {
                    if !desc.is_empty() {
                        desc.push('\n');
                    }
                    desc.push_str(&format!("Cores now: {c}"));
                }
                if let Some(m) = d["msi"].as_bool() {
                    desc.push_str(if m { " · MSI on" } else { " · MSI off" });
                }
                if let Some(lk) = d["locked"].as_str() {
                    desc.push_str(&format!("\n→ {lk}"));
                }
                if cfg!(windows) {
                    msi_row(app, ui, &l, &desc, busy, acts);
                } else {
                    let l2 = crate::app::LeverView { desc, ..l };
                    let kind = s(&d["kind"]).to_ascii_lowercase();
                    let glyph = if kind.contains("gpu") {
                        crate::icons::MONITOR_PLAY
                    } else if kind.contains("nvme") || kind.contains("disk") || kind.contains("storage") {
                        crate::icons::HARD_DRIVE
                    } else if kind.contains("net") {
                        crate::icons::NETWORK
                    } else if kind.contains("audio") {
                        crate::icons::VOLUME_2
                    } else if kind.contains("usb") {
                        crate::icons::USB
                    } else {
                        crate::icons::CPU
                    };
                    crate::panels::lever_row_with(app, ui, &l2, Some((glyph, TEXT3)), acts);
                }
            }
        },
    );
    ui.add_space(10.0);
    crate::panels::proofrun::section(app, ui, "msi_mode", "MSI Mode", acts);
}

/// Windows: MSI on/off + optional cores, as `msi[:cpus]`.
fn msi_row(app: &GridLockApp, ui: &mut Ui, l: &LeverView, desc: &str, busy: bool, acts: &mut Vec<Action>) {
    let kmsi = format!("{}.msi", l.id);
    let kcpu = format!("{}.cpus", l.id);
    let on = app.draft(&kmsi).map(|v| v == "1").unwrap_or(true);
    let glyph = if l.name.to_ascii_lowercase().contains("nvme") { crate::icons::HARD_DRIVE } else { crate::icons::MONITOR_PLAY };
    let spec = RowSpec { icon: Some((glyph, TEXT3)), name: &l.name, desc, more: more_for_lever(l), ..Default::default() };
    match &l.domain {
        Err(_) => {
            row_with(ui, spec, |ui| {
                tag(ui, "unavailable", RED);
            });
        }
        Ok(gridlock_core::lever::Domain::CpuSet { cpus, current }) => {
            // `.hw-dev` + `.hw-affinity`: MSI switch, then the core chips under the device.
            let cur = app.draft(&kcpu).map(str::to_string).unwrap_or_else(|| current.clone());
            row_stacked(ui, spec, |ui| {
                if switch(ui, on, !busy, "MSI mode").clicked() {
                    acts.push(set_draft(&kmsi, if on { "0".into() } else { "1".into() }));
                }
                ui.label(RichText::new("MSI mode").size(12.0).color(TEXT2));
                ui.add_space(12.0);
                ui.label(RichText::new("Cores").size(12.0).color(TEXT3));
                let mut set: Vec<bool> = vec![false; *cpus as usize];
                if let Ok(list) = gridlock_core::lever::parse_cpu_list(&cur, *cpus) {
                    for c in list {
                        set[c as usize] = true;
                    }
                }
                ui.spacing_mut().item_spacing.x = 4.0;
                for i in 0..set.len() {
                    if chip(ui, &i.to_string(), set[i], !busy).clicked() {
                        set[i] = !set[i];
                        let chosen: Vec<u32> = set.iter().enumerate().filter(|(_, b)| **b).map(|(i, _)| i as u32).collect();
                        acts.push(set_draft(&kcpu, gridlock_core::lever::format_cpu_list(&chosen)));
                    }
                }
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(8.0);
                if ink_button(ui, "Preview & apply", !busy).clicked() {
                    acts.push(Action::PreviewLever(l.id.clone(), format!("{}:{}", u8::from(on), cur)));
                }
                if l.has_snapshot && ghost_button(ui, "Restore", !busy).clicked() {
                    acts.push(Action::OpenRestore(l.id.clone()));
                }
            });
        }
        Ok(_) => {}
    }
}
