# GridLock — Design System

GridLock is a control console for one machine. The UI is a dense, graphite
**instrument panel**: state is written as text, not painted as decoration. It
deliberately refuses the "gamer optimizer" category default — neon accents,
glowing gauges, animated backgrounds, rockets and emoji.

Mode: **Operate**. The user is in a task; the tool should disappear into it.

The look is the one the Tauri/React app (up to v3.1.3) shipped, rebuilt in
Rust with egui: `crates/gridlock-app/src/theme.rs` holds the tokens and fonts,
`widgets.rs` the components. **Windows and Linux look the same.** The two builds
differ only in what a page offers (Windows registry values against Linux sysctl
settings, Store apps against apt/Flatpak packages, and so on), never in how it
is drawn.

## Principles

1. **State is text.** `on`, `off`, `not set`, `2/3`, `needs admin` — short, mono,
   coloured only when it carries meaning. No ring gauges as content.
2. **Depth from surfaces, not shadows.** A five-step graphite ladder plus 1px
   hairlines. Shadows only on things that float (dialogs, palette, toasts).
3. **One accent.** The accent marks selection, focus, primary on-state and
   links. It is never decoration. Theme Builder may recolour it.
4. **Primary action is ink.** The single primary button in a view is a light
   (ink) fill with dark text. Everything else is a ghost or quiet button.
5. **Keyboard first.** `Ctrl+K` opens the command palette (panels + every
   tweak). Every control is reachable and shows a focus ring.
6. **Fast.** Nothing animates when nothing changed: 140ms colour/position
   transitions for state changes only.

## Tokens (`theme.rs`)

| Token | Value | Use |
|---|---|---|
| `BG` | `#0b0c0e` | canvas (main area) |
| `BG2` | `#111215` | sidebar, titlebar, tab tray, sub-head bands |
| `BG3` | `#15161a` | sections, alerts |
| `BG4` | `#1b1d22` | raised: inputs, ghost buttons, chips |
| `BG5` | `#23252b` | pressed / selected fill, switch track (off) |
| `SURFACE` | white 3% | row hover |
| `SURFACE2` | white 5.5% | nav hover, quiet-button hover |
| `BORDER` | white 7% | hairline |
| `BORDER2` | white 12% | strong hairline, control borders |
| `TEXT` | `#e7e8eb` | primary ink; primary-button fill (`INK`) |
| `TEXT2` | `#a9adb6` | secondary text |
| `TEXT3` | `#858a94` | descriptions, meta |
| `TEXT4` | `#5b5f68` | disabled, nav group labels |
| `accent()` | `#6ea8fe` default | selection, focus, on-state; `accent_soft()` = 14% |
| `GREEN` / `ORANGE` / `RED` | `#4cc38a` / `#e0a63c` / `#ef6b63` | ok / warn / danger |
| `R_SM` / `R` / `R_LG` / `R_XL` | 4 / 6 / 8 / 10 px | controls / nav items / sections / dialogs |

Layout: titlebar 36px, sidebar 216px, main column at most 1240px wide and
centred, 24px side padding, 20px above the page header and 32px below the last
section, 10px between sections.

## Type

| Role | Face | Size / weight |
|---|---|---|
| Body | UI face | 13 / 400 |
| Descriptions, secondary | UI face | 12 / 400 |
| Row names, buttons, tabs, crumb | UI face | 13 or 12 / 500 |
| Section titles | UI face | 13 / 600 |
| Page title | UI face | 18 / 600 |
| State tags, meta, numbers | Cascadia Mono | 11–12 / 400–500 |
| Stat values | Cascadia Mono | 22 / 500 |

**UI face.** The old app used Segoe UI Variable / Segoe UI. Segoe UI's licence
does not allow shipping it, so:

- **Windows** loads the copy Windows already has from `C:\Windows\Fonts`:
  `SegUIVar.ttf` (Windows 11, weights 400/500/600 from the variable axis), else
  `segoeui.ttf` + `seguisb.ttf` (Windows 10; 500 falls back to regular, as
  browsers do).
- **Linux, and Windows without Segoe** use the bundled **Selawik** (Regular +
  Semibold), Microsoft's open-source, metric-compatible stand-in for Segoe UI
  (SIL OFL 1.1). Same widths, so layouts match.

**Mono face.** **Cascadia Mono** is bundled (SIL OFL 1.1, variable weight), so
both systems draw the same numbers and tags.

**Fallback chain** for every proportional face: the face itself → the OS symbol
font (Segoe UI Symbol on Windows, DejaVu Sans or Noto Sans on Linux, when
present) → Cascadia Mono (so arrows, ≤ ≥ ≈ − ✓ ▾ always draw) → egui's fonts.

