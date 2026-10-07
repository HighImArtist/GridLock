// DeBloater (v3). Two sub-tabs:
//   • App Manager — lists current-user Store/UWP apps split into User-Installed
//     and Microsoft Pre-installed, with manual per-app removal and a curated
//     Auto-Delete (backend allowlist). Removals are per-user and reinstallable
//     from the Store.
//   • App Installer — ~150 apps in WinUtil-style categories with a category
//     filter + search (memoised), installed silently via the allowlisted
//     debloat_install command.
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
import type { FileVerdict } from '../types';

interface RemovableApp { appx: string; name: string; desc: string; auto: boolean; installed: boolean }
interface RemovableResult { ok: boolean; error?: string; apps?: RemovableApp[] }
interface CatalogApp { id: string; name: string; category: string; desc?: string; source?: 'winget' | 'store' | 'steam' | 'github' | 'web' }
interface CatalogResult { ok: boolean; apps?: CatalogApp[]; categories?: string[] }

type Tab = 'manager' | 'installer';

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
        <div className="sec-name">
          {app.name}
          {app.auto && <span className="sec-badge badge-neutral" title="Included in Auto-delete bloatware">auto</span>}
        </div>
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
  const autoTargets = apps.filter((a) => a.auto && a.installed).map((a) => a.name);

  const autoDelete = () =>
    showConfirm(
      'Auto-Delete common bloatware?',
      autoTargets.length
        ? `Removes these for the current user: ${autoTargets.join(', ')}.\n\nOnly apps marked "auto" are touched — Paint, Camera, Calculator, Xbox, Outlook, Phone Link and anything system-critical are left alone. All are reinstallable from the Microsoft Store.`
        : 'None of the apps marked "auto" are installed for this user, so there is nothing to remove.',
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
          Hand-picked, safe-to-remove Store apps. Removal is per-user and reinstallable from the Store; Auto-delete removes only
          the apps marked <b>auto</b>. Edge and WebView2 (which GridLock runs on), OneDrive, the Store, Photos and the Xbox
          sign-in components that games need are never on this list.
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
  type InstallRes = { ok: boolean; msg?: string; error?: string; needs_confirm?: boolean; sha256?: string; verdict?: FileVerdict };
  const done = (res: InstallRes | null | undefined) => {
    if (res?.ok) { showNotif(res.msg ?? `${app.name} installed`, '✓'); addAudit('APP INSTALL', res.msg ?? app.name, 'ok'); }
    else { showNotif(res?.error || `${app.name} install failed`, '✕'); addAudit('APP INSTALL', `${app.name}: ${res?.error ?? 'failed'}`, 'warn'); }
  };
  const install = async () => {
    setBusy(true);
    const res = await invoke<InstallRes>('debloat_install', { id: app.id });
    setBusy(false);
    // A direct download that isn't clean: show GridLock's verdict and let the
    // user decide. The backend only opens the exact file (by SHA256) it checked.
    if (res?.needs_confirm && res.verdict && res.sha256) {
      const v = res.verdict;
      const why = v.reasons.filter((r) => r.tone === 'bad' || r.tone === 'warn').map((r) => `• ${r.text}`).join('\n');
      const sha = res.sha256;
      showConfirm(
        `${app.name}: ${v.level}`,
        `${v.headline}.\n\n${why}\n\nThis is the official release from the project's GitHub page. Open it anyway?`,
        async () => { setBusy(true); const r2 = await invoke<InstallRes>('debloat_install', { id: app.id, confirm: sha }); setBusy(false); done(r2); },
        undefined,
        { confirmLabel: 'Open installer', cancelLabel: 'Cancel' },
      );
      return;
    }
    done(res);
  };
  const action = app.source === 'steam' ? 'Install in Steam' : app.source === 'web' ? 'Open download page' : app.source === 'github' ? 'Download' : 'Install';
  return (
    <div className="sec-item">
      <AppIcon id={app.id} />
      <div className="sec-text">
        <div className="sec-name">
          {app.name}
          {app.source === 'store' && <span className="sec-badge badge-neutral" title="Installs from the Microsoft Store">store</span>}
          {app.source === 'steam' && <span className="sec-badge badge-neutral" title="Opens Steam's install dialog; the game downloads in Steam">steam</span>}
          {app.source === 'github' && <span className="sec-badge badge-neutral" title="Downloads the official GitHub release and scans it before opening">github</span>}
          {app.source === 'web' && <span className="sec-badge badge-neutral" title="Opens the official download page; the EXE Interceptor scans the file">web</span>}
        </div>
        {app.desc && <div className="sec-desc">{app.desc}</div>}
      </div>
      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void install()} aria-label={`${action} ${app.name}`}>
        {!busy && <Download aria-hidden strokeWidth={1.75} />}{busy ? (app.source === 'github' ? 'Downloading & scanning…' : 'Installing…') : action}
      </button>
    </div>
  );
}

