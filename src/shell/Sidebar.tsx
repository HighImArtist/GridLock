// Sidebar navigation. Mirrors the v2 markup/section grouping exactly so the
// legacy CSS (.sidebar, .nav-item, .nav-badge) applies unchanged; the active
// panel is driven by React state in App instead of DOM class toggling.
interface NavItem {
  id: string;
  icon: string;
  label: string;
  badge?: { text: string; cls: string };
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
      { id: 'nvidia', icon: '🎮', label: 'NVIDIA Optimizer' },
      { id: 'display', icon: '🖥', label: 'Display & Monitors' },
    ],
  },
  {
    label: 'Optimization',
    items: [
      { id: 'tweaks', icon: '⚙', label: 'System Tweaks' },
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
  {
    label: 'Setup',
    items: [{ id: 'deploy', icon: '⬇', label: 'Deploy / IRM' }],
  },
];

export function Sidebar({ active, onNavigate }: { active: string; onNavigate: (id: string) => void }) {
  return (
    <div className="sidebar">
      <div className="gridlock-logo">
        <div className="logo-icon">🔒</div>
        <div className="logo-text">GridLock</div>
        <div className="logo-version">3.1β</div>
      </div>

      {SECTIONS.map((section) => (
        <div className="nav-section" key={section.label}>
          <div className="nav-label">{section.label}</div>
          {section.items.map((item) => (
            <div
              key={item.id}
              className={`nav-item${active === item.id ? ' active' : ''}`}
              data-panel={item.id}
              onClick={() => onNavigate(item.id)}
            >
              <span className="nav-icon">{item.icon}</span> {item.label}
              {item.badge && <span className={`nav-badge ${item.badge.cls}`}>{item.badge.text}</span>}
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
