//! Game Profiles: settings bound to one game instead of the whole PC.
//! Linux: Steam and Heroic games with four per-game options. Windows: two
//! per-program registry settings for the game's `.exe`.

use super::*;

pub fn page(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    page_header_actions(
        ui,
        "Game Profiles",
        "Settings that belong to one game instead of the whole PC. Each one says what tests show for it.",
        |ui| {
            if button(ui, Btn::Ghost, Some(crate::icons::REFRESH_CW), "Refresh", app.busy.is_none()).clicked() {
                acts.push(Action::Refresh("games".into()));
                acts.push(Action::Rescan);
            }
        },
    );
    app.banners(ui);
    #[cfg(target_os = "linux")]
    linux(app, ui, acts);
    #[cfg(windows)]
    windows(app, ui, acts);
}

/// The evidence tag colour: green only for a measured gain.
fn level_tone(level: gridlock_platform::evidence::Level) -> Color32 {
    if level == gridlock_platform::evidence::Level::Measured { GREEN } else { TEXT3 }
}

#[cfg(target_os = "linux")]
fn linux(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let Some(data) = app.want("games", acts).cloned() else {
        loading(ui, "Looking for Steam and Heroic games");
        return;
    };
    let busy = app.busy.is_some();

    pc_card(app, ui, &data, acts);
    ui.add_space(10.0);

    let launchers = data["report"]["launchers"].as_array().cloned().unwrap_or_default();
    let games = data["report"]["games"].as_array().cloned().unwrap_or_default();
    if launchers.is_empty() {
        section(ui, "Games", |_| {}, |ui| empty(ui, "No Steam or Heroic installation found in your home folder."));
        return;
    }
    launchers_card(ui, &launchers);
    ui.add_space(10.0);

    games_card(app, ui, &games, busy, acts);
    ui.add_space(10.0);
    options_card(ui);
}

#[cfg(target_os = "linux")]
fn pc_card(app: &GridLockApp, ui: &mut Ui, data: &Value, acts: &mut Vec<Action>) {
    let busy = app.busy.is_some();
    let helper_ok = app.scan.as_ref().is_some_and(|s| s.helper.is_ok());
    // What this PC has, with the two installs GridLock can do.
    let checks = app.scan.as_ref().map(|s| s.gaming.clone()).unwrap_or_default();
    section_icon(
        ui,
        Some(crate::icons::CLIPBOARD_CHECK),
        "What this PC has",
        |_| {},
        |ui| {
            check_rows(ui, &checks);
            for (pkg, label, have) in [("gamemode", "GameMode", "host_gamemode"), ("mangohud", "MangoHud", "host_mangohud")] {
                if data["facts"][have] == true {
                    continue;
                }
                row_with(
                    ui,
                    RowSpec {
                        name: &format!("Install {label}"),
                        desc: &format!(
                            "Installs the package {pkg} from your distribution's own source (apt). Remove it again with your package manager."
                        ),
                        more: more_for(&format!("linux.gaming.install.{pkg}")),
                        ..Default::default()
                    },
                    |ui| {
                        if button(ui, Btn::Ghost, Some(crate::icons::DOWNLOAD), "Install", !busy && helper_ok).clicked() {
                            acts.push(Action::AskAction("linux.gaming.install".into(), Some(pkg.to_string())));
                        }
                        tag(ui, "admin", TEXT3);
                    },
                );
            }
            if let Some(group) = data["facts"]["gamemode_missing_group"].as_str() {
                row_with(
                    ui,
                    RowSpec {
                        name: "Let GameMode set the processor speed",
                        desc: &format!(
                            "GameMode is installed, but only members of the group {group} may change the processor's speed setting, and your account is not one. This adds your account to that group. Undo it with: sudo gpasswd -d $USER {group}"
                        ),
                        more: more_for("linux.gaming.gamemode-group"),
                        ..Default::default()
                    },
                    |ui| {
                        if button(ui, Btn::Ghost, Some(crate::icons::PLUS), "Add me", !busy && helper_ok).clicked() {
                            acts.push(Action::AskAction("linux.gaming.gamemode-group".into(), None));
                        }
                        tag(ui, "admin", TEXT3);
                    },
                );
            }
        },
    );
}

