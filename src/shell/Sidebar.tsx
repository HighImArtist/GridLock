// Sidebar navigation over the shared NAV model (shell/nav.ts). Items hide only
// once host capabilities are KNOWN not to apply. The only count shown is a real
// one: failing security checks, live from the shared security store.
import { useEffect, useState } from 'react';
import { useCapabilities } from '../capabilities';
import { getSecurityStatus, onSecurityStatus, securityPosture } from '../security';
import { NAV, type NavPanel } from './nav';

export function Sidebar({ active, onNavigate }: { active: string; onNavigate: (id: string) => void }) {
  const caps = useCapabilities();
  const shown = (item: NavPanel) => !item.applies || !caps || item.applies(caps);

  const [secIssues, setSecIssues] = useState(0);
  useEffect(() => {
    const update = (s: Parameters<typeof securityPosture>[0]) => {
      const [passing, total] = securityPosture(s);
      setSecIssues(total - passing);
    };
    void getSecurityStatus().then(update);
    return onSecurityStatus(update);
  }, []);

  return (
    <nav className="sidebar" aria-label="Panels">
      {NAV.map((group) => {
        const items = group.items.filter(shown);
        if (items.length === 0) return null;
        return (
          <div className="nav-section" key={group.label}>
            <div className="nav-label">{group.label}</div>
            {items.map(({ id, title, icon: Icon }) => (
              <button
                type="button"
                key={id}
                className={`btn-reset nav-item${active === id ? ' active' : ''}`}
                data-panel={id}
                aria-current={active === id ? 'page' : undefined}
                onClick={() => onNavigate(id)}
              >
                <span className="nav-icon"><Icon size={16} strokeWidth={1.75} aria-hidden /></span>
                {title}
                {id === 'security' && secIssues > 0 && (
                  <span className="nav-badge" title={`${secIssues} protection check${secIssues > 1 ? 's' : ''} failing`}>{secIssues}</span>
                )}
              </button>
            ))}
          </div>
        );
      })}
      <div className="sidebar-foot"><span>GridLock</span><span>v{__APP_VERSION__}</span></div>
    </nav>
  );
}
