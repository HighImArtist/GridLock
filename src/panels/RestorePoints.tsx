// Restore Points (v3). The user-facing surface for the restore manifest the
// backend writes on every reversible tweak (apply_registry captures the ORIGINAL
// value before writing). Drives the already-proven restore_one / restore_all /
// list_manifest commands. No backend work — this only exposes what exists.
//
// Entries are keyed by tweak `id`; a multi-value tweak produces several manifest
// entries that share one id (each a distinct key\name). restore_one(id) reverts
// the whole group, so the UI groups by id = one logical restore point per tweak.
//
// The backend keeps two stores — the protected system one (elevated GridLock)
// and a per-user one (HKCU tweaks made without admin) — and lists both; each
// entry says which it came from in `store`. `note` explains when the system one
// can't be read without admin.
import { useEffect, useState } from 'react';
import { History, Info, RefreshCw, RotateCcw, TriangleAlert, Undo2 } from 'lucide-react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';

interface RegValue { type: 'Dword' | 'Sz' | 'Raw'; data: unknown }
interface RestoreTarget {
  domain: string;
  key?: string; name?: string; original?: RegValue | null; // Registry
  instance_path?: string;       // InterruptPolicy
  setting_id?: number;          // NvapiDrs
  element?: string;             // BcdElement
}
interface ManifestEntry { id: string; label: string; captured_at: number; target: RestoreTarget; reboot_to_revert: boolean; store?: 'machine' | 'user' }

// `watchdog_status`: a reboot-to-revert change (MSI / IRQ affinity) waiting for
// its first boot. gridlock-svc rolls it back if `threshold` boots in a row
// never reach the desktop.
interface WatchdogStatus { ok: boolean; armed: boolean; boot_count?: number; threshold?: number; reason?: string; armed_at?: number }

interface RestorePoint { id: string; label: string; latest: number; count: number; reboot: boolean; targets: string[] }

function ago(secs: number): string {
  const now = Math.floor(Date.now() / 1000);
  const d = Math.max(0, now - secs);
  if (d < 60) return `${d}s ago`;
  if (d < 3600) return `${Math.floor(d / 60)}m ago`;
  if (d < 86400) return `${Math.floor(d / 3600)}h ago`;
  return `${Math.floor(d / 86400)}d ago`;
}

function describe(t: RestoreTarget): string {
  switch (t.domain) {
    case 'Registry':
      return t.key ? `${t.key}\\${t.name ?? ''} (${t.original == null ? 'delete' : 'revert'})` : 'Registry';
    case 'InterruptPolicy':
      return `MSI / IRQ affinity — ${t.instance_path ?? 'device'}`;
    case 'NvapiDrs':
      return `NVIDIA 3D setting ${t.setting_id != null ? `0x${t.setting_id.toString(16).padStart(8, '0')}` : ''}`.trim();
    case 'PowerActiveScheme':
      return 'Active power plan';
    case 'PowerValueIndex':
      return 'Power-plan value';
    case 'TcpAutotuning':
      return `TCP auto-tuning level (back to "${t.original ?? 'normal'}")`;
    case 'QosThrottlePolicies':
      return 'Upload throttle policies (removed on restore, gone after reboot)';
    case 'BcdElement':
      return `Boot config — ${t.element ?? 'element'}`;
    default:
      return t.domain;
  }
}

function group(entries: ManifestEntry[]): RestorePoint[] {
  const map = new Map<string, RestorePoint>();
  for (const e of entries) {
    const g = map.get(e.id) ?? { id: e.id, label: e.label, latest: 0, count: 0, reboot: false, targets: [] };
    g.count += 1;
    g.latest = Math.max(g.latest, e.captured_at);
    g.reboot = g.reboot || e.reboot_to_revert;
    g.targets.push(describe(e.target));
    map.set(e.id, g);
  }
  // Newest restore point first.
  return [...map.values()].sort((a, b) => b.latest - a.latest);
}

