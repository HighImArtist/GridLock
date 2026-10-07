// Ctrl+K command palette: jump to any panel or straight to any tweak. Tweak
// catalogs live in their panels' modules (already code-split); they're loaded
// the first time the palette opens, so startup pays nothing for search.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { ArrowUpDown, CornerDownLeft, Search, ToggleRight } from 'lucide-react';
import { useCapabilities } from '../capabilities';
import { requestTweakFocus } from '../ui/focus';
import type { RegTweak } from '../ui/tweakrows';
import { PANEL_LIST, titleOf, type NavPanel } from './nav';

// Registry tweaks plus a panel's other jumpable rows (actions, special switches).
type PaletteTweak = Pick<RegTweak, 'id' | 'name' | 'desc'>;
interface TweakHit { tweak: PaletteTweak; panel: string }
type Item =
  | { kind: 'panel'; key: string; panel: NavPanel; hay: string }
  | { kind: 'tweak'; key: string; hit: TweakHit; hay: string };

// Panels whose module exports a CATALOG of registry tweaks (and optionally a
// PALETTE_EXTRA of non-registry rows the panel can also scroll to).
const CATALOG_SOURCES: { panel: string; load: () => Promise<{ CATALOG: RegTweak[]; PALETTE_EXTRA?: PaletteTweak[] }> }[] = [
  { panel: 'tweaks', load: () => import('../panels/SystemTweaks') },
  { panel: 'fps', load: () => import('../panels/FpsBoost') },
  { panel: 'registry', load: () => import('../panels/RegistryEditor') },
  { panel: 'nvidia', load: () => import('../panels/NvidiaOptimizer') },
];

let tweakCache: TweakHit[] | null = null;
async function loadTweaks(): Promise<TweakHit[]> {
  if (tweakCache) return tweakCache;
  const lists = await Promise.all(
    CATALOG_SOURCES.map(async (s) => {
      try {
        const m = await s.load();
        return [...m.CATALOG, ...(m.PALETTE_EXTRA ?? [])].map((tweak) => ({ tweak, panel: s.panel }));
      } catch { return []; }
    }),
  );
  // One entry per tweak id: the same switch can appear on two panels.
  const seen = new Set<string>();
  tweakCache = lists.flat().filter((h) => (seen.has(h.tweak.id) ? false : (seen.add(h.tweak.id), true)));
  return tweakCache;
}

// Every query word must appear somewhere; titles that start with the query rank first.
function rank(items: Item[], q: string): Item[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return items.filter((i) => i.kind === 'panel');
  return items
    .filter((i) => words.every((w) => i.hay.includes(w)))
    .map((i) => {
      const title = (i.kind === 'panel' ? i.panel.title : i.hit.tweak.name).toLowerCase();
      const score = (title.startsWith(words[0]) ? 0 : title.includes(words[0]) ? 1 : 2) + (i.kind === 'tweak' ? 0.5 : 0);
      return { i, score };
    })
    .sort((a, b) => a.score - b.score)
    .slice(0, 40)
    .map((x) => x.i);
}