const ALL = 'all';

function AppInstaller() {
  const { data, refresh, loading, error } = useSwr<CatalogResult>('debloat_catalog');
  const [query, setQuery] = useState('');
  const [cat, setCat] = useState<string>(ALL);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const apps = useMemo(() => data?.apps ?? [], [data]);
  const q = query.trim().toLowerCase();

  // Category order comes from the backend; any stray category is appended.
  const order = useMemo(() => {
    const listed = data?.categories ?? [];
    const extra = [...new Set(apps.map((a) => a.category))].filter((c) => !listed.includes(c));
    return [...listed, ...extra];
  }, [data, apps]);

  // Lower-cased haystack per app, built once per catalog load.
  const hay = useMemo(() => new Map(apps.map((a) => [a.id, `${a.name} ${a.desc ?? ''} ${a.category}`.toLowerCase()])), [apps]);

  // Category → apps, in display order (browse mode).
  const grouped = useMemo(() => {
    const map = new Map<string, CatalogApp[]>();
    for (const a of apps) {
      if (!map.has(a.category)) map.set(a.category, []);
      map.get(a.category)!.push(a);
    }
    return order.filter((c) => map.has(c)).map((c) => [c, map.get(c)!] as const);
  }, [apps, order]);

  // Flat list once a category is picked or a search is typed. Every word must match.
  const filtered = useMemo(() => {
    if (cat === ALL && !q) return [];
    const words = q.split(/\s+/).filter(Boolean);
    return apps.filter((a) => (cat === ALL || a.category === cat) && words.every((w) => hay.get(a.id)!.includes(w)));
  }, [apps, hay, cat, q]);

  const toggle = (c: string) =>
    setOpen((s) => { const n = new Set(s); if (n.has(c)) n.delete(c); else n.add(c); return n; });
  const browsing = cat === ALL && !q;

  return (
    <div className="card">
      <div className="card-title">
        <Download aria-hidden strokeWidth={1.75} />
        App installer
        {apps.length > 0 && <span className="opt-title-meta">{browsing ? `${apps.length} packages` : `${filtered.length} of ${apps.length}`}</span>}
      </div>
      <div className="opt-card-sub">
        Installed silently with <code>winget</code> using exact package ids — official sources only. Some installers (e.g. Visual Studio) still show their own UI.
        Catalog cross-checked against Chris Titus Tech’s WinUtil (MIT).
      </div>
      <div className="flex-gap8 opt-filter">
        <div className="opt-search">
          <Search aria-hidden size={14} strokeWidth={1.75} />
          <input type="search" aria-label="Search apps" placeholder="Search apps" value={query} onChange={(e) => setQuery(e.target.value)} />
        </div>
        <select aria-label="Category" value={cat} onChange={(e) => setCat(e.target.value)}>
          <option value={ALL}>All categories</option>
          {grouped.map(([c, list]) => <option key={c} value={c}>{c} ({list.length})</option>)}
        </select>
      </div>
      <div className="opt-scroll">
        {!data && error ? (
          <LoadFailed what="the app catalog" onRetry={refresh} busy={loading} />
        ) : !data ? (
          <div className="empty" role="status">Loading catalog…</div>
        ) : !browsing ? (
          filtered.length === 0
            ? <div className="empty">No apps match{q ? ` "${query}"` : ''}{cat !== ALL ? ` in ${cat}` : ''}.</div>
            : filtered.map((a) => <InstallRow key={a.id} app={a} />)
        ) : (
          // Browse mode: collapsible category list (collapsed by default).
          grouped.map(([c, list]) => {
            const isOpen = open.has(c);
            const Chevron = isOpen ? ChevronDown : ChevronRight;
            const domId = `cat-${c.replace(/\W+/g, '-')}`;
            return (
              <div key={c}>
                <button type="button" className="btn-reset opt-cat" aria-expanded={isOpen} aria-controls={domId} onClick={() => toggle(c)}>
                  <Chevron aria-hidden size={14} strokeWidth={1.75} />
                  <span className="opt-cat-name">{c}</span>
                  <span className="num opt-cat-count">{list.length}</span>
                </button>
                {isOpen && <div id={domId}>{list.map((a) => <InstallRow key={a.id} app={a} />)}</div>}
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
