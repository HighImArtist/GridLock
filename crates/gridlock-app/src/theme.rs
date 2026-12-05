//! DESIGN.md tokens as egui style: the old Tauri app's graphite instrument
//! panel (styles/system.css) — the same surfaces, hairlines, type and accent
//! on Windows and Linux. Depth from surfaces, shadows only on floating things,
//! one accent, state as mono text, short colour-only transitions.

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Stroke, TextStyle, Visuals};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x0e);
pub const BG2: Color32 = Color32::from_rgb(0x11, 0x12, 0x15);
pub const BG3: Color32 = Color32::from_rgb(0x15, 0x16, 0x1a);
pub const BG4: Color32 = Color32::from_rgb(0x1b, 0x1d, 0x22);
pub const BG5: Color32 = Color32::from_rgb(0x23, 0x25, 0x2b);
/// rgba(255,255,255,.03) — row hover.
pub const SURFACE: Color32 = Color32::from_rgba_premultiplied(8, 8, 8, 8);
/// rgba(255,255,255,.055) — nav hover, quiet-button hover.
pub const SURFACE2: Color32 = Color32::from_rgba_premultiplied(14, 14, 14, 14);
pub const BORDER: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18); // rgba(255,255,255,.07)
pub const BORDER2: Color32 = Color32::from_rgba_premultiplied(31, 31, 31, 31); // rgba(255,255,255,.12)
pub const TEXT: Color32 = Color32::from_rgb(0xe7, 0xe8, 0xeb);
pub const TEXT2: Color32 = Color32::from_rgb(0xa9, 0xad, 0xb6);
pub const TEXT3: Color32 = Color32::from_rgb(0x85, 0x8a, 0x94);
pub const TEXT4: Color32 = Color32::from_rgb(0x5b, 0x5f, 0x68);
/// Primary-button fill and its text.
pub const INK: Color32 = TEXT;
pub const ON_INK: Color32 = BG;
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

/// The accent at 14% (selected chips, text selection).
pub fn accent_soft() -> Color32 {
    accent().gamma_multiply(0.14)
}

/// A colour mixed into another, like CSS `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Color32, p: f32, b: Color32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) * p + f32::from(y) * (1.0 - p)).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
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
pub const R_XL: u8 = 10;

// ── Fonts ───────────────────────────────────────────────────
//
// The old app: UI "Segoe UI Variable Text" / "Segoe UI", data "Cascadia Mono",
// in weights 400 (body), 500 (names, buttons, tags) and 600 (titles).
// Segoe UI can't be shipped, so Windows uses the copy Windows already has and
// everything else uses Selawik, Microsoft's free metric-compatible stand-in
// (OFL). Cascadia Mono (OFL) and the Lucide icon font (ISC) are bundled.

const SELAWIK: &[u8] = include_bytes!("../assets/fonts/Selawik-Regular.ttf");
const SELAWIK_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Selawik-Semibold.ttf");
const CASCADIA_MONO: &[u8] = include_bytes!("../assets/fonts/CascadiaMono.ttf");
const LUCIDE: &[u8] = include_bytes!("../assets/fonts/lucide.ttf");

/// Font family names next to egui's Proportional (400) and Monospace (400).
pub const MEDIUM: &str = "ui-500";
pub const SEMIBOLD: &str = "ui-600";
pub const MONO_MEDIUM: &str = "mono-500";
pub const ICONS: &str = "icons";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
pub fn mono_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MONO_MEDIUM.into()))
}
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

fn weight(data: FontData, wght: f32) -> FontData {
    let has_wght = data.variation_axes().iter().any(|a| a.tag == "wght");
    if !has_wght {
        return data;
    }
    data.tweak(FontTweak { coords: VariationCoords::new([(b"wght", wght)]), ..Default::default() })
}

