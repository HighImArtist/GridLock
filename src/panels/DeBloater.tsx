// DeBloater (v3). Two sub-tabs:
//   • App Manager — lists current-user Store/UWP apps split into User-Installed
//     and Microsoft Pre-installed, with manual per-app removal and a curated
//     Auto-Delete (backend allowlist). Removals are per-user and reinstallable
//     from the Store.
//   • App Installer — live-filtered, scrollable, categorized winget catalog;
//     installs run silently via the allowlisted debloat_install command.
// All system actions live in the Rust `debloat` module; this panel only selects.
import { useMemo, useState } from 'react';
import { invoke } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { LoadFailed } from '../components/LoadFailed';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';

interface RemovableApp { appx: string; name: string; desc: string; installed: boolean }
interface RemovableResult { ok: boolean; error?: string; apps?: RemovableApp[] }
interface CatalogApp { id: string; name: string; category: string }
interface CatalogResult { ok: boolean; apps?: CatalogApp[] }

type Tab = 'manager' | 'installer';
const CATEGORY_ORDER = ['Runtimes & Dev', 'Communication', 'Launchers', 'General Tools', 'Customization'];

// ── App Manager ──────────────────────────────────────────────
function ManagerRow({ app, onRemoved }: { app: RemovableApp; onRemoved: () => void }) {
  const [busy, setBusy] = useState(false);
  const remove = () =>
    showConfirm(
      `Remove ${app.name}?`,
      `${app.desc}\n\nUninstalls it for the current user — you can reinstall it from the Microsoft Store any time.`,
      async () => {
        setBusy(true);
        const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('debloat_uninstall', { name: app.appx });
        setBusy(false);
        if (res?.ok) { showNotif(res.msg ?? `Removed ${app.name}`, '✓'); addAudit('DEBLOAT', `Removed ${app.name}`, 'ok'); onRemoved(); }
        else { showNotif(res?.error ?? 'Removal failed', '✕'); addAudit('DEBLOAT', `${app.name}: ${res?.error ?? 'failed'}`, 'warn'); }
      },
    );
  return (
    <div className="sec-item">
      <div className="sec-text">
        <div className="sec-name">
          {app.name}
          {!app.installed && <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>NOT INSTALLED</span>}
        </div>
        <div className="sec-desc">{app.desc}</div>
      </div>
      <button className="btn btn-ghost" style={{ fontSize: 11, color: app.installed ? 'var(--red)' : 'var(--text3)' }} disabled={busy || !app.installed} onClick={remove}>
        {busy ? '…' : app.installed ? '🗑 Remove' : 'Removed'}
      </button>
    </div>
  );
}

function AppManager() {
  const { data, refresh, loading, error } = useSwr<RemovableResult>('debloat_removable');
  const [autoBusy, setAutoBusy] = useState(false);
  const apps = data?.apps ?? [];
  const installedCount = apps.filter((a) => a.installed).length;

  const autoDelete = () =>
    showConfirm(
      'Auto-Delete common bloatware?',
      'Removes a curated set of common consumer bloat (News, Weather, Solitaire, Skype, Maps, consumer Teams, Clipchamp, Cortana, 3D Viewer, etc.) for the current user. Paint, Camera, Xbox, Media Player, Mail & Calendar and anything system-critical are left untouched. All are reinstallable from the Store.',
      async () => {
        setAutoBusy(true);
        const res = await invoke<{ ok: boolean; msg?: string; removed?: number; error?: string }>('debloat_auto');
        setAutoBusy(false);
        if (res?.ok) { showNotif(res.msg ?? 'Auto-Delete finished', '✓'); addAudit('DEBLOAT', res.msg ?? 'Auto-Delete finished', 'ok'); refresh(); }
        else { showNotif(res?.error ?? 'Auto-Delete failed', '✕'); addAudit('DEBLOAT', `Auto-Delete: ${res?.error ?? 'failed'}`, 'warn'); }
      },
    );

  return (
    <>
      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>One-Click Debloat</div>
          <button className="btn btn-ghost" style={{ fontSize: 12 }} onClick={() => refresh()}>↻ Refresh</button>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 12 }}>
          Removes a curated, conservative set of common Microsoft bloatware for the current user. Reversible — everything reinstalls
          from the Store. Useful apps and anything system-critical are excluded.
        </div>
        <div className="btn-row">
          <button className="btn btn-danger" disabled={autoBusy} onClick={autoDelete}>{autoBusy ? '🧹 Removing…' : '🧹 Auto-Delete Bloatware'}</button>
        </div>
      </div>

      {data && data.ok === false && (
        <div className="alert alert-warn"><span className="alert-icon">⚠</span><span>{data.error ?? 'Could not read installed apps.'}</span></div>
      )}

      <div className="card mb8">
        <div className="card-title">Removable Apps <span style={{ color: 'var(--text3)', fontWeight: 400 }}>({installedCount} installed)</span></div>
        <div style={{ fontSize: 11, color: 'var(--text3)', marginBottom: 6 }}>
          A hand-picked list of safe-to-remove Microsoft Store apps. Each removal is per-user and reinstallable from the Store.
        </div>
        {!data && error ? <LoadFailed what="the installed-apps list" onRetry={refresh} busy={loading} />
          : !data ? <div style={{ fontSize: 12, color: 'var(--text3)' }} role="status">Checking which apps are installed…</div>
          : apps.length === 0 ? <div style={{ fontSize: 12, color: 'var(--text3)' }}>Catalog unavailable.</div>
          : apps.map((a) => <ManagerRow key={a.appx} app={a} onRemoved={refresh} />)}
      </div>
    </>
  );
}