export function RestorePoints() {
  const [points, setPoints] = useState<RestorePoint[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null); // id being restored, or '*' for all
  const [warning, setWarning] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [wd, setWd] = useState<WatchdogStatus | null>(null);

  async function refresh() {
    const [res, w] = await Promise.all([
      invoke<{ ok: boolean; entries?: ManifestEntry[]; error?: string; warning?: string | null; note?: string | null }>('list_manifest'),
      invoke<WatchdogStatus>('watchdog_status'),
    ]);
    if (res?.ok) { setPoints(group(res.entries ?? [])); setWarning(res.warning ?? null); setNote(res.note ?? null); }
    else { setPoints([]); showNotif(res?.error || 'Could not read restore manifest', '✕'); }
    setWd(w ?? null);
  }

  function keepPendingChange() {
    showConfirm(
      'Keep the pending change?',
      'This turns off the automatic boot rollback for it. If a later boot fails, Windows will NOT undo it for you — you would need Safe Mode or this page to revert it.',
      () => void (async () => {
        const r = await invoke<{ ok: boolean }>('watchdog_disarm');
        if (r?.ok) { showNotif('Change kept — boot rollback turned off', '✓'); addAudit('WATCHDOG', 'Pending boot rollback cancelled by user', 'info'); }
        else showNotif('Could not update the boot watchdog', '✕');
        await refresh();
      })(),
    );
  }

  useEffect(() => { void refresh(); }, []);

  async function restoreOne(p: RestorePoint) {
    setBusy(p.id);
    const res = await invoke<{ ok: boolean; restored?: number; error?: string }>('restore_one', { id: p.id });
    setBusy(null);
    if (res?.ok) {
      showNotif(`Restored “${p.label}”${p.reboot ? ' (reboot to fully apply)' : ''}`, '↩');
      addAudit('RESTORE', `Restored ${p.label} (${res.restored ?? p.count} value(s))`, 'ok');
    } else {
      showNotif(res?.error || 'Restore failed', '✕');
      addAudit('RESTORE', `${p.label}: ${res?.error ?? 'restore failed'}`, 'warn');
    }
    await refresh();
  }

  function restoreAllClicked() {
    if (!points?.length) return;
    showConfirm(
      'Restore everything?',
      `This reverts all ${points.length} restore point(s) to their original values, newest first. Tweaks marked “reboot” need a restart to fully apply.`,
      () => void restoreAll(),
    );
  }

  async function restoreAll() {
    setBusy('*');
    const res = await invoke<{ ok: boolean; restored?: number; total?: number; error?: string }>('restore_all');
    setBusy(null);
    if (res?.ok) {
      showNotif(`Restored ${res.restored ?? 0} of ${res.total ?? 0} restore point(s)`, '↩');
      addAudit('RESTORE', `Restore all: ${res.restored ?? 0}/${res.total ?? 0} reverted`, 'ok');
    } else {
      showNotif(res?.error || 'Some items could not be restored', '✕');
      addAudit('RESTORE', `Restore all partial: ${res?.error ?? 'unknown error'}`, 'warn');
    }
    await refresh();
  }

  const empty = points !== null && points.length === 0;

  return (
    <>
      <div className="page-header">
        <div className="page-title">Restore Points</div>
        <div className="page-sub">GridLock records each setting's original value before changing it. Undo one change, or everything.</div>
        <div className="page-actions">
          <button type="button" className="btn btn-quiet" disabled={busy !== null} onClick={() => void refresh()}>
            <RefreshCw aria-hidden strokeWidth={1.75} /> Refresh
          </button>
          <button type="button" className="btn btn-danger" disabled={busy !== null || empty || points === null} onClick={restoreAllClicked}>
            <RotateCcw aria-hidden strokeWidth={1.75} /> {busy === '*' ? 'Restoring…' : 'Restore all'}
          </button>
        </div>
      </div>

      {wd?.armed && (
        <div className="card mb8" role="status">
          <div className="card-title">
            <History size={16} strokeWidth={1.75} aria-hidden className="opt-title-icon" />
            Waiting for a reboot to confirm
            <span className="sec-badge badge-blue opt-title-badge">watchdog armed</span>
            <button type="button" className="btn btn-ghost" disabled={busy !== null} onClick={keepPendingChange}>Keep change now</button>
          </div>
          <div className="opt-body">
            <b>{wd.reason || 'A boot-level change'}</b> takes effect on the next restart. If Windows fails to reach the desktop
            {' '}<span className="num">{wd.threshold ?? 3}</span> times in a row, GridLock's boot watchdog rolls it back automatically
            {wd.boot_count ? <> (<span className="num">{wd.boot_count}</span> failed boot{wd.boot_count > 1 ? 's' : ''} so far)</> : ''}. A normal sign-in confirms it.
          </div>
        </div>
      )}

      {warning && (
        <div className="alert alert-warn" role="status">
          <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>{warning}</div>
        </div>
      )}

      {note && (
        <div className="alert alert-info" role="status">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>{note}</div>
        </div>
      )}

      <div className="card">
        <div className="card-title">
          <History aria-hidden strokeWidth={1.75} />
          Saved restore points
          {points && points.length > 0 && <span className="meta">{points.length} {points.length === 1 ? 'point' : 'points'}</span>}
        </div>
        <div className="opt-card-sub">
          The exact original value (or "did not exist") is captured first, so a restore is byte-for-byte. Captures are first-write-wins — re-applying never overwrites the true original.
        </div>
        {points === null ? (
          <div className="empty" role="status">Reading restore manifest…</div>
        ) : empty ? (
          <div className="empty">
            No restore points yet. Apply a tweak in System Tweaks, Game FPS Boost or the Registry Editor and its original value is captured here.
          </div>
        ) : (
          points.map((p) => (
            <div className="sec-item" key={p.id}>
              <span className="sec-icon"><History size={16} strokeWidth={1.75} aria-hidden /></span>
              <div className="sec-text">
                <div className="sec-name">
                  {p.label}
                  <span className="sec-badge badge-neutral">{p.count} value{p.count === 1 ? '' : 's'}</span>
                  {p.reboot && (
                    <span className="sec-badge badge-warn" title="A restart is needed to fully revert this">restart</span>
                  )}
                </div>
                <div className="sec-desc opt-targets">{p.targets.join('  ·  ')}</div>
              </div>
              <span className="num opt-ago" title={new Date(p.latest * 1000).toLocaleString()}>{ago(p.latest)}</span>
              <button type="button" className="btn btn-quiet" disabled={busy !== null} onClick={() => void restoreOne(p)} aria-label={`Undo ${p.label}`}>
                <Undo2 aria-hidden strokeWidth={1.75} /> {busy === p.id ? 'Restoring…' : 'Undo'}
              </button>
            </div>
          ))
        )}
      </div>
    </>
  );
}
