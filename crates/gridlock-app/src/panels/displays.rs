//! Display & Monitors (legacy `DisplayMonitor.tsx`): Monitors, Dual monitor
//! (topology + primary), HDR and Color tabs. Layout changes come back with a
//! "Keep these display settings?" countdown; unkept changes revert by
//! themselves.

use super::*;
use crate::app::{Action, GridLockApp};
use gridlock_platform::display;

fn job(label: &str, f: impl FnOnce(&gridlock_platform::Platform) -> gridlock_core::protocol::Response + Send + 'static) -> Action {
    Action::Job(label.to_string(), None, Box::new(f))
}

pub fn show(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let v = app.want("displays", acts).cloned();
    let ds = v.as_ref().map(|v| list(&v["displays"])).unwrap_or_default();
    let sub = if !ds.is_empty() {
        ds.iter()
            .enumerate()
            .map(|(i, d)| {
                format!(
                    "Monitor {}: {}×{}@{}Hz{}",
                    i + 1,
                    d["width"],
                    d["height"],
                    d["hz"],
                    if d["primary"] == true { " (primary)" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        v.as_ref().map(|v| s(&v["error"])).filter(|e| !e.is_empty()).unwrap_or_else(|| "Resolution, refresh rate, HDR and color".into())
    };
    page_header(ui, "Display & Monitors", &sub);
    app.banners(ui);
    let Some(v) = v else {
        loading(ui, "Reading the displays");
        return;
    };
    let caps = &v["caps"];
    let can = |k: &str| caps[k].as_bool().unwrap_or(false);
    let busy = app.busy.is_some();
    let tab =
        tabs(ui, app, Panel::Display, &[("monitors", "Per monitor"), ("dual", "Dual monitor"), ("hdr", "HDR"), ("color", "Color")], acts);
    if ds.is_empty() {
        card(ui, |ui| {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No active displays found.").size(12.0).color(TEXT3)));
            ui.add_space(12.0);
            if !s(&v["error"]).is_empty() {
                callout(ui, ORANGE, &s(&v["error"]));
            }
        });
        return;
    }
    match tab {
        "dual" => dual(ui, &ds, busy, can("topology"), can("clone"), can("primary"), acts),
        "hdr" => hdr(ui, &ds, busy, can("hdr"), acts),
        "color" => color(app, ui, &ds, busy, (can("brightness"), can("contrast"), can("gamma")), acts),
        _ => {
            for (i, d) in ds.iter().enumerate() {
                monitor_card(app, ui, i, d, busy, can("mode"), can("primary"), acts);
                ui.add_space(10.0);
            }
        }
    }
}

fn title(i: usize, d: &Value) -> String {
    format!("Monitor {} — {}", i + 1, s(&d["name"]))
}

#[allow(clippy::too_many_arguments)]
fn monitor_card(
    app: &GridLockApp,
    ui: &mut Ui,
    i: usize,
    d: &Value,
    busy: bool,
    can_mode: bool,
    can_primary: bool,
    acts: &mut Vec<Action>,
) {
    let dev = s(&d["device"]);
    let modes: Vec<(u32, u32, u32)> = list(&d["modes"])
        .iter()
        .filter_map(|m| Some((m["w"].as_u64()? as u32, m["h"].as_u64()? as u32, m["hz"].as_u64()? as u32)))
        .collect();
    let (cw, ch, chz) =
        (d["width"].as_u64().unwrap_or(0) as u32, d["height"].as_u64().unwrap_or(0) as u32, d["hz"].as_u64().unwrap_or(0) as u32);
    let mut res: Vec<(u32, u32)> = modes.iter().map(|m| (m.0, m.1)).collect();
    res.sort_by_key(|r| std::cmp::Reverse(r.0 * r.1));
    res.dedup();
    let kres = format!("disp.res.{dev}");
    let khz = format!("disp.hz.{dev}");
    let (w, h) =
        app.draft(&kres).and_then(|r| r.split_once('x')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or((cw, ch));
    let mut rates: Vec<u32> = modes.iter().filter(|m| (m.0, m.1) == (w, h)).map(|m| m.2).collect();
    rates.sort_unstable_by(|a, b| b.cmp(a));
    rates.dedup();
    let hz = app.draft(&khz).and_then(|r| r.parse().ok()).filter(|r| rates.contains(r)).or(rates.first().copied()).unwrap_or(chz);
    let mut hdr = Vec::new();
    let mut tags: Vec<(&str, Color32)> = Vec::new();
    if d["primary"] == true {
        tags.push(("primary", GREEN));
    }
    if d["hdr_supported"] == true {
        tags.push(("hdr capable", TEXT3));
    }
    section_tags(
        ui,
        Some(crate::icons::MONITOR),
        &title(i, d),
        &tags,
        |ui| {
            if d["primary"] != true && can_primary && button(ui, Btn::Quiet, Some(crate::icons::STAR), "Make primary", !busy).clicked() {
                let dev = dev.clone();
                hdr.push(job("changing the primary monitor", move |p| display::set_primary(p, &dev)));
            }
        },
        |ui| {
            kv_strip(
                ui,
                &[
                    ("Device", dev.clone()),
                    ("Current mode", format!("{cw} × {ch} @ {chz} Hz")),
                    ("Position", format!("({}, {})", d["x"], d["y"])),
                ],
            );
            pad(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        field_label(ui, "Resolution", "");
                        egui::ComboBox::from_id_salt(format!("res-{dev}")).width(180.0).selected_text(format!("{w} × {h}")).show_ui(
                            ui,
                            |ui| {
                                for (rw, rh) in &res {
                                    if ui.selectable_label((*rw, *rh) == (w, h), format!("{rw} × {rh}")).clicked() {
                                        acts.push(set_draft(&kres, format!("{rw}x{rh}")));
                                    }
                                }
                            },
                        );
                    });
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        field_label(ui, "Refresh rate", "");
                        egui::ComboBox::from_id_salt(format!("hz-{dev}")).width(180.0).selected_text(format!("{hz} Hz")).show_ui(
                            ui,
                            |ui| {
                                for r in &rates {
                                    if ui.selectable_label(*r == hz, format!("{r} Hz")).clicked() {
                                        acts.push(set_draft(&khz, r.to_string()));
                                    }
                                }
                            },
                        );
                    });
                    ui.with_layout(Layout::left_to_right(Align::Max), |ui| {
                        let same = (w, h, hz) == (cw, ch, chz);
                        if ghost_button(ui, "Apply mode", !busy && can_mode && !same).clicked() {
                            let dev = dev.clone();
                            acts.push(job("changing the display mode", move |p| display::set_mode(p, &dev, w, h, hz)));
                        }
                    });
                });
                if !can_mode {
                    note(ui, "This desktop doesn't let other programs change modes; use its display settings.");
                }
            });
        },
    );
    acts.extend(hdr);
}

