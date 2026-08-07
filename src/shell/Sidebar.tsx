// Sidebar navigation. Mirrors the v2 markup/section grouping exactly so the
// legacy CSS (.sidebar, .nav-item, .nav-badge) applies unchanged; the active
// panel is driven by React state in App instead of DOM class toggling.
import { useCapabilities } from '../capabilities';
import type { Capabilities } from '../types';

interface NavItem {
  id: string;
  icon: string;
  label: string;
  badge?: { text: string; cls: string };
  // P2 capability gate: the item is HIDDEN only when host capabilities are
  // known AND this predicate returns false. Undefined ⇒ always applies; an
  // unknown snapshot ⇒ shown (fail-open visibility — see capabilities.ts).
  applies?: (c: Capabilities) => boolean;
}

interface NavSection {
  label: string;
  items: NavItem[];
}

const SECTIONS: NavSection[] = [
  {
    label: 'Overview',
    items: [
      { id: 'dashboard', icon: '⊞', label: 'Dashboard' },
      { id: 'sysmon', icon: '📊', label: 'System Monitor' },
    ],
  },
  {
    label: 'Security',
    items: [
      { id: 'security', icon: '🛡', label: 'Security Center', badge: { text: '2', cls: 'badge-warn' } },
      { id: 'exe', icon: '⚡', label: 'EXE Interceptor', badge: { text: 'NEW', cls: 'badge-new' } },
      { id: 'vpn', icon: '🌐', label: 'VPN Manager', badge: { text: 'PRO', cls: 'badge-pro' } },
    ],
  },
  {
    label: 'Hardware',
    items: [
      { id: 'overclock', icon: '🔥', label: 'Overclock Suite', badge: { text: 'NEW', cls: 'badge-new' } },
      // NVIDIA-only panel (NVAPI 3D settings + driver). Its generic Windows
      // tweaks (Game Mode, HAGS) also live in Game FPS Boost, so hiding it on a
      // non-NVIDIA host costs nothing.
      { id: 'nvidia', icon: '🎮', label: 'NVIDIA Optimizer', applies: (c) => c.has_nvidia },
      // AMD counterpart — Ryzen power/parking + Radeon ULPS. Applies when either
      // an AMD CPU or an AMD GPU is present; hidden entirely otherwise.
      { id: 'amd', icon: '🅰', label: 'AMD Optimizer', applies: (c) => c.cpu_is_amd || c.has_amd },
      { id: 'display', icon: '🖥', label: 'Display & Monitors' },
      { id: 'msimode', icon: '🧩', label: 'MSI / IRQ Affinity', badge: { text: 'NEW', cls: 'badge-new' } },
    ],
  },
  {
    label: 'Optimization',
    items: [
      { id: 'tweaks', icon: '⚙', label: 'System Tweaks' },
      { id: 'restore', icon: '↩', label: 'Restore Points', badge: { text: 'NEW', cls: 'badge-new' } },
      { id: 'registry', icon: '📝', label: 'Registry Editor' },
      { id: 'fps', icon: '🎯', label: 'Game FPS Boost', badge: { text: 'NEW', cls: 'badge-new' } },
      { id: 'debloat', icon: '🧹', label: 'DeBloater', badge: { text: 'NEW', cls: 'badge-new' } },
    ],
  },
  {
    label: 'Repair',
    items: [
      { id: 'troubleshoot', icon: '🔧', label: 'Troubleshooter' },
      { id: 'theme', icon: '🎨', label: 'Theme Builder' },
    ],
  },
];

export function Sidebar({ active, onNavigate }: { active: string; onNavigate: (id: string) => void }) {
  const caps = useCapabilities();
  // Hide an item only once we KNOW it doesn't apply; unknown caps ⇒ keep it.
  const shown = (item: NavItem) => !item.applies || !caps || item.applies(caps);

  return (
    <div className="sidebar">
      <div className="gridlock-logo">
        <div className="logo-icon">🔒</div>
        <div className="logo-text">GridLock</div>
        <div className="logo-version">v3.1.1</div>
      </div>

      {SECTIONS.map((section) => {
        const items = section.items.filter(shown);
        if (items.length === 0) return null; // whole section inapplicable
        return (
        <div className="nav-section" key={section.label}>
          <div className="nav-label">{section.label}</div>
          {items.map((item) => (
            <div
              key={item.id}
              className={`nav-item${active === item.id ? ' active' : ''}`}
              data-panel={item.id}
              role="button"
              tabIndex={0}
              onClick={() => onNavigate(item.id)}
              onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); onNavigate(item.id); } }}
            >
              <span className="nav-icon">{item.icon}</span> {item.label}
              {item.badge && <span className={`nav-badge ${item.badge.cls}`}>{item.badge.text}</span>}
            </div>
          ))}
        </div>
        );
      })}
    </div>
  );
}