// ── App Installer ────────────────────────────────────────────
function InstallRow({ app }: { app: CatalogApp }) {
  const [busy, setBusy] = useState(false);
  const install = async () => {
    setBusy(true);
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('debloat_install', { id: app.id });
    setBusy(false);
    if (res?.ok) { showNotif(res.msg ?? `${app.name} installed`, '✓'); addAudit('APP INSTALL', res.msg ?? app.name, 'ok'); }
    else { showNotif(res?.error || `${app.name} install failed`, '✕'); addAudit('APP INSTALL', `${app.name}: ${res?.error ?? 'failed'}`, 'warn'); }
  };
  return (
    <div className="sec-item">
      <div className="sec-text"><div className="sec-name">{app.name}</div></div>
      <button className="btn btn-primary" style={{ fontSize: 11 }} disabled={busy} onClick={() => void install()}>{busy ? 'Installing…' : '⬇ Install'}</button>
    </div>
  );
}

function AppInstaller() {
  const { data, refresh, loading, error } = useSwr<CatalogResult>('debloat_catalog');
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState<Set<string>>(new Set());
  const apps = data?.apps ?? [];
  const searching = query.trim().length > 0;

  // Category → apps map, in display order.
  const grouped = useMemo(() => {
    const map = new Map<string, CatalogApp[]>();
    for (const a of apps) {
      if (!map.has(a.category)) map.set(a.category, []);
      map.get(a.category)!.push(a);
    }
    return CATEGORY_ORDER.filter((c) => map.has(c)).map((c) => [c, map.get(c)!] as const);
  }, [apps]);

  // Flat search results, only computed while typing.
  const results = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? apps.filter((a) => a.name.toLowerCase().includes(q)) : [];
  }, [apps, query]);

  const toggle = (cat: string) =>
    setOpen((s) => { const n = new Set(s); n.has(cat) ? n.delete(cat) : n.add(cat); return n; });

  return (
    <div className="card mb8">
      <div className="card-title">App Installer (winget)</div>
      <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
        Installed silently via Microsoft's <span style={{ fontFamily: 'var(--mono)' }}>winget</span> with exact package ids — official
        sources only, no bundled extras. Some installs (e.g. Visual Studio) may still show their own UI.
      </div>
      <input
        type="search" aria-label="Search apps" placeholder="🔍 Search apps…" value={query} onChange={(e) => setQuery(e.target.value)}
        style={{ width: '100%', boxSizing: 'border-box', background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '8px 12px', color: 'var(--text)', fontSize: 12, outline: 'none', marginBottom: 12 }}
      />
      <div style={{ maxHeight: '52vh', overflowY: 'auto', paddingRight: 4 }}>
        {!data && error ? (
          <LoadFailed what="the app catalog" onRetry={refresh} busy={loading} />
        ) : !data ? (
          <div style={{ fontSize: 12, color: 'var(--text3)' }} role="status">Loading catalog…</div>
        ) : searching ? (
          // Search mode: results only appear once you start typing.
          results.length === 0
            ? <div style={{ fontSize: 12, color: 'var(--text3)' }}>No apps match "{query}".</div>
            : results.map((a) => <InstallRow key={a.id} app={a} />)
        ) : (
          // Browse mode: clean, collapsible category list (collapsed by default).
          grouped.map(([cat, list]) => {
            const isOpen = open.has(cat);
            return (
              <div key={cat} style={{ marginBottom: 4 }}>
                <button
                  type="button"
                  className="btn-reset"
                  aria-expanded={isOpen}
                  aria-controls={`cat-${cat.replace(/\W+/g, '-')}`}
                  onClick={() => toggle(cat)}
                  style={{ display: 'flex', width: '100%', alignItems: 'center', justifyContent: 'space-between', cursor: 'pointer', padding: '10px 4px', borderBottom: '0.5px solid var(--border)' }}
                >
                  <span style={{ fontSize: 12, fontWeight: 600, color: 'var(--text)' }}>{cat}</span>
                  <span style={{ fontSize: 11, color: 'var(--text3)' }}>{list.length} · <span aria-hidden="true">{isOpen ? '▾' : '▸'}</span></span>
                </button>
                {isOpen && <div id={`cat-${cat.replace(/\W+/g, '-')}`} style={{ paddingTop: 4 }}>{list.map((a) => <InstallRow key={a.id} app={a} />)}</div>}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}

export function DeBloater() {
  const [tab, setTab] = useState<Tab>('manager');
  return (
    <>
      <div className="page-header">
        <div className="page-title">DeBloater</div>
        <div className="page-sub">Uninstall the apps Microsoft pre-loads onto Windows that you never asked for, and install ones you actually want.</div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        <button className={`btn ${tab === 'manager' ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab('manager')}>🧹 App Manager</button>
        <button className={`btn ${tab === 'installer' ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab('installer')}>📦 App Installer</button>
      </div>

      {tab === 'manager' ? <AppManager /> : <AppInstaller />}
    </>
  );
}