All font files live in `crates/gridlock-app/assets/fonts/` with their licence
texts and are compiled into the binary (`include_bytes!`); nothing is installed.

## Icons

Lucide (ISC), bundled as a font subset of the icons GridLock draws
(`assets/fonts/lucide.ttf`, names in `src/icons.rs`). 16px in rows and the
sidebar, 15px in section headers, 14px in buttons, colour `TEXT3` (state icons
take their tone). No emoji anywhere in the UI.

## Components (`widgets.rs`)

- **Titlebar** (36px, `BG2`, hairline below): lock mark + "GridLock" 12/600 in a
  216px column, the page name as a crumb (hidden below 1180px), a centred
  palette trigger with `Ctrl` `K` keycaps, then mono CPU/RAM meters (hidden
  below 860px) and the VPN state. The window keeps the operating system's own
  title bar and caption buttons.
- **Sidebar** (216px, `BG2`, hairline right): group labels 11/500 `TEXT4`;
  items 28px, 16px icon + 13px label, hover `SURFACE2`, selected `BG5` with a
  2px accent bar at the sidebar edge; a mono orange count only when real
  (security issues); footer "GridLock" / version in mono 11 `TEXT4`.
- **Page header**: title 18/600 + a 12px `TEXT3` line; actions right-aligned
  on the same row (`page_header_actions`). An inline spec line (`specs`) can
  follow: 12px `TEXT3` keys, 12/500 values, pairs wrap whole.
- **Section** (`section`, `.card`): `BG3`, 1px `BORDER`, radius 8. Header row
  40px: 15px icon, title 13/600, an optional subtitle (12px `TEXT3`), tags or a
  mono count right after the title, actions on the right; hairline below. Rows,
  strips and tables inside run edge to edge; free text is inset 14px.
- **Sub-line** (`card_sub`, `.opt-card-sub`): a 12px `TEXT3` band directly
  under the header with a hairline below (tier meaning, short context).
- **Row** (`row`, `row_with`, `.sec-item`): 9/14px padding, at least 44px,
  hairline between rows, hover `SURFACE`. Optional 16px state icon; name 13/500
  with inline tags; description 12px `TEXT3`; controls on the right, measured
  each frame so a wide control never widens the section. Controls too wide for
  the right edge (sliders, core pickers) go under the text (`row_stacked`).
- **State tag** (`tag`, `.sec-badge`): 6px dot + mono 11/500 lowercase text in
  the tone's colour; neutral tags get a half-strength dot. No filled pills.
- **Switch** (`switch`): 30×16, off = `BG5` track + `BORDER2` + `TEXT3` knob;
  on = accent track + white knob; disabled at 40%.
- **Buttons** (`button`): 28px, 11px side padding, radius 4, 12/500, optional
  14px icon. `Primary` = ink fill, dark text (disabled `BG5` / `TEXT4`);
  `Ghost` = `BG4` + `BORDER2`; `Danger` = red text with a red-tinted border;
  `Quiet` = no fill until hovered. No lift or glow on hover.
- **Tabs** (`seg`): a `BG2` tray with 2px padding, 26px buttons with icons,
  selected `BG5`.
- **Callout** (`callout`, `.alert`): `BG3`, 1px border tinted by tone, 16px
  icon left, 12px `TEXT2` text with an optional bold lead.
- **Stat strip** (`stat_strip`): one bordered band of cells split by
  hairlines: 12px label, mono 22/500 value with a small unit, 11px sub-line,
  28px sparkline.
- **Key/value strip** (`kv_strip`, `.hw-kv`): cells split by hairlines, 11px
  `TEXT3` key over a mono 12 value.
- **Slider strip** (`slider_strip`, `.hw-sliders`): equal cells with hairlines,
  label left, mono value right, a 4px rail with a 14px thumb below.
- **Chips** (`chip`, `.hw-core`): 24px, `BG4` + `BORDER2`; on = accent border on
  `accent_soft()`.
- **Table** (`.table`): 11px `TEXT3` header, 28px rows, hairlines, sortable
  headers.
- **Audit line** (`audit_row`): mono 11 time `TEXT4`, mono action in its tone,
  12px `TEXT3` detail.
- **Empty state** (`empty`): centred 12px `TEXT3` with 24px above and below.
- **Dialogs**: 520px, radius 10, header with hairline, actions right-aligned.
  **Palette**: 620px, 46px input, 36px items, keyboard hints in the footer.
  **Toast**: bottom-right, 16px from the edges.

## Motion

140ms (egui `animation_time`), colour and switch-knob position only, for state
change. No page-enter animation, no hover lift, no ambient animation.