#[cfg(target_os = "linux")]
fn launchers_card(ui: &mut Ui, launchers: &[Value]) {
    section(
        ui,
        "Launchers",
        |_| {},
        |ui| {
            for l in launchers {
                let n = l["games"].as_u64().unwrap_or(0);
                let mut desc = s(&l["path"]);
                let note = s(&l["note"]);
                if !note.is_empty() {
                    desc.push_str(&format!("\n{note}"));
                }
                row(ui, &s(&l["name"]), &desc, |ui| {
                    if l["running"] == true {
                        tag(ui, "open", ORANGE);
                    } else {
                        tag(ui, "closed", TEXT3);
                    }
                    meta(ui, &format!("{n} game{}", if n == 1 { "" } else { "s" }));
                });
            }
            if launchers.iter().any(|l| l["running"] == true) {
                card_sub(
                    ui,
                    "A launcher that is open keeps its settings in memory and writes them back later, so GridLock only changes a game while its launcher is closed.",
                );
            }
        },
    );
}

#[cfg(target_os = "linux")]
fn games_card(app: &GridLockApp, ui: &mut Ui, games: &[Value], busy: bool, acts: &mut Vec<Action>) {
    let filter = app.draft("games.filter").unwrap_or("").to_string();
    let open = app.draft("games.open").unwrap_or("").to_string();
    let needle = filter.to_lowercase();
    let shown: Vec<&Value> = games.iter().filter(|g| needle.is_empty() || s(&g["title"]).to_lowercase().contains(&needle)).collect();
    let mut new_filter = None;
    section(
        ui,
        "Games",
        |ui| {
            let mut f = filter.clone();
            if games.len() > 8 && input(ui, &mut f, "Search", 180.0).changed() {
                new_filter = Some(f);
            }
            meta(ui, &format!("{} game{}", games.len(), if games.len() == 1 { "" } else { "s" }));
        },
        |ui| {
            if games.is_empty() {
                empty(ui, "No installed games found.");
            } else if shown.is_empty() {
                empty(ui, "No game matches the search.");
            }
            for g in &shown {
                game(ui, g, open == s(&g["key"]), busy, acts);
            }
        },
    );
    if let Some(f) = new_filter {
        acts.push(set_draft("games.filter", f));
    }
}

/// What each per-game switch does and what is known about it.
#[cfg(target_os = "linux")]
fn options_card(ui: &mut Ui) {
    use gridlock_platform::games::OPTIONS;
    section_icon(
        ui,
        Some(crate::icons::INFO),
        "The options",
        |_| {},
        |ui| {
            card_sub(ui, "What each per-game switch does and what is known about it.");
            for o in OPTIONS {
                row_with(
                    ui,
                    RowSpec {
                        name: o.label,
                        desc: &format!("{}\nTested: {} ({})", o.desc, o.finding, o.source),
                        tags: vec![(o.tag.to_string(), level_tone(o.level))],
                        more: more_for(&format!("game.{}", o.id)),
                        ..Default::default()
                    },
                    |_| {},
                );
            }
        },
    );
}