fn dual(ui: &mut Ui, ds: &[Value], busy: bool, can_topology: bool, can_clone: bool, can_primary: bool, acts: &mut Vec<Action>) {
    section_full_icon(
        ui,
        crate::icons::COLUMNS_2,
        "Multi-monitor topology",
        if cfg!(windows) { "same as Win+P" } else { "extend, or one screen only" },
        |ui| {
            note(
                ui,
                if ds.len() < 2 {
                    "Only one monitor is connected."
                } else {
                    "Every layout change asks to be kept and reverts by itself after 15 seconds if you don't, so a black screen fixes itself."
                },
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                let ok = !busy && can_topology && ds.len() >= 2;
                for (mode, label, glyph, needs_clone) in [
                    ("extend", "Extend", crate::icons::COLUMNS_2, false),
                    ("clone", "Duplicate", crate::icons::COPY, true),
                    ("internal", "First screen only", crate::icons::MONITOR, false),
                    ("external", "Second screen only", crate::icons::MONITOR, false),
                ] {
                    if button(ui, Btn::Ghost, Some(glyph), label, ok && (!needs_clone || can_clone)).clicked() {
                        acts.push(job("changing the display layout", move |p| display::topology(p, mode)));
                    }
                }
            });
        },
    );
    ui.add_space(10.0);
    section_full_icon(ui, crate::icons::STAR, "Primary monitor", "owns the taskbar, new windows and most game launches", |ui| {
        for (i, d) in ds.iter().enumerate() {
            row_icon(
                ui,
                crate::icons::MONITOR,
                TEXT3,
                &title(i, d),
                &format!("{} · {}×{} @ {} Hz", s(&d["device"]), d["width"], d["height"], d["hz"]),
                |ui| {
                    if d["primary"] == true {
                        tag(ui, "primary", GREEN);
                    } else if ghost_button(ui, "Make primary", !busy && can_primary).clicked() {
                        let dev = s(&d["device"]);
                        acts.push(job("changing the primary monitor", move |p| display::set_primary(p, &dev)));
                    }
                },
            );
        }
    });
}

