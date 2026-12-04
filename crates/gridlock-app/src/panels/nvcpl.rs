//! NVIDIA Optimizer → Control Panel and GPU selector tabs (legacy
//! `NvidiaOptimizer.tsx`): the driver's real 3D settings (Windows: NVAPI
//! global profile; Linux: GridLock's global application profile), each a
//! lever with a fixed option list that goes through preview → snapshot →
//! apply, and the per-app GPU preference.

use super::*;
use crate::app::{Action, GridLockApp};
use eframe::egui::{Frame, Margin};
use gridlock_platform::nvcpl;

fn pad<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui)
        })
        .inner
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(TEXT3));
}

pub fn show(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let levers: Vec<LeverView> = levers_at(app, "nvidia", "cpl").into_iter().cloned().collect();
    if levers.is_empty() {
        callout(
            ui,
            TEXT3,
            if cfg!(windows) {
                "NVAPI unavailable — an NVIDIA GPU + driver is required for Control Panel settings."
            } else {
                "The NVIDIA proprietary driver isn't loaded, so there are no driver profile settings to change."
            },
        );
        return;
    }
    if cfg!(windows) {
        let one: Vec<TweakView> = tweaks_at(app, "nvidia", "cpl_oneclick").into_iter().cloned().collect();
        if !one.is_empty() {
            section(
                ui,
                "One-click performance",
                |_| {},
                |ui| {
                    for t in &one {
                        tweak_row(app, ui, t, acts);
                    }
                },
            );
            ui.add_space(10.0);
        }
    }
    let (main, ogl): (Vec<&LeverView>, Vec<&LeverView>) = if cfg!(windows) {
        levers.iter().partition(|l| setting_of(l).is_some_and(|s| !s.ogl_only))
    } else {
        (levers.iter().collect(), Vec::new())
    };
    section(
        ui,
        "3D settings",
        |ui| {
            ui.label(
                RichText::new(if cfg!(windows) { "NVAPI · global profile" } else { "application profile · every app" })
                    .size(11.0)
                    .color(TEXT4),
            );
        },
        |ui| {
            if !cfg!(windows) {
                pad(ui, |ui| {
                    note(
                        ui,
                        "GridLock keeps one profile, \"GridLock\", in ~/.nv/nvidia-application-profiles-rc and matches it to every program. Your own profiles in that file are left alone. NVIDIA's Linux driver reads these keys in its OpenGL driver: they change OpenGL games and apps; Vulkan games, including Proton/DXVK titles, mostly ignore them. A change applies to programs started afterwards.",
                    );
                });
                hairline(ui);
            }
            for l in &main {
                cpl_row(app, ui, l, acts);
            }
            if !ogl.is_empty() {
                pad(ui, |ui| {
                    ui.label(RichText::new("OpenGL-only settings").strong().color(TEXT));
                    note(
                        ui,
                        "Only the OpenGL driver reads these — they do nothing for DirectX 11/12 or Vulkan games. Triple buffering also needs OpenGL V-Sync on. Use them for OpenGL titles (Minecraft Java, emulators, older games).",
                    );
                });
                hairline(ui);
                for l in &ogl {
                    cpl_row(app, ui, l, acts);
                }
            }
            pad(ui, |ui| {
                note(
                    ui,
                    if cfg!(windows) {
                        "The real Control Panel 3D settings, read and written through NVIDIA's driver API — not registry guesses. Options tagged \"perf\" favour performance. Each change is saved to Restore Points first."
                    } else {
                        "Written to NVIDIA's documented application-profile keys, not environment hacks. Options tagged \"perf\" favour performance. Each change is saved to Restore Points first."
                    },
                );
            });
        },
    );
}

fn setting_of(l: &LeverView) -> Option<&'static nvcpl::Setting> {
    nvcpl::setting(l.id.rsplit('.').next().unwrap_or(""))
}