/// The UI face at 400, 500 and 600: Segoe UI from Windows when it is there,
/// Selawik otherwise.
fn ui_faces() -> [FontData; 3] {
    #[cfg(windows)]
    {
        let dir = std::path::Path::new("C:\\Windows\\Fonts");
        // Windows 11: one variable file covers every weight.
        if let Ok(b) = std::fs::read(dir.join("SegUIVar.ttf")) {
            let blob = FontData::from_owned(b);
            return [weight(blob.clone(), 400.0), weight(blob.clone(), 500.0), weight(blob, 600.0)];
        }
        // Windows 10: regular + semibold files (no 500; 500 uses regular, as browsers do).
        if let (Ok(r), Ok(sb)) = (std::fs::read(dir.join("segoeui.ttf")), std::fs::read(dir.join("seguisb.ttf"))) {
            let r = FontData::from_owned(r);
            return [r.clone(), r, FontData::from_owned(sb)];
        }
    }
    let r = FontData::from_static(SELAWIK);
    [r.clone(), r, FontData::from_static(SELAWIK_SEMIBOLD)]
}

/// Symbols the UI face lacks (arrows, ≤, ✓): the OS's own symbol font.
fn symbol_face() -> Option<FontData> {
    #[cfg(windows)]
    let paths: &[&str] = &["C:\\Windows\\Fonts\\seguisym.ttf"];
    #[cfg(not(windows))]
    let paths: &[&str] = &[
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    ];
    paths.iter().find_map(|p| std::fs::read(p).ok()).map(FontData::from_owned)
}

fn load_fonts(fonts: &mut FontDefinitions) {
    let [r, m, sb] = ui_faces();
    let mono = FontData::from_static(CASCADIA_MONO);
    let mut put = |name: &str, d: FontData| {
        fonts.font_data.insert(name.to_string(), Arc::new(d));
    };
    put("ui-400", r);
    put("ui-500", m);
    put("ui-600", sb);
    put("mono-400", weight(mono.clone(), 400.0));
    put("mono-500", weight(mono, 500.0));
    put("icons", FontData::from_static(LUCIDE));
    if let Some(s) = symbol_face() {
        put("symbols", s);
    }
    // egui's own fonts stay at the end of every chain as the last fallback.
    let base_prop = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let base_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    // Fallback order: the face itself, the OS symbol font, then Cascadia Mono
    // (bundled, so arrows, ≤ ≥ ≈ − ✓ and ▾ still draw where the OS has no
    // symbol font), then egui's own.
    let with = |first: &str, base: &[String], sym: bool| {
        let mut v = vec![first.to_string()];
        if sym {
            v.push("symbols".to_string());
        }
        if !first.starts_with("mono") {
            v.push("mono-400".to_string());
        }
        v.extend(base.iter().cloned());
        v
    };
    let has_sym = fonts.font_data.contains_key("symbols");
    fonts.families.insert(FontFamily::Proportional, with("ui-400", &base_prop, has_sym));
    fonts.families.insert(FontFamily::Name(MEDIUM.into()), with("ui-500", &base_prop, has_sym));
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), with("ui-600", &base_prop, has_sym));
    fonts.families.insert(FontFamily::Monospace, with("mono-400", &base_mono, has_sym));
    fonts.families.insert(FontFamily::Name(MONO_MEDIUM.into()), with("mono-500", &base_mono, has_sym));
    fonts.families.insert(FontFamily::Name(ICONS.into()), vec!["icons".to_string()]);
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    load_fonts(&mut fonts);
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
    v.window_corner_radius = CornerRadius::same(R_XL);
    v.menu_corner_radius = CornerRadius::same(R);
    v.window_shadow = egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 16, spread: 0, color: Color32::from_black_alpha(110) };
    v.hyperlink_color = accent();
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    v.selection.bg_fill = accent_soft();
    v.selection.stroke = Stroke::new(1.0, accent());
    v.override_text_color = None;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.slider_trailing_fill = false;
    v.striped = false;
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
    w.open.bg_stroke = Stroke::new(1.0, BORDER2);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.animation_time = 0.14;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(11.0, 5.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.slider_width = 200.0;
        s.spacing.slider_rail_height = 4.0;
        s.spacing.combo_width = 160.0;
        s.spacing.icon_width = 14.0;
        s.spacing.icon_width_inner = 8.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.text_styles = [
            (TextStyle::Small, regular(11.0)),
            (TextStyle::Body, regular(13.0)),
            (TextStyle::Button, medium(12.0)),
            (TextStyle::Heading, semibold(18.0)),
            (TextStyle::Monospace, mono(12.0)),
        ]
        .into();
    });
}