fn hdr(ui: &mut Ui, ds: &[Value], busy: bool, can_hdr: bool, acts: &mut Vec<Action>) {
    section(
        ui,
        "HDR (high dynamic range)",
        |_| {},
        |ui| {
            for (i, d) in ds.iter().enumerate() {
                let sup = d["hdr_supported"] == true;
                let on = d["hdr_enabled"] == true;
                let state = if !sup {
                    "not supported"
                } else if on {
                    "on"
                } else {
                    "off"
                };
                row_icon(ui, crate::icons::MONITOR, TEXT3, &title(i, d), &s(&d["device"]), |ui| {
                    if switch(ui, on, !busy && sup && can_hdr, &format!("HDR for monitor {}: {state}", i + 1)).clicked() {
                        let dev = s(&d["device"]);
                        acts.push(job("switching HDR", move |p| display::set_hdr(p, &dev, !on)));
                    }
                    tag(ui, state, if on { GREEN } else { TEXT3 });
                });
            }
            pad(ui, |ui| {
                note(
                    ui,
                    if cfg!(windows) {
                        "The same switch as Settings → Display → HDR, for monitors whose driver reports HDR capability. SDR content may look washed out with HDR on; that's normal."
                    } else if can_hdr {
                        "The same switch as System Settings → Display → HDR, for monitors KDE reports as HDR-capable. SDR content may look washed out with HDR on; that's normal."
                    } else {
                        "HDR switching needs KDE Plasma 6 on Wayland; other desktops set it in their own display settings."
                    },
                );
            });
        },
    );
}

fn color(app: &GridLockApp, ui: &mut Ui, ds: &[Value], busy: bool, can: (bool, bool, bool), acts: &mut Vec<Action>) {
    let (can_b, can_c, can_g) = can;
    callout(
        ui,
        accent(),
        if cfg!(windows) {
            "Software gamma LUT through the GPU's gamma ramp — non-destructive: Reset or a reboot restores neutral color. Gamma below 1.0 brightens shadows, above 1.0 deepens them."
        } else if can_g {
            "Software brightness and gamma through RandR — non-destructive: Reset or a new session restores neutral color. Gamma below 1.0 brightens shadows, above 1.0 deepens them. Contrast isn't available on X11."
        } else {
            "KDE Plasma controls color itself: GridLock can set each screen's brightness. Gamma and contrast curves aren't open to other programs on Wayland."
        },
    );
    ui.add_space(8.0);
    for (i, d) in ds.iter().enumerate() {
        let dev = s(&d["device"]);
        let get = |k: &str, def: f64| app.draft(&format!("disp.{k}.{dev}")).and_then(|v| v.parse::<f64>().ok()).unwrap_or(def);
        let start_b = d["brightness"].as_u64().map(|b| b as f64).unwrap_or(100.0);
        let (b0, c0, g0) = (get("b", start_b), get("c", 100.0), get("g", 100.0));
        let (mut bi, mut ci, mut gi) = (b0.round() as i64, c0.round() as i64, g0.round() as i64);
        let mut hdr = Vec::new();
        section_icon(
            ui,
            Some(crate::icons::PALETTE),
            &title(i, d),
            |ui| {
                if button(ui, Btn::Quiet, Some(crate::icons::ROTATE_CCW), "Reset neutral", !busy && (can_b || can_g)).clicked() {
                    let dev = dev.clone();
                    hdr.push(job("resetting color", move |p| display::color_reset(p, &dev)));
                }
            },
            |ui| {
                let max_b = if can_g || cfg!(windows) { 150 } else { 100 };
                slider_strip(
                    ui,
                    &mut [
                        SliderCell::new("Brightness", &mut bi, 50, max_b, 1, "%").enabled(can_b),
                        SliderCell::new("Contrast", &mut ci, 50, 150, 1, "%").enabled(can_c),
                        SliderCell::new("Gamma", &mut gi, 60, 160, 1, "").fmt(|v| format!("{:.2}", v as f64 / 100.0)).enabled(can_g),
                    ],
                );
                pad(ui, |ui| {
                    ui.add_space(6.0);
                    let (b, c, g) = (bi as f64, ci as f64, gi as f64);
                    if button(ui, Btn::Ghost, Some(crate::icons::CHECK), "Apply color", !busy && (can_b || can_g)).clicked() {
                        let dev = dev.clone();
                        acts.push(job("applying color", move |p| display::set_color(p, &dev, b as u32, c as u32, g / 100.0)));
                    }
                });
            },
        );
        let (b, c, g) = (bi as f64, ci as f64, gi as f64);
        for (k, v, old) in [("b", b, b0.round()), ("c", c, c0.round()), ("g", g, g0.round())] {
            if v != old {
                acts.push(set_draft(&format!("disp.{k}.{dev}"), format!("{v}")));
            }
        }
        acts.extend(hdr);
        ui.add_space(10.0);
    }
}
