//! DESIGN.md tokens as egui style: a graphite instrument panel, depth from
//! surfaces (no shadows except on floating things), one accent, state as
//! mono text, short colour-only transitions.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x0e);
pub const BG2: Color32 = Color32::from_rgb(0x11, 0x12, 0x15);
pub const BG3: Color32 = Color32::from_rgb(0x15, 0x16, 0x1a);
pub const BG4: Color32 = Color32::from_rgb(0x1b, 0x1d, 0x22);
pub const BG5: Color32 = Color32::from_rgb(0x23, 0x25, 0x2b);
pub const BORDER: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // rgba(255,255,255,.07)
pub const BORDER2: Color32 = Color32::from_rgba_premultiplied(31, 31, 31, 31); // rgba(255,255,255,.12)
pub const TEXT: Color32 = Color32::from_rgb(0xe7, 0xe8, 0xeb);
pub const TEXT2: Color32 = Color32::from_rgb(0xa9, 0xad, 0xb6);
pub const TEXT3: Color32 = Color32::from_rgb(0x7c, 0x81, 0x8b);
pub const TEXT4: Color32 = Color32::from_rgb(0x5b, 0x5f, 0x68);
pub const DEFAULT_ACCENT: Color32 = Color32::from_rgb(0x6e, 0xa8, 0xfe);

static ACCENT_RGB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x6e_a8_fe);

/// The one accent colour (Theme Builder changes it at runtime).
pub fn accent() -> Color32 {
    let v = ACCENT_RGB.load(std::sync::atomic::Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn set_accent(c: Color32) {
    ACCENT_RGB.store((u32::from(c.r()) << 16) | (u32::from(c.g()) << 8) | u32::from(c.b()), std::sync::atomic::Ordering::Relaxed);
}

/// Theme Builder presets (legacy `theme.ts`).
pub const PRESETS: &[(&str, &str)] = &[
    ("Signal Blue", "#6ea8fe"),
    ("Teal", "#4fc1b6"),
    ("Lime", "#9ccc65"),
    ("Amber", "#e8b04b"),
    ("Coral", "#f08a6c"),
    ("Rose", "#ef7aa1"),
    ("Violet", "#a99bf5"),
    ("Steel", "#a3b1c6"),
];

pub fn parse_hex(hex: &str) -> Option<Color32> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Where the accent is remembered (per user).
fn theme_file() -> Option<std::path::PathBuf> {
    gridlock_platform::user_config_dir().map(|d| d.join("theme.json"))
}

/// Load the saved accent (ignored when missing or malformed).
pub fn load_accent() {
    if let Some(c) = theme_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["accent"].as_str().and_then(parse_hex))
    {
        set_accent(c);
    }
}

pub fn save_accent(c: Color32) -> Result<(), String> {
    let f = theme_file().ok_or("no config folder")?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "accent": to_hex(c) }).to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
}
pub const GREEN: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
pub const ORANGE: Color32 = Color32::from_rgb(0xe0, 0xa6, 0x3c);
pub const RED: Color32 = Color32::from_rgb(0xef, 0x6b, 0x63);

pub const R_SM: u8 = 4;
pub const R: u8 = 6;
pub const R_LG: u8 = 8;

/// Native UI fonts when present (Segoe UI / Cascadia Mono on Windows, Noto
/// Sans / DejaVu Sans Mono on Linux); egui's bundled fonts otherwise.
fn load_system_fonts(fonts: &mut FontDefinitions) {
    #[cfg(windows)]
    let (ui, symbols, mono): (&[&str], &[&str], &[&str]) = (
        &["C:\\Windows\\Fonts\\SegUIVar.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"],
        &["C:\\Windows\\Fonts\\seguisym.ttf"],
        &["C:\\Windows\\Fonts\\CascadiaMono.ttf", "C:\\Windows\\Fonts\\consola.ttf"],
    );
    #[cfg(not(windows))]
    let (ui, symbols, mono): (&[&str], &[&str], &[&str]) = (
        &[
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        // Arrows and symbols Noto Sans lacks (→ ↓ ↑).
        &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf"],
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/hack/Hack-Regular.ttf",
        ],
    );
    let mut add = |paths: &[&str], name: &str, family: FontFamily, at: usize| {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            let list = fonts.families.entry(family).or_default();
            list.insert(at.min(list.len()), name.to_string());
        }
    };
    add(ui, "system-ui", FontFamily::Proportional, 0);
    add(symbols, "system-symbols", FontFamily::Proportional, 1);
    add(mono, "system-mono", FontFamily::Monospace, 0);
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    load_system_fonts(&mut fonts);
    ctx.set_fonts(fonts);
    apply_visuals(ctx);
}

/// Colours and spacing (re-run when the accent changes).
pub fn apply_visuals(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG3;
    v.extreme_bg_color = BG4; // text inputs
    v.text_edit_bg_color = Some(BG4);
    v.faint_bg_color = BG3;
    v.code_bg_color = BG4;
    v.window_stroke = Stroke::new(1.0, BORDER2);
    v.window_corner_radius = CornerRadius::same(R_LG);
    v.menu_corner_radius = CornerRadius::same(R);
    v.hyperlink_color = accent();
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    v.selection.bg_fill = accent().gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, accent());
    v.override_text_color = None;
    let w = &mut v.widgets;
    for (wv, fill, fg) in [
        (&mut w.noninteractive, BG3, TEXT2),
        (&mut w.inactive, BG4, TEXT),
        (&mut w.hovered, BG5, TEXT),
        (&mut w.active, BG5, TEXT),
        (&mut w.open, BG5, TEXT),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.fg_stroke = Stroke::new(1.0, fg);
        wv.corner_radius = CornerRadius::same(R_SM);
        wv.expansion = 0.0; // no hover lift
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER2);
    w.hovered.bg_stroke = Stroke::new(1.0, BORDER2);
    w.active.bg_stroke = Stroke::new(1.0, accent());
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.animation_time = 0.14;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Heading, FontId::proportional(18.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
    });
}
