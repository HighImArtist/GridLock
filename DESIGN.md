# GridLock — Design System

GridLock is a control console for one Windows machine. The UI is a dense,
graphite **instrument panel**: state is written as text, not painted as
decoration. It deliberately refuses the "gamer optimizer" category default —
neon accents, glowing gauges, animated backgrounds, rockets and emoji.

Mode: **Operate**. The user is in a task; the tool should disappear into it.

## Principles

1. **State is text.** `on`, `off`, `not set`, `2/3`, `needs admin` — short, mono,
   coloured only when it carries meaning. No ring gauges as content.
2. **Depth from surfaces, not shadows.** A four-step graphite ladder plus 1px
   hairlines. Shadows only on things that float (dialogs, palette, toasts).
3. **One accent.** The accent marks selection, focus, primary on-state and
   links. It is never decoration. Theme Builder may recolour it.
4. **Primary action is ink.** The single primary button in a view is a light
   (ink) fill with dark text. Everything else is a quiet secondary button.
5. **Keyboard first.** `Ctrl+K` opens the command palette (panels + every
   tweak). Every control is reachable and shows a focus ring.
6. **Fast.** Nothing animates when nothing changed. No backdrop blur, no
   always-running animation, no translucent layers over moving content.

## Tokens (src/styles/system.css `:root`)

| Token | Value | Use |
|---|---|---|
| `--bg` | `#0b0c0e` | canvas (main area) |
| `--bg2` | `#111215` | sidebar, titlebar, recessed areas |
| `--bg3` | `#15161a` | panels / sections |
| `--bg4` | `#1b1d22` | raised: inputs, hover rows, popovers |
| `--bg5` | `#23252b` | pressed / selected fill |
| `--border` | `rgba(255,255,255,.07)` | hairline |
| `--border2` | `rgba(255,255,255,.12)` | strong hairline, control borders |
| `--text` | `#e7e8eb` | primary ink |
| `--text2` | `#a9adb6` | secondary text |
| `--text3` | `#7c818b` | tertiary / meta (≥4.5:1 on bg3) |
| `--text4` | `#5b5f68` | disabled, decorative separators only |
| `--accent` | `#6ea8fe` | selection, focus, on-state |
| `--green` | `#4cc38a` | ok |
| `--orange` | `#e0a63c` | warn |
| `--red` | `#ef6b63` | danger |
| `--radius-sm/--radius/--radius-lg` | `4px / 6px / 8px` | controls / rows / sections |

Legacy token names (`--bg3`, `--text2`, `--accent`, `--surface*`, `--yellow`,
`--cyan`) are kept and remapped so existing inline styles inherit the system.

## Type

- UI: `"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif` — native,
  no webfonts. Base **13px / 1.45**.
- Data/state: `"Cascadia Mono", "Cascadia Code", Consolas, monospace`,
  `font-variant-numeric: tabular-nums`, 12px.
- Scale (1.15): 11 meta · 12 secondary · 13 body · 15 section emphasis ·
  18 page title (600). Never uppercase tracked "eyebrow" labels.

## Components

- **Page header**: title 18/600 + one-line sub in `--text2`. Optional actions
  right-aligned on the same row.
- **Section** (`.card`): `--bg3`, 1px `--border`, radius 8px, padding 0. Header
  row (`.card-title`) 40px tall: 13px/600 sentence case, actions right, hairline
  below. Body rows sit edge to edge.
- **Row** (`.sec-item`, tweak rows): min 44px, 10px 14px padding, hairline
  between rows, hover `--bg4`. Name 13/500, description 12 `--text3`, state
  right-aligned.
- **State tag** (`.sec-badge`): mono 11px lowercase, dot + text, tinted text
  only (no filled pill).
- **Switch** (`.switch`): 30×16 track, accent when on. Tweaks use a switch, not
  an Enable/Disable button pair.
- **Buttons**: 28px tall, radius 4px. `.btn-primary` = ink fill; `.btn-ghost` =
  `--bg4` + border; `.btn-danger` = red text on transparent with red border on
  hover. No translate/glow on hover.
- **Tabs** (`.seg`): segmented control, 28px, selected = `--bg5` + ink text.
- **Callout** (`.alert`): `--bg4` with 1px border tinted by tone; icon left.
  Never a thick coloured left border.
- **Icons**: lucide, 16px, stroke 1.75, `currentColor`. No emoji anywhere in UI.
  One deliberate exception: country flags in the VPN location list are data,
  not decoration. They render from the bundled Twemoji Country Flags font
  (`src/styles/flags.css`, regional-indicator range only, works offline) with
  `aria-hidden`, because the country name is always shown as text beside them.
- **Titlebar**: 36px. Left: app mark + breadcrumb. Centre: palette trigger with
  `Ctrl K` keycaps. Right: live CPU/RAM (mono), VPN state, Windows caption
  buttons (46px each; close hover `#c42b1c`).
- **Sidebar**: 216px, `--bg2`. Groups with quiet sentence-case labels. Item
  28px, icon + label, selected = `--bg5` + 2px accent bar. Counts only when
  real (security issues). No NEW/PRO badges.

## Motion

120–160ms, opacity/colour only, for state change. No page-enter animation, no
hover lift, no ambient animation. `prefers-reduced-motion` removes the rest.
