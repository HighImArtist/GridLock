// Drivers tab (drivers.rs): problem devices with what their error code means,
// driver updates offered by Windows Update (search + install selected, streamed
// progress), installed driver inventory, and the GPU vendor's official tool.
// Search, install and inventory state live at module level so a 10-minute
// install survives navigating away and back.
import { useEffect } from 'react';
import {
  CircleCheck, Copy, Cpu, Download, HardDrive, MonitorCog, Network, Plug, RefreshCw, Search, TriangleAlert, Volume2,
  type LucideIcon,
} from 'lucide-react';
import { invoke, listen } from '../../ipc';
import { showNotif } from '../../ui/notify';
import { addAudit } from '../../ui/audit';
import { showConfirm } from '../../ui/confirm';
import { createStore, useStore } from '../../ui/jobs';
import { openWindowsPage } from './Diagnose';
import type {
  DriverCategory, DriverInstallDone, DriverInstallProgress, DriverInventory, DriverSearch,
} from '../../types';

const CAT: Record<DriverCategory, { label: string; icon: LucideIcon }> = {
  gpu: { label: 'Graphics', icon: MonitorCog },
  chipset: { label: 'Chipset', icon: Cpu },
  network: { label: 'Network', icon: Network },
  audio: { label: 'Audio', icon: Volume2 },
  storage: { label: 'Storage controllers', icon: HardDrive },
};

const invJob = createStore<{ loading: boolean; data: DriverInventory | null }>({ loading: false, data: null });
const searchJob = createStore<{ running: boolean; data: DriverSearch | null; selected: string[] }>({ running: false, data: null, selected: [] });
const installJob = createStore<{ running: boolean; status: string; index: number; total: number; done: DriverInstallDone | null }>({
  running: false, status: '', index: 0, total: 0, done: null,
});

async function loadInventory(rescan = false) {
  if (invJob.get().loading) return;
  invJob.set((s) => ({ ...s, loading: true }));
  if (rescan) await invoke('ts_driver_scan');
  const data = await invoke<DriverInventory>('drv_inventory');
  invJob.set({ loading: false, data: data ?? { ok: false, error: 'Could not read the driver inventory.' } });
}

async function searchUpdates() {
  if (searchJob.get().running) return;
  searchJob.set((s) => ({ ...s, running: true }));
  const data = await invoke<DriverSearch>('drv_wu_search');
  const res = data ?? { ok: false, error: 'Windows Update did not answer.' };
  searchJob.set({ running: false, data: res, selected: [] });
  if (res.ok) addAudit('DRIVERS', `Windows Update: ${res.updates?.length ?? 0} driver update(s) offered`, 'info');
}

function fmtSize(b: number): string {
  if (!b) return '';
  return b >= 1 << 30 ? `${(b / (1 << 30)).toFixed(1)} GB` : `${Math.max(0.1, b / (1 << 20)).toFixed(1)} MB`;
}

async function startInstall(ids: string[]) {
  if (installJob.get().running || ids.length === 0) return;
  installJob.set({ running: true, status: 'Starting…', index: 0, total: ids.length, done: null });
  let unsub = () => {};
  const [offP, offD] = await Promise.all([
    listen<DriverInstallProgress>('driver_install_progress', (e) => {
      const p = e.payload;
      const status = p.stage === 'search'
        ? (p.msg ?? 'Looking up updates')
        : `${p.stage === 'download' ? 'Downloading' : 'Installing'} ${p.index ?? '?'} of ${p.total ?? '?'}: ${p.title ?? ''}`;
      installJob.set((s) => ({ ...s, status, index: p.index ?? s.index, total: p.total ?? s.total }));
    }),
    listen<DriverInstallDone>('driver_install_done', (e) => {
      unsub();
      const d = e.payload;
      installJob.set({ running: false, status: '', index: 0, total: 0, done: d });
      const okN = d.results.filter((r) => r.ok).length;
      if (d.ok) {
        showNotif(`Driver updates: ${okN} of ${d.results.length} installed${d.reboot ? ' — restart required' : ''}`, okN === d.results.length ? '✓' : '⚠');
        addAudit('DRIVERS', `Installed ${okN}/${d.results.length} driver update(s)${d.reboot ? ', restart required' : ''}`, okN === d.results.length ? 'ok' : 'warn');
      } else {
        showNotif(d.error || 'Driver install failed', '✕');
        addAudit('DRIVERS', `Driver install failed: ${d.error ?? 'unknown error'}`, 'warn');
      }
      void searchUpdates();
      void loadInventory();
    }),
  ]);
  unsub = () => { offP(); offD(); };
  const res = await invoke<{ ok: boolean; started?: boolean; needs_admin?: boolean; error?: string }>('drv_wu_install', { ids });
  if (!res?.ok) {
    unsub();
    installJob.set({ running: false, status: '', index: 0, total: 0, done: null });
    showNotif(res?.error || 'Could not start the install', res?.needs_admin ? '⚠' : '✕');
  } else {
    addAudit('DRIVERS', `Installing ${ids.length} driver update(s) from Windows Update`, 'info');
  }
}

