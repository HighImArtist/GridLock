//! The look: coloured signs on dark asphalt. Every part of GridLock has a colour of its own, panels are flat
//! slabs without outlines with the ground showing between their rows, and big wide type says where you are.
//! Green, orange and red are kept for state.

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Stroke, TextStyle, Visuals};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The ground everything stands on.
pub const BG: Color32 = Color32::from_rgb(0x15, 0x16, 0x1a);
/// A band inside a panel.
pub const BG2: Color32 = Color32::from_rgb(0x1d, 0x1f, 0x24);
/// A panel.
pub const BG3: Color32 = Color32::from_rgb(0x24, 0x26, 0x2c);
/// A control on a panel.
pub const BG4: Color32 = Color32::from_rgb(0x34, 0x37, 0x40);
/// A control under the pointer.
pub const BG5: Color32 = Color32::from_rgb(0x43, 0x47, 0x52);
/// What lies over a row under the pointer.
pub const SURFACE: Color32 = Color32::from_rgba_premultiplied(9, 9, 9, 9);
/// The cut between two rows: the ground itself.
pub const BORDER: Color32 = BG;
pub const BORDER2: Color32 = Color32::from_rgb(0x4a, 0x4e, 0x5a);
pub const TEXT: Color32 = Color32::from_rgb(0xf6, 0xf4, 0xee);
pub const TEXT2: Color32 = Color32::from_rgb(0xc9, 0xc9, 0xc6);
pub const TEXT3: Color32 = Color32::from_rgb(0xa3, 0xa5, 0xa9);
pub const TEXT4: Color32 = Color32::from_rgb(0x7d, 0x80, 0x88);
/// Text on a coloured surface.
pub const ON_INK: Color32 = Color32::from_rgb(0x16, 0x17, 0x1b);

/// The colours of the five parts.
pub const IVORY: Color32 = Color32::from_rgb(0xf3, 0xee, 0xe0);
pub const PINK: Color32 = Color32::from_rgb(0xff, 0x8a, 0xb5);
pub const LIME: Color32 = Color32::from_rgb(0xd2, 0xee, 0x5a);
pub const BLUE: Color32 = Color32::from_rgb(0x7f, 0xb6, 0xff);
pub const LAVENDER: Color32 = Color32::from_rgb(0xb9, 0xa5, 0xff);

const NO_COLOUR: u32 = u32::MAX;
/// The colour of the part that is open.
static AREA: AtomicU32 = AtomicU32::new(0xf3_ee_e0);
/// The one colour the user chose for everything, if they did.
static OWN: AtomicU32 = AtomicU32::new(NO_COLOUR);

fn pack(c: Color32) -> u32 {
    (u32::from(c.r()) << 16) | (u32::from(c.g()) << 8) | u32::from(c.b())
}

fn unpack(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The colour of what can be pressed or is on: the open part's, or the user's own.
pub fn accent() -> Color32 {
    own_accent().unwrap_or_else(|| unpack(AREA.load(Relaxed)))
}

pub fn own_accent() -> Option<Color32> {
    Some(OWN.load(Relaxed)).filter(|v| *v != NO_COLOUR).map(unpack)
}

/// One colour for every part, or `None` to give each part its own again.
pub fn set_accent(c: Option<Color32>) {
    OWN.store(c.map_or(NO_COLOUR, pack), Relaxed);
}

/// A part's colour, as it is shown.
pub fn area_colour(c: Color32) -> Color32 {
    own_accent().unwrap_or(c)
}

/// Says which part is open. True when that changes the accent.
pub fn open_area(c: Color32) -> bool {
    AREA.swap(pack(c), Relaxed) != pack(c) && own_accent().is_none()
}

/// The accent at 14% (selected chips, text selection).
pub fn accent_soft() -> Color32 {
    accent().gamma_multiply(0.18)
}

/// A colour mixed into another, like CSS `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Color32, p: f32, b: Color32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) * p + f32::from(y) * (1.0 - p)).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Colours to choose from for the whole app.
pub const PRESETS: &[(&str, &str)] = &[
    ("Pink", "#ff8ab5"),
    ("Coral", "#ff9a7a"),
    ("Yellow", "#ffd95a"),
    ("Lime", "#d2ee5a"),
    ("Mint", "#7fe3b4"),
    ("Blue", "#7fb6ff"),
    ("Lavender", "#b9a5ff"),
    ("Ivory", "#f3eee0"),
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
        set_accent(Some(c));
    }
}