fn cpl_row(app: &GridLockApp, ui: &mut Ui, l: &LeverView, acts: &mut Vec<Action>) {
    let Some(s) = setting_of(l) else { return };
    let busy = app.busy.is_some();
    let helper = app.scan.as_ref().map(|x| x.helper.clone()).unwrap_or(Ok(()));
    let needs_helper = l.privilege == Privilege::Admin && helper.is_err();
    let (current, refused) = match &l.domain {
        Ok(Domain::Choice { current, .. }) => (current.clone(), None),
        Ok(_) => (None, None),
        Err(r) => (None, refusal_state(r).3),
    };
    let mut desc = s.desc.to_string();
    if let Some(r) = &refused {
        desc.push_str("\n→ ");
        desc.push_str(r);
    }
    Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let right_w = 300.0_f32.min(ui.available_width() * 0.45);
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - right_w - 12.0).max(160.0));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(s.name).color(TEXT));
                    tag(ui, s.perf_label, TEXT3);
                    if s.ogl_only && cfg!(windows) {
                        tag(ui, "opengl only", ORANGE).on_hover_text("Only affects OpenGL apps — no effect on DirectX or Vulkan games");
                    }
                });
                ui.label(RichText::new(desc).size(12.0).color(TEXT3));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let known = current.as_ref().is_none_or(|c| s.options.iter().any(|o| o.value == c));
                let shown = match &current {
                    None => "Driver default".to_string(),
                    Some(c) => {
                        s.options.iter().find(|o| o.value == c).map(|o| o.label.to_string()).unwrap_or_else(|| format!("Custom ({c})"))
                    }
                };
                let enabled = !busy && !needs_helper && refused.is_none();
                let mut pick: Option<String> = None;
                ui.add_enabled_ui(enabled, |ui| {
                    egui::ComboBox::from_id_salt(("nvcpl", &l.id))
                        .selected_text(&shown)
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(current.is_none(), "Driver default").clicked() && current.is_some() {
                                pick = Some("default".into());
                            }
                            if !known && let Some(c) = &current {
                                let _ = ui.selectable_label(true, format!("Custom ({c})"));
                            }
                            for o in s.options {
                                let label = if o.perf { format!("{}  · perf", o.label) } else { o.label.to_string() };
                                if ui.selectable_label(current.as_deref() == Some(o.value), label).clicked()
                                    && current.as_deref() != Some(o.value)
                                {
                                    pick = Some(o.value.to_string());
                                }
                            }
                        })
                        .response
                        .on_hover_text(if needs_helper { helper.clone().err().unwrap_or_default() } else { String::new() });
                });
                if let Some(v) = pick {
                    // Back to the driver default: put GridLock's saved original
                    // back when there is one, otherwise remove the setting.
                    acts.push(if v == "default" && l.has_snapshot {
                        Action::OpenRestore(l.id.clone())
                    } else {
                        Action::PreviewLever(l.id.clone(), v)
                    });
                }
                ui.add_space(6.0);
                if l.has_snapshot {
                    if ghost_button(ui, "Restore", !busy).clicked() {
                        acts.push(Action::OpenRestore(l.id.clone()));
                    }
                    ui.add_space(4.0);
                }
                tag(ui, if current.is_none() { "default" } else { "set" }, if current.is_none() { TEXT3 } else { accent() });
            });
        });
    });
    hairline(ui);
}

pub fn gpu_selector(app: &mut GridLockApp, ui: &mut Ui, acts: &mut Vec<Action>) {
    let gpus = app.scan.as_ref().map(|s| s.gpus.clone()).unwrap_or_default();
    section(
        ui,
        "Detected GPUs",
        |_| {},
        |ui| {
            if gpus.is_empty() {
                pad(ui, |ui| note(ui, "No GPU detected."));
            }
            for g in &gpus {
                row(ui, &g.name, g.vendor.label(), |ui| {
                    ui.label(
                        RichText::new(
                            g.vram_total_mb.map(|v| format!("{} GB VRAM", (v as f64 / 1024.0).round())).unwrap_or_else(|| "—".into()),
                        )
                        .monospace()
                        .color(TEXT2),
                    );
                });
            }
        },
    );
    ui.add_space(10.0);
    let busy = app.busy.is_some();
    section(
        ui,
        "Per-app GPU preference",
        |_| {},
        |ui| {
            pad(ui, |ui| {
                if !cfg!(windows) {
                    note(
                        ui,
                        "On Linux the GPU is chosen per launch, not stored per program. With one GPU there is nothing to choose. On a hybrid laptop: in KDE right-click the app → \"Run using dedicated graphics card\" (or set PrefersNonDefaultGPU=true in its .desktop entry); in Steam use the launch option `__NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia %command%` (or `prime-run %command%` where installed).",
                    );
                    return;
                }
                note(
                    ui,
                    "Pin an app to the high-performance or power-saving GPU — the same DirectX\\UserGpuPreferences switch Windows' Graphics settings page writes. Each change is saved to Restore Points first.",
                );
                ui.add_space(6.0);
                let cur = app.draft("gpupref.path").unwrap_or("").to_string();
                let mut path = cur.clone();
                ui.add(
                    egui::TextEdit::singleline(&mut path)
                        .hint_text("C:\\Games\\game.exe")
                        .desired_width(ui.available_width().min(520.0))
                        .font(egui::TextStyle::Monospace),
                );
                if path != cur {
                    acts.push(set_draft("gpupref.path", path.clone()));
                }
                let ok = nvcpl::valid_exe_path(&path);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (label, pref) in [("High performance", "2"), ("Power saving", "1"), ("System default", "0")] {
                        let b = if pref == "0" { ghost_button(ui, label, ok && !busy) } else { ink_button(ui, label, ok && !busy) };
                        if b.clicked() {
                            let p = path.clone();
                            acts.push(Action::Job(
                                "setting the GPU preference".into(),
                                None,
                                Box::new(move |pl| nvcpl::set_gpu_pref(pl, &p, pref)),
                            ));
                        }
                    }
                });
                if !path.trim().is_empty() && !ok {
                    note(ui, "Enter the full path to an .exe (like C:\\Games\\game.exe).");
                }
            });
        },
    );
}