/// One game: a summary line, and its options when opened.
#[cfg(target_os = "linux")]
fn game(ui: &mut Ui, g: &Value, open: bool, busy: bool, acts: &mut Vec<Action>) {
    use gridlock_platform::games;
    let key = s(&g["key"]);
    let title = s(&g["title"]);
    let options = g["options"].as_array().cloned().unwrap_or_default();
    let on: Vec<&str> =
        options.iter().filter(|o| o["on"] == true).filter_map(|o| games::option(o["id"].as_str()?)).map(|o| o.label).collect();
    let locked = g["locked"].as_str().map(str::to_string);
    let summary = if on.is_empty() { "Nothing switched on".to_string() } else { format!("On: {}", on.join(", ")) };
    row_with(
        ui,
        RowSpec {
            icon: Some((crate::icons::GAMEPAD_2, TEXT3)),
            name: &title,
            desc: &summary,
            tags: vec![(s(&g["launcher"]), TEXT3), (s(&g["runner"]), TEXT3)],
            ..Default::default()
        },
        |ui| {
            let (glyph, label) = if open { (crate::icons::CHEVRON_UP, "Close") } else { (crate::icons::CHEVRON_DOWN, "Options") };
            if button(ui, Btn::Ghost, Some(glyph), label, true).clicked() {
                acts.push(set_draft("games.open", if open { String::new() } else { key.clone() }));
            }
        },
    );
    if !open {
        return;
    }
    if let Some(launch) = g["launch"].as_str() {
        pad(ui, |ui| {
            kv(ui, "Launch options now", if launch.is_empty() { "none" } else { launch });
        });
    }
    if let Some(why) = &locked {
        pad(ui, |ui| callout_glyph(ui, crate::icons::LOCK, ORANGE, "Can't be changed right now.", why));
    }
    for o in &options {
        let Some(info) = o["id"].as_str().and_then(games::option) else { continue };
        let is_on = o["on"] == true;
        let blocked = o["blocked"].as_str();
        let preview = o["preview"].as_str();
        let mut desc = info.desc.to_string();
        match (blocked, is_on) {
            (Some(why), true) => desc.push_str(&format!("\n→ On, but it does nothing here: {why}")),
            (Some(why), false) => desc.push_str(&format!("\n→ {why}")),
            _ => {}
        }
        let mut tags = vec![(info.tag.to_string(), level_tone(info.level))];
        if blocked.is_some() {
            tags.push(("not available".to_string(), ORANGE));
        }
        row_with(
            ui,
            RowSpec { name: info.label, desc: &desc, tags, more: more_for(&format!("game.{}", info.id)), ..Default::default() },
            |ui| {
                // Switching off is always allowed; switching on needs the tool.
                let can = !busy && locked.is_none() && (is_on || blocked.is_none());
                if switch(ui, is_on, can, info.label).clicked() {
                    let (key, id, title) = (key.clone(), info.id, title.clone());
                    acts.push(Action::Job(format!("changing {title}"), None, Box::new(move |p| games::set_option(p, &key, id, !is_on))));
                }
                // Steam is open: hand over the text to paste into Steam instead.
                if locked.is_some()
                    && (is_on || blocked.is_none())
                    && let Some(text) = preview
                    && button(ui, Btn::Quiet, Some(crate::icons::COPY), "Copy launch options", true)
                        .on_hover_text(if text.is_empty() { "(empty: clears the launch options)" } else { text })
                        .clicked()
                {
                    ui.ctx().copy_text(text.to_string());
                }
            },
        );
    }
}

