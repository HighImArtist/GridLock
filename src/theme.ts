// Live accent theming. The whole UI reads its accent from the --accent* CSS
// custom properties (set in styles/system.css). Changing them here re-themes every
// panel instantly. The choice is persisted to localStorage and re-applied on
// boot (initTheme is called from main.tsx before render).
const ACCENT_KEY = 'gl-accent';

export interface ThemePreset { id: string; name: string; hex: string }

// Accents tuned for the graphite surfaces: mid-luminance so text in the accent
// stays ≥4.5:1 on the panels and a white switch knob still reads on it.
export const PRESETS: ThemePreset[] = [
  { id: 'signal', name: 'Signal Blue', hex: '#6ea8fe' },
  { id: 'teal', name: 'Teal', hex: '#4fc1b6' },
  { id: 'lime', name: 'Lime', hex: '#9ccc65' },
  { id: 'amber', name: 'Amber', hex: '#e8b04b' },
  { id: 'coral', name: 'Coral', hex: '#f08a6c' },
  { id: 'rose', name: 'Rose', hex: '#ef7aa1' },
  { id: 'violet', name: 'Violet', hex: '#a99bf5' },
  { id: 'steel', name: 'Steel', hex: '#a3b1c6' },
];

function clampHex(hex: string): string | null {
  const m = /^#?([0-9a-fA-F]{6})$/.exec(hex.trim());
  return m ? `#${m[1].toLowerCase()}` : null;
}

function toRgb(hex: string): [number, number, number] {
  const h = hex.replace('#', '');
  return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)];
}
const toHex = ([r, g, b]: [number, number, number]) =>
  '#' + [r, g, b].map((v) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')).join('');

const mix = (rgb: [number, number, number], target: number, amt: number): [number, number, number] =>
  rgb.map((v) => v + (target - v) * amt) as [number, number, number];

/** Apply an accent hex to the live CSS variables (and persist it). */
export function applyAccent(hex: string): void {
  const base = clampHex(hex);
  if (!base) return;
  const rgb = toRgb(base);
  const lighter = toHex(mix(rgb, 255, 0.28)); // accent2
  const darker = toHex(mix(rgb, 0, 0.35));    // accent3
  const root = document.documentElement.style;
  root.setProperty('--accent', base);
  root.setProperty('--accent2', lighter);
  root.setProperty('--accent3', darker);
  root.setProperty('--accent-blue', base);
  root.setProperty('--accent-soft', `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.14)`);
  try { localStorage.setItem(ACCENT_KEY, base); } catch { /* best-effort */ }
}

/** Current saved accent (or the Signal Blue default). */
export function currentAccent(): string {
  try { return clampHex(localStorage.getItem(ACCENT_KEY) || '') || '#6ea8fe'; } catch { return '#6ea8fe'; }
}

/** Apply the saved accent on startup. No-op if nothing saved (CSS default stands). */
export function initTheme(): void {
  let saved: string | null = null;
  try { saved = localStorage.getItem(ACCENT_KEY); } catch { /* ignore */ }
  if (saved && clampHex(saved)) applyAccent(saved);
}
