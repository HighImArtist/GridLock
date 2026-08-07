//! Panels for the native shell. `fps` is the REFERENCE port — copy its shape.
//!
//! Borrow rule that keeps egui happy: NEVER touch `app` inside a nested egui
//! closure. Capture click intent into a local, let the closure end, THEN mutate
//! `app`. (See `fps.rs`.)
//!
//! Relay integration: each ported panel is its own file here, declared
//! `pub mod <name>;` and exposing
//!   `pub fn render(app: &mut crate::GridLockApp, ui: &mut eframe::egui::Ui)`.
//! The router arm in `main.rs` dispatches to it; unported ids fall back to `stub`.
use crate::theme;
use eframe::egui;

pub mod fps;

pub fn stub(ui: &mut egui::Ui, title: &str) {
    ui.add_space(20.0);
    ui.label(egui::RichText::new(format!("{title} — not yet ported")).color(theme::TEXT2).size(15.0));
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new(
            "Queued for the native rewrite. Follow panels/fps.rs as the reference pattern \
             (see the agent brief), then wire its backend calls in backend.rs.",
        )
        .color(theme::TEXT3),
    );
}
