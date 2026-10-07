// DeBloater (v3). Two sub-tabs:
//   • App Manager — lists current-user Store/UWP apps split into User-Installed
//     and Microsoft Pre-installed, with manual per-app removal and a curated
//     Auto-Delete (backend allowlist). Removals are per-user and reinstallable
//     from the Store.
//   • App Installer — live-filtered, scrollable, categorized winget catalog;
//     installs run silently via the allowlisted debloat_install command.
// All system actions live in the Rust `debloat` module; this panel only selects.
import { AppIcon } from '../components/AppIcon';
import { useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, Download, PackageMinus, RefreshCw, Search, Trash2, TriangleAlert } from 'lucide-react';
import { Seg } from '../components/Controls';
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
      <AppIcon id={app.appx} />
      <div className="sec-text">
        <div className="sec-name">{app.name}</div>
        <div className="sec-desc">{app.desc}</div>
      </div>
      <span className={`sec-badge ${app.installed ? 'badge-ok' : 'badge-neutral'}`}>{busy ? 'removing' : app.installed ? 'installed' : 'not installed'}</span>
      <button type="button" className="btn btn-quiet opt-remove" disabled={busy || !app.installed} onClick={remove} aria-label={`Remove ${app.name}`}>
        <Trash2 aria-hidden strokeWidth={1.75} /> Remove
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
      {data && data.ok === false && (
        <div className="alert alert-warn">
          <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>{data.error ?? 'Could not read installed apps.'}</div>
        </div>
      )}

      <div className="card">
        <div className="card-title">
          <PackageMinus aria-hidden strokeWidth={1.75} />
          Removable apps
          {apps.length > 0 && <span className="opt-title-meta">{installedCount} of {apps.length} installed</span>}
          <div className="card-actions flex-gap8">
            <button type="button" className="btn btn-quiet" onClick={() => refresh()} aria-label="Refresh app list">
              <RefreshCw aria-hidden strokeWidth={1.75} /> Refresh
            </button>
            <button type="button" className="btn btn-danger" disabled={autoBusy} onClick={autoDelete}>
              <Trash2 aria-hidden strokeWidth={1.75} /> {autoBusy ? 'Removing…' : 'Auto-delete bloatware'}
            </button>
          </div>
        </div>
        <div className="opt-card-sub">
          Hand-picked, safe-to-remove Store apps. Removal is per-user and reinstallable from the Store; Auto-delete removes a
          conservative curated set and never touches system-critical apps.
        </div>
        {!data && error ? <LoadFailed what="the installed-apps list" onRetry={refresh} busy={loading} />
          : !data ? <div className="empty" role="status">Checking which apps are installed…</div>
          : apps.length === 0 ? <div className="empty">Catalog unavailable.</div>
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
      <AppIcon id={app.id} />
      <div className="sec-text"><div className="sec-name">{app.name}</div></div>
      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void install()} aria-label={`Install ${app.name}`}>
        {!busy && <Download aria-hidden strokeWidth={1.75} />}{busy ? 'Installing…' : 'Install'}
      </button>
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
    <div className="card">
      <div className="card-title">
        <Download aria-hidden strokeWidth={1.75} />
        App installer
        {apps.length > 0 && <span className="opt-title-meta">{apps.length} packages</span>}
      </div>
      <div className="opt-card-sub">
        Installed silently with <code>winget</code> using exact package ids — official sources only. Some installers (e.g. Visual Studio) still show their own UI.
      </div>
      <div className="opt-search">
        <Search aria-hidden size={14} strokeWidth={1.75} />
        <input type="search" aria-label="Search apps" placeholder="Search apps" value={query} onChange={(e) => setQuery(e.target.value)} />
      </div>
      <div className="opt-scroll">
        {!data && error ? (
          <LoadFailed what="the app catalog" onRetry={refresh} busy={loading} />
        ) : !data ? (
          <div className="empty" role="status">Loading catalog…</div>
        ) : searching ? (
          // Search mode: results only appear once you start typing.
          results.length === 0
            ? <div className="empty">No apps match "{query}".</div>
            : results.map((a) => <InstallRow key={a.id} app={a} />)
        ) : (
          // Browse mode: clean, collapsible category list (collapsed by default).
          grouped.map(([cat, list]) => {
            const isOpen = open.has(cat);
            const Chevron = isOpen ? ChevronDown : ChevronRight;
            return (
              <div key={cat}>
                <button
                  type="button"
                  className="btn-reset opt-cat"
                  aria-expanded={isOpen}
                  aria-controls={`cat-${cat.replace(/\W+/g, '-')}`}
                  onClick={() => toggle(cat)}
                >
                  <Chevron aria-hidden size={14} strokeWidth={1.75} />
                  <span className="opt-cat-name">{cat}</span>
                  <span className="num opt-cat-count">{list.length}</span>
                </button>
                {isOpen && <div id={`cat-${cat.replace(/\W+/g, '-')}`}>{list.map((a) => <InstallRow key={a.id} app={a} />)}</div>}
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
        <div className="page-sub">Remove the apps Windows pre-loads that you never asked for, and install the ones you want.</div>
      </div>

      <Seg<Tab>
        label="DeBloater section"
        value={tab}
        onChange={setTab}
        options={[{ id: 'manager', label: 'App manager', icon: PackageMinus }, { id: 'installer', label: 'App installer', icon: Download }]}
      />

      {tab === 'manager' ? <AppManager /> : <AppInstaller />}
    </>
  );
}