export function CommandPalette({ open, onClose, onNavigate }: {
  open: boolean;
  onClose: () => void;
  onNavigate: (id: string) => void;
}) {
  const caps = useCapabilities();
  const [q, setQ] = useState('');
  const [sel, setSel] = useState(0);
  const [tweaks, setTweaks] = useState<TweakHit[]>(tweakCache ?? []);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const opener = document.activeElement as HTMLElement | null;
    inputRef.current?.focus();
    void loadTweaks().then(setTweaks);
    // Reset on close, so a quick reopen never shows the previous query.
    return () => { setQ(''); setSel(0); opener?.focus?.(); };
  }, [open]);

  const all = useMemo<Item[]>(() => {
    const panels: Item[] = PANEL_LIST
      .filter((p) => !p.applies || !caps || p.applies(caps))
      .map((p) => ({ kind: 'panel', key: `p:${p.id}`, panel: p, hay: `${p.title} ${p.keywords ?? ''}`.toLowerCase() }));
    const tw: Item[] = tweaks.map((hit) => ({
      kind: 'tweak', key: `t:${hit.tweak.id}`, hit,
      hay: `${hit.tweak.name} ${hit.tweak.desc} ${titleOf(hit.panel)}`.toLowerCase(),
    }));
    return [...panels, ...tw];
  }, [caps, tweaks]);

  // Grouped display order (panels, then tweaks) — selection indexes into this.
  const ordered = useMemo(() => {
    const r = rank(all, q);
    return [...r.filter((x) => x.kind === 'panel'), ...r.filter((x) => x.kind === 'tweak')];
  }, [all, q]);
  useEffect(() => { setSel(0); }, [q]);
  useEffect(() => {
    listRef.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [sel]);

  if (!open) return null;

  const choose = (item: Item | undefined) => {
    if (!item) return;
    if (item.kind === 'panel') onNavigate(item.panel.id);
    else { requestTweakFocus(item.hit.tweak.id); onNavigate(item.hit.panel); }
    onClose();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'ArrowDown') { e.preventDefault(); setSel((s) => Math.min(s + 1, ordered.length - 1)); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); setSel((s) => Math.max(s - 1, 0)); }
    else if (e.key === 'Enter') { e.preventDefault(); choose(ordered[sel]); }
    else if (e.key === 'Escape') { e.preventDefault(); onClose(); }
    else if (e.key === 'Tab') e.preventDefault(); // focus stays in the palette
  };

  const panelHits = ordered.filter((r) => r.kind === 'panel');
  const tweakHits = ordered.filter((r) => r.kind === 'tweak');
  const optionId = (i: number) => `pal-opt-${i}`;

  const row = (item: Item, idx: number) => {
    const selected = idx === sel;
    const common = {
      id: optionId(idx), role: 'option' as const, 'aria-selected': selected,
      className: 'palette-item', key: item.key,
      onMouseMove: () => { if (!selected) setSel(idx); },
      onClick: () => choose(item),
    };
    if (item.kind === 'panel') {
      const Icon = item.panel.icon;
      return (
        <div {...common}>
          <span className="pi-icon"><Icon size={16} strokeWidth={1.75} aria-hidden /></span>
          <span className="pi-label">{item.panel.title}</span>
          <span className="pi-meta">Panel</span>
        </div>
      );
    }
    return (
      <div {...common}>
        <span className="pi-icon"><ToggleRight size={16} strokeWidth={1.75} aria-hidden /></span>
        <span className="pi-label">{item.hit.tweak.name}</span>
        <span className="pi-meta">{titleOf(item.hit.panel)}</span>
      </div>
    );
  };

  return createPortal(
    <div className="palette-backdrop" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="Command palette" onKeyDown={onKeyDown}>
        <div className="palette-input">
          <Search size={16} aria-hidden />
          <input
            ref={inputRef}
            value={q}
            onChange={(e) => setQ(e.target.value)}
            placeholder="Search panels and tweaks…"
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-activedescendant={ordered.length ? optionId(sel) : undefined}
            aria-label="Search panels and tweaks"
            spellCheck={false}
          />
        </div>
        <div className="palette-list" id="palette-list" role="listbox" ref={listRef}>
          {ordered.length === 0 && <div className="palette-empty">No panel or tweak matches “{q}”.</div>}
          {panelHits.length > 0 && <div className="palette-group" role="presentation">Panels</div>}
          {panelHits.map((it, i) => row(it, i))}
          {tweakHits.length > 0 && <div className="palette-group" role="presentation">Tweaks</div>}
          {tweakHits.map((it, i) => row(it, panelHits.length + i))}
        </div>
        <div className="palette-foot" aria-hidden>
          <span><ArrowUpDown size={12} /> navigate</span>
          <span><CornerDownLeft size={12} /> open</span>
          <span><kbd>Esc</kbd> close</span>
        </div>
      </div>
    </div>,
    document.body,
  );
}
