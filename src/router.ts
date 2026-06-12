// Centralized SPA router. Sidebar clicks mount the matching panel component into
// #main-viewport — no full-page reloads. Components are lazy-loaded via dynamic
// import() (code-split) and the active one is disposed before the next mounts.
import type { PanelComponent } from './types';

type Loader = () => Promise<PanelComponent>;

// Ported panels resolve to their real module; the rest fall back to a placeholder
// until they're migrated in Phase B.
const registry: Record<string, Loader> = {
  dashboard: async () => (await import('./components/Dashboard')).create(),
  sysmon: async () => (await import('./components/SystemMonitor')).create(),
  security: async () => (await import('./components/SecurityCenter')).create(),
  exe: async () => (await import('./components/ExeInterceptor')).create(),
  ai: async () => (await import('./components/AiAssistant')).create(),
  nvidia: async () => (await import('./components/NvidiaOptimizer')).create(),
};

const TITLES: Record<string, string> = {
  dashboard: 'Dashboard', sysmon: 'System Monitor', security: 'Security Center',
  exe: 'EXE Interceptor', vpn: 'VPN Manager', overclock: 'Overclock Suite',
  nvidia: 'NVIDIA Optimizer', display: 'Display & Monitors', tweaks: 'System Tweaks',
  registry: 'Registry Editor', fps: 'Game FPS Boost', troubleshoot: 'Troubleshooter',
  theme: 'Theme Builder', ai: 'Claude AI', deploy: 'Setup & Deploy',
};

let current: PanelComponent | null = null;
let viewport: HTMLElement;

function placeholder(id: string): PanelComponent {
  return {
    init(vp) {
      vp.innerHTML = `
        <div class="page-header">
          <div class="page-title">${TITLES[id] ?? id}</div>
          <div class="page-sub">This module is being migrated to the new modular frontend (Phase B).</div>
        </div>`;
    },
  };
}

export async function navigate(id: string): Promise<void> {
  document.querySelectorAll('.nav-item').forEach((n) =>
    n.classList.toggle('active', (n as HTMLElement).dataset.panel === id),
  );
  current?.dispose?.();
  current = null;
  // Mount into a fresh `.panel active` host so the legacy panel padding/styles apply.
  viewport.innerHTML = '';
  const host = document.createElement('div');
  host.className = 'panel active';
  viewport.appendChild(host);
  const loader = registry[id];
  const comp = loader ? await loader() : placeholder(id);
  current = comp;
  await comp.init(host);
}

export function initRouter(vp: HTMLElement): void {
  viewport = vp;
  document.querySelectorAll<HTMLElement>('.nav-item').forEach((item) => {
    item.addEventListener('click', () => {
      const id = item.dataset.panel;
      if (id) void navigate(id);
    });
  });

  // Idle-time prefetch of every real panel chunk so first-open never waits on
  // a network/disk fetch — the code is already in module cache when clicked.
  const prefetch = () => {
    void import('./components/SystemMonitor');
    void import('./components/SecurityCenter');
    void import('./components/ExeInterceptor');
    void import('./components/AiAssistant');
    void import('./components/NvidiaOptimizer');
  };
  if ('requestIdleCallback' in window) (window as unknown as { requestIdleCallback: (cb: () => void) => void }).requestIdleCallback(prefetch);

  void navigate('dashboard');
}
