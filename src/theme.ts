// Live accent theming. The whole UI reads its accent from the --accent* CSS
// custom properties (set in legacy.css). Changing them here re-themes every
// panel instantly. The choice is persisted to localStorage and re-applied on
// boot (initTheme is called from main.tsx before render).
const ACCENT_KEY = 'gl-accent';

export interface ThemePreset { id: string; name: string; hex: string }

export const PRESETS: ThemePreset[] = [
  { id: 'electric', name: 'Electric Blue', hex: '#3498db' },
  { id: 'crimson', name: 'Crimson', hex: '#ff2740' },
  { id: 'emerald', name: 'Emerald', hex: '#22c55e' },
  { id: 'violet', name: 'Violet', hex: '#8b5cf6' },
  { id: 'amber', name: 'Amber', hex: '#f59e0b' },
  { id: 'rose', name: 'Rose', hex: '#f43f5e' },
  { id: 'cyan', name: 'Cyan', hex: '#06b6d4' },
  { id: 'magenta', name: 'Magenta', hex: '#d946ef' },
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
  root.setProperty('--accent-glow', `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, 0.45)`);
  try { localStorage.setItem(ACCENT_KEY, base); } catch { /* best-effort */ }
}

/** Current saved accent (or the electric-blue default). */
export function currentAccent(): string {
  try { return clampHex(localStorage.getItem(ACCENT_KEY) || '') || '#3498db'; } catch { return '#3498db'; }
}

/** Apply the saved accent on startup. No-op if nothing saved (CSS default stands). */
export function initTheme(): void {
  let saved: string | null = null;
  try { saved = localStorage.getItem(ACCENT_KEY); } catch { /* ignore */ }
  if (saved && clampHex(saved)) applyAccent(saved);
}
