// App shell. Replaces the hand-rolled router.ts + static index.html markup:
// React owns the titlebar, sidebar, and the active-panel viewport. Navigation is
// plain state (no history/URL needed in a desktop webview). Panels are lazy so
// each stays its own code-split chunk, exactly like the v2 dynamic import()s.
import { Suspense, lazy, useEffect, useState, type ComponentType } from 'react';
import { Titlebar } from './shell/Titlebar';
import { Sidebar } from './shell/Sidebar';
import { Overlays } from './shell/Overlays';
import { AdminBanner } from './shell/AdminBanner';
import { PanelBoundary } from './shell/PanelBoundary';
import { CommandPalette } from './shell/CommandPalette';
import { VerdictAlert } from './shell/VerdictAlert';
import { titleOf } from './shell/nav';

type PanelProps = { onNavigate: (id: string) => void };

// Migrated panels resolve to their real module; the rest fall back to a
// placeholder until they're ported (Phase B of the React migration).
const PANELS: Record<string, () => Promise<{ default: ComponentType<PanelProps> }>> = {
  dashboard: () => import('./panels/Dashboard').then((m) => ({ default: m.Dashboard })),
  sysmon: () => import('./panels/SystemMonitor').then((m) => ({ default: m.SystemMonitor })),
  security: () => import('./panels/SecurityCenter').then((m) => ({ default: m.SecurityCenter })),
  exe: () => import('./panels/ExeInterceptor').then((m) => ({ default: m.ExeInterceptor })),
  troubleshoot: () => import('./panels/Troubleshooter').then((m) => ({ default: m.Troubleshooter })),
  registry: () => import('./panels/RegistryEditor').then((m) => ({ default: m.RegistryEditor })),
  latency: () => import('./panels/NetworkLatency').then((m) => ({ default: m.NetworkLatency })),
  fps: () => import('./panels/FpsBoost').then((m) => ({ default: m.FpsBoost })),
  nvidia: () => import('./panels/NvidiaOptimizer').then((m) => ({ default: m.NvidiaOptimizer })),
  amd: () => import('./panels/AmdOptimizer').then((m) => ({ default: m.AmdOptimizer })),
  display: () => import('./panels/DisplayMonitor').then((m) => ({ default: m.DisplayMonitor })),
  tweaks: () => import('./panels/SystemTweaks').then((m) => ({ default: m.SystemTweaks })),
  restore: () => import('./panels/RestorePoints').then((m) => ({ default: m.RestorePoints })),
  msimode: () => import('./panels/MsiMode').then((m) => ({ default: m.MsiMode })),
  overclock: () => import('./panels/OverclockSuite').then((m) => ({ default: m.OverclockSuite })),
  debloat: () => import('./panels/DeBloater').then((m) => ({ default: m.DeBloater })),
  vpn: () => import('./panels/VpnManager').then((m) => ({ default: m.VpnManager })),
  theme: () => import('./panels/ThemeBuilder').then((m) => ({ default: m.ThemeBuilder })),
};


function Placeholder({ id }: { id: string }) {
  return (
    <div className="page-header">
      <div className="page-title">{titleOf(id)}</div>
      <div className="page-sub">This panel isn't available in this build.</div>
    </div>
  );
}

const cache = new Map<string, ComponentType<PanelProps>>();
function panelFor(id: string): ComponentType<PanelProps> {
  if (cache.has(id)) return cache.get(id)!;
  const loader = PANELS[id];
  const Comp = loader ? lazy(loader) : () => <Placeholder id={id} />;
  cache.set(id, Comp);
  return Comp;
}

export function App() {
  const [active, setActive] = useState('dashboard');
  // Bumped by "Try again" so the panel remounts with a freshly-built lazy loader.
  const [attempt, setAttempt] = useState(0);
  const Panel = panelFor(active);
  const retry = () => {
    cache.delete(active);
    setAttempt((n) => n + 1);
  };

  // Ctrl+K (or Ctrl+P) opens the command palette from anywhere.
  const [paletteOpen, setPaletteOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && (e.key === 'k' || e.key === 'K' || e.key === 'p' || e.key === 'P')) {
        e.preventDefault();
        setPaletteOpen((o) => !o);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return (
    <>
      <Titlebar active={active} onOpenPalette={() => setPaletteOpen(true)} />
      <Sidebar active={active} onNavigate={setActive} />
      <main className="main" id="main-viewport">
        <AdminBanner />
        {/* Keyed by panel (+ retry count) so navigation remounts the panel. */}
        <div className="panel active" key={`${active}:${attempt}`}>
          <PanelBoundary title={titleOf(active)} onRetry={retry}>
            <Suspense fallback={<div className="page-header"><div className="page-sub">Loading…</div></div>}>
              <Panel onNavigate={setActive} />
            </Suspense>
          </PanelBoundary>
        </div>
      </main>
      <CommandPalette open={paletteOpen} onClose={() => setPaletteOpen(false)} onNavigate={setActive} />
      <VerdictAlert onNavigate={setActive} />
      <Overlays />
    </>
  );
}