#[cfg(windows)]
fn windows(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    use gridlock_platform::{nvcpl, winprofile};
    let picked = take_pick(app, "gameprofile");
    let choosing = picking(app, "gameprofile");
    let busy = app.busy.is_some();
    let cur = picked.clone().or_else(|| app.draft("gameprofile.path").map(str::to_string)).unwrap_or_default();
    let mut path = cur.clone();
    section_icon(
        ui,
        Some(crate::icons::GAMEPAD_2),
        "Choose the game",
        |_| {},
        |ui| {
            pad(ui, |ui| {
                note(
                    ui,
                    "Pick the game's own .exe (not its launcher). Both settings below are stored by Windows for that program only, and each change is saved to Restore Points first.",
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut path)
                            .hint_text("C:\\Games\\game.exe")
                            .desired_width((ui.available_width() - 100.0).clamp(160.0, 520.0))
                            .font(egui::TextStyle::Monospace),
                    );
                    if button(ui, Btn::Ghost, Some(crate::icons::FOLDER_OPEN), "Browse…", !choosing).clicked() {
                        acts.push(pick_file("gameprofile", "Choose the game", &[("Programs", &["exe"])]));
                    }
                });
                if !path.trim().is_empty() && !nvcpl::valid_exe_path(&path) {
                    note(ui, "Enter the full path to an .exe (like C:\\Games\\game.exe).");
                }
            });
        },
    );
    if path != cur || picked.is_some() {
        acts.push(set_draft("gameprofile.path", path.clone()));
    }
    ui.add_space(10.0);
    let ok = nvcpl::valid_exe_path(&path);
    let path = path.trim().to_string();
    // The state belongs to one path; read it again when the path changes.
    let state = app.data.get("winprofile").filter(|v| v["path"] == path.as_str()).cloned();
    if ok && state.is_none() && !app.loading("winprofile") {
        let p2 = path.clone();
        acts.push(Action::Load("winprofile".into(), Box::new(move |p| winprofile::state(p, &p2))));
    }
    let fso_off = state.as_ref().is_some_and(|v| v["fso_off"] == true);
    let gpu = state.as_ref().map(|v| s(&v["gpu"])).unwrap_or_default();
    section_icon(
        ui,
        Some(crate::icons::SLIDERS_HORIZONTAL),
        "Settings for this game",
        |_| {},
        |ui| {
            for (id, label, level, finding, source) in winprofile::SETTINGS {
                let desc = format!("Tested: {finding} ({source})");
                let tags = vec![(level.label().to_string(), level_tone(*level))];
                row_with(
                    ui,
                    RowSpec { name: label, desc: &desc, tags, more: more_for(&format!("gameprofile.{id}")), ..Default::default() },
                    |ui| match *id {
                        "fso" => {
                            if switch(ui, fso_off, ok && !busy && state.is_some(), "Off for this game").clicked() {
                                let p2 = path.clone();
                                acts.push(Action::Job(
                                    "changing fullscreen optimizations".into(),
                                    None,
                                    Box::new(move |p| winprofile::set_fso(p, &p2, !fso_off)),
                                ));
                            }
                            tag(ui, if fso_off { "off for this game" } else { "windows default" }, if fso_off { accent() } else { TEXT3 });
                        }
                        _ => {
                            for (text, pref) in [("Windows decides", "0"), ("Power saving", "1"), ("High performance", "2")] {
                                let active = gpu == pref || (pref == "0" && gpu.is_empty());
                                if chip(ui, text, active, ok && !busy && state.is_some()).clicked() && !active {
                                    let p2 = path.clone();
                                    acts.push(Action::Job(
                                        "setting the graphics card for this game".into(),
                                        None,
                                        Box::new(move |p| nvcpl::set_gpu_pref(p, &p2, pref)),
                                    ));
                                }
                            }
                        }
                    },
                );
            }
            if !ok {
                card_sub(ui, "Choose a game above to see and change its settings.");
            }
        },
    );
    ui.add_space(10.0);
    let (nvidia, amd) = (app.visible(Panel::Nvidia), app.visible(Panel::Amd));
    if !nvidia && !amd {
        return;
    }
    section_full_icon(ui, crate::icons::INFO, "Where the other per-game settings are", "", |ui| {
        if nvidia {
            row(
                ui,
                "Graphics driver settings",
                "Low latency mode, power mode, shader cache and the rest of the driver's 3D settings are on NVIDIA Optimizer.",
                |ui| {
                    if ghost_button(ui, "Open", true).clicked() {
                        acts.push(Action::Nav(Panel::Nvidia));
                    }
                },
            );
        }
        if amd {
            row(
                ui,
                "3D V-Cache per game",
                "On Ryzen X3D processors with two chip halves, the per-game cache or frequency preference is on AMD Optimizer.",
                |ui| {
                    if ghost_button(ui, "Open", true).clicked() {
                        acts.push(Action::Nav(Panel::Amd));
                    }
                },
            );
        }
    });
}