async function copy(text: string) {
  try { await navigator.clipboard.writeText(text); showNotif('Link copied', '✓'); }
  catch { showNotif('Copy failed — select the link and copy it manually', '✕'); }
}

export function Drivers() {
  const inv = useStore(invJob);
  const search = useStore(searchJob);
  const install = useStore(installJob);

  useEffect(() => { if (!invJob.get().data) void loadInventory(); }, []);

  const data = inv.data;
  const problems = data?.problems ?? [];
  const updates = search.data?.updates ?? [];
  const selected = new Set(search.selected);
  const toggle = (id: string) => searchJob.set((s) => ({
    ...s, selected: s.selected.includes(id) ? s.selected.filter((x) => x !== id) : [...s.selected, id],
  }));
  const allSelected = updates.length > 0 && updates.every((u) => selected.has(u.id));

  const installClicked = () => {
    const ids = updates.filter((u) => selected.has(u.id)).map((u) => u.id);
    if (!ids.length) return;
    showConfirm(
      `Install ${ids.length} driver update${ids.length === 1 ? '' : 's'}?`,
      'Windows Update downloads and installs the selected drivers — the same packages offered under Settings, Windows Update, Optional updates. Screens may flicker or the network may drop briefly while a driver is replaced, and a restart may be needed. To undo a driver later: Device Manager, the device, Properties, Driver, Roll Back Driver.',
      () => void startInstall(ids),
      undefined,
      { confirmLabel: 'Install' },
    );
  };

  const byCat = (c: DriverCategory) => (data?.drivers ?? []).filter((d) => d.category === c);
  const pct = install.total ? Math.round(((install.index - 0.5) / install.total) * 100) : 0;

  return (
    <>
      <div className="card mb8">
        <div className="card-title">
          <Plug aria-hidden strokeWidth={1.75} />
          Problem devices
          <span className="ts-row-actions ts-title-actions">
            <button type="button" className="btn btn-quiet" onClick={() => void openWindowsPage('device_manager')}>Device Manager</button>
            <button type="button" className="btn btn-ghost" disabled={inv.loading} onClick={() => void loadInventory(true)}>
              <RefreshCw aria-hidden strokeWidth={1.75} /> {inv.loading ? 'Scanning…' : 'Rescan devices'}
            </button>
          </span>
        </div>
        {!data ? <div className="opt-note" role="status">Reading devices and drivers…</div>
          : !data.ok ? <div className="opt-note opt-warn">{data.error ?? 'Could not read devices.'}</div>
          : problems.length === 0
            ? <div className="opt-note opt-ok"><CircleCheck size={14} strokeWidth={1.75} aria-hidden /> No devices report a problem.</div>
            : problems.map((p, i) => (
              <div className="sec-item" key={i}>
                <span className={`sec-icon ${p.code === 22 || p.code === 45 ? '' : 'warn'}`}><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
                <div className="sec-text">
                  <div className="sec-name">{p.name}</div>
                  <div className="sec-desc">{p.class ? `${p.class} — ` : ''}{p.meaning}</div>
                </div>
                <span className={`sec-badge ${p.code === 22 || p.code === 45 ? 'badge-neutral' : 'badge-warn'}`}>code {p.code}</span>
              </div>
            ))}
      </div>

      <div className="card mb8">
        <div className="card-title">
          <Download aria-hidden strokeWidth={1.75} />
          Driver updates from Windows Update
          <span className="meta">install needs administrator</span>
        </div>
        <div className="opt-card-sub">
          Asks Windows Update which signed drivers it has for this PC that are not installed yet — the same list as Settings, Windows Update, Optional updates.
          Vendor tools (below) often carry newer graphics drivers than Windows Update.
        </div>
        <div className="btn-row ts-actions">
          <button type="button" className="btn btn-ghost" disabled={search.running || install.running} onClick={() => void searchUpdates()}>
            <Search aria-hidden strokeWidth={1.75} /> {search.running ? 'Searching Windows Update…' : search.data ? 'Search again' : 'Check for driver updates'}
          </button>
          {updates.length > 0 && (
            <>
              <button type="button" className="btn btn-quiet" disabled={install.running}
                onClick={() => searchJob.set((s) => ({ ...s, selected: allSelected ? [] : updates.map((u) => u.id) }))}>
                {allSelected ? 'Select none' : 'Select all'}
              </button>
              <button type="button" className="btn btn-primary" disabled={install.running || selected.size === 0} onClick={installClicked}>
                <Download aria-hidden strokeWidth={1.75} /> Install selected ({selected.size})
              </button>
            </>
          )}
          <button type="button" className="btn btn-quiet" onClick={() => void openWindowsPage('optional_updates')}>Optional updates in Settings</button>
        </div>
        {search.running && <div className="opt-note" role="status">Searching — this can take a minute or two.</div>}
        {!search.running && search.data && !search.data.ok && <div className="opt-note opt-warn">{search.data.error}</div>}
        {!search.running && search.data?.ok && updates.length === 0 && (
          <div className="opt-note opt-ok"><CircleCheck size={14} strokeWidth={1.75} aria-hidden /> Windows Update has no new drivers for this PC.</div>
        )}
        {updates.map((u) => (
          <label className="sec-item" key={u.id}>
            <input type="checkbox" className="ts-check" checked={selected.has(u.id)} disabled={install.running} onChange={() => toggle(u.id)} aria-label={`Select ${u.title}`} />
            <div className="sec-text">
              <div className="sec-name">{u.title}</div>
              <div className="sec-desc">
                {[u.driver_class, u.provider || u.manufacturer, u.date && `dated ${u.date}`, fmtSize(u.size), u.downloaded && 'already downloaded'].filter(Boolean).join(' · ')}
              </div>
            </div>
            {u.version && <span className="ts-mono">{u.version}</span>}
          </label>
        ))}
        {install.running && (
          <div className="opt-console">
            <div className="opt-status" role="status" aria-live="polite">{install.status}</div>
            <div className="ts-bar" aria-hidden><span style={{ width: `${Math.max(4, pct)}%` }} /></div>
          </div>
        )}
        {install.done && (
          <div className="opt-console">
            {install.done.reboot && (
              <div className="alert alert-warn opt-inset-alert">
                <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
                <div>Restart Windows to finish installing the new drivers.</div>
              </div>
            )}
            {!install.done.ok && <div className="opt-note opt-warn">{install.done.error ?? 'The install failed.'}</div>}
            {install.done.results.map((r) => (
              <div className="sec-item" key={r.id}>
                <div className="sec-text">
                  <div className="sec-name">{r.title}</div>
                  {!r.ok && <div className="sec-desc">{r.stage === 'download' ? 'Download' : 'Install'} {r.status} ({r.hresult}){r.error ? ` — ${r.error}` : ''}</div>}
                </div>
                <span className={`sec-badge ${r.ok ? 'badge-ok' : 'badge-danger'}`}>{r.status}{r.reboot ? ', restart' : ''}</span>
              </div>
            ))}
            {install.done.missing.length > 0 && (
              <div className="opt-note">{install.done.missing.length} selected update(s) were no longer offered by Windows Update and were skipped.</div>
            )}
          </div>
        )}
      </div>

      {(data?.vendor_tools?.length ?? 0) > 0 && (
        <div className="card mb8">
          <div className="card-title"><MonitorCog aria-hidden strokeWidth={1.75} />Graphics driver from the vendor</div>
          <div className="opt-card-sub">
            {(data!.gpus ?? []).map((g) => g.name).join(', ')}. GPU vendors publish newer drivers than Windows Update. GridLock does not download vendor
            drivers; get them from the official tool:
          </div>
          {data!.vendor_tools!.map((t) => (
            <div className="sec-item" key={t.vendor}>
              <div className="sec-text">
                <div className="sec-name">{t.tool}</div>
                <div className="ts-url">{t.url}</div>
              </div>
              <button type="button" className="btn btn-ghost" onClick={() => void copy(t.url)}><Copy aria-hidden strokeWidth={1.75} /> Copy link</button>
            </div>
          ))}
        </div>
      )}

      {data?.ok && (
        <div className="card">
          <div className="card-title">Installed drivers<span className="meta">{data.drivers?.length ?? 0}</span></div>
          {(Object.keys(CAT) as DriverCategory[]).map((c) => {
            const rows = byCat(c);
            if (!rows.length) return null;
            const { label, icon: Icon } = CAT[c];
            return (
              <div key={c}>
                <div className="ts-group">{label}</div>
                {rows.map((d, i) => (
                  <div className="sec-item" key={`${d.name}-${i}`}>
                    <span className="sec-icon"><Icon size={16} strokeWidth={1.75} aria-hidden /></span>
                    <div className="sec-text">
                      <div className="sec-name">{d.name}{!d.signed && <span className="sec-badge badge-warn">unsigned</span>}</div>
                      <div className="sec-desc">{d.provider || 'unknown provider'}{d.date ? ` · ${d.date}` : ''}</div>
                    </div>
                    <span className="ts-mono">{d.version || '—'}</span>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}