/// Keeps the chosen colour for the next start; `None` forgets it.
pub fn save_accent(c: Option<Color32>) -> Result<(), String> {
    let f = theme_file().ok_or("no config folder")?;
    let Some(c) = c else {
        return match std::fs::remove_file(&f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "accent": to_hex(c) }).to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|e| e.to_string())
}
pub const GREEN: Color32 = Color32::from_rgb(0x6f, 0xdc, 0x9a);
pub const ORANGE: Color32 = Color32::from_rgb(0xff, 0xb6, 0x4d);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x7b, 0x6b);

pub const R_SM: u8 = 8;
pub const R: u8 = 10;
pub const R_LG: u8 = 16;
pub const R_XL: u8 = 22;

// Fonts
//
// Archivo (OFL), one variable file for every weight and width, the same on Windows and Linux. Cascadia Mono (OFL)
// for keys, paths and values, and the Lucide icon font (ISC).

const ARCHIVO: &[u8] = include_bytes!("../assets/fonts/Archivo.ttf");
const CASCADIA_MONO: &[u8] = include_bytes!("../assets/fonts/CascadiaMono.ttf");
const LUCIDE: &[u8] = include_bytes!("../assets/fonts/lucide.ttf");

/// Font family names next to egui's Proportional (400) and Monospace (400).
pub const MEDIUM: &str = "ui-500";
pub const SEMIBOLD: &str = "ui-600";
pub const WIDE: &str = "ui-wide";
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
/// The wide bold face of titles and big numbers.
pub fn wide(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(WIDE.into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

fn cut(data: FontData, axes: &[(&[u8; 4], f32)]) -> FontData {
    let coords = VariationCoords::new(axes.iter().map(|(tag, v)| (*tag, *v)));
    data.tweak(FontTweak { coords, ..Default::default() })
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
    let ui = FontData::from_static(ARCHIVO);
    let mono = FontData::from_static(CASCADIA_MONO);
    let mut put = |name: &str, d: FontData| {
        fonts.font_data.insert(name.to_string(), Arc::new(d));
    };
    put("ui-400", cut(ui.clone(), &[(b"wght", 430.0), (b"wdth", 100.0)]));
    put("ui-500", cut(ui.clone(), &[(b"wght", 560.0), (b"wdth", 102.0)]));
    put("ui-600", cut(ui.clone(), &[(b"wght", 680.0), (b"wdth", 104.0)]));
    put("ui-wide", cut(ui, &[(b"wght", 740.0), (b"wdth", 120.0)]));
    put("mono-400", cut(mono, &[(b"wght", 400.0)]));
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
    fonts.families.insert(FontFamily::Name(WIDE.into()), with("ui-wide", &base_prop, has_sym));
    fonts.families.insert(FontFamily::Monospace, with("mono-400", &base_mono, has_sym));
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
    v.extreme_bg_color = BG; // text inputs
    v.text_edit_bg_color = Some(BG);
    v.faint_bg_color = BG3;
    v.code_bg_color = BG4;
    v.window_stroke = Stroke::NONE;
    v.window_corner_radius = CornerRadius::same(R_XL);
    v.menu_corner_radius = CornerRadius::same(R + 2);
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
    w.inactive.bg_stroke = Stroke::NONE;
    w.hovered.bg_stroke = Stroke::NONE;
    w.active.bg_stroke = Stroke::new(1.5, accent());
    w.open.bg_stroke = Stroke::NONE;
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.animation_time = 0.14;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(13.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 200.0;
        s.spacing.slider_rail_height = 6.0;
        s.spacing.combo_width = 160.0;
        s.spacing.icon_width = 18.0;
        s.spacing.icon_width_inner = 10.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.text_styles = [
            (TextStyle::Small, regular(12.0)),
            (TextStyle::Body, regular(14.0)),
            (TextStyle::Button, medium(13.5)),
            (TextStyle::Heading, wide(20.0)),
            (TextStyle::Monospace, mono(12.0)),
        ]
        .into();
    });
}
