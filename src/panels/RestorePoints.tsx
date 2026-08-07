// Restore Points (v3). The user-facing surface for the restore manifest the
// backend writes on every reversible tweak (apply_registry captures the ORIGINAL
// value before writing). Drives the already-proven restore_one / restore_all /
// list_manifest commands. No backend work — this only exposes what exists.
//
// Entries are keyed by tweak `id`; a multi-value tweak produces several manifest
// entries that share one id (each a distinct key\name). restore_one(id) reverts
// the whole group, so the UI groups by id = one logical restore point per tweak.
import { useEffect, useState } from 'react';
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
interface ManifestEntry { id: string; label: string; captured_at: number; target: RestoreTarget; reboot_to_revert: boolean }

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

  async function refresh() {
    const res = await invoke<{ ok: boolean; entries?: ManifestEntry[]; error?: string }>('list_manifest');
    if (res?.ok) setPoints(group(res.entries ?? []));
    else { setPoints([]); showNotif(res?.error || 'Could not read restore manifest', '✕'); }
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
        <div className="page-sub">Before GridLock changes anything, it writes down what the setting was. Undo any single change here, or put everything back at once.</div>
      </div>

      <div className="card mb8">
        <div className="card-title">Saved Restore Points</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          When you Enable/Disable a tweak, GridLock records the <b>exact original value</b> (or “did not exist”) first, so a restore
          puts the system back byte-for-byte. Captures are <b>first-write-wins</b> — re-applying never overwrites the true original.
        </div>
        <div className="btn-row" style={{ flexWrap: 'wrap' }}>
          <button className="btn btn-ghost" disabled={busy !== null} onClick={() => void refresh()}>🔄 Refresh</button>
          <button className="btn btn-danger" disabled={busy !== null || empty || points === null} onClick={restoreAllClicked}>
            {busy === '*' ? 'Restoring…' : '↩ Restore All'}
          </button>
        </div>

        <div style={{ marginTop: 12 }}>
          {points === null ? (
            <div style={{ fontSize: 12, color: 'var(--text3)' }}>Reading restore manifest…</div>
          ) : empty ? (
            <div style={{ fontSize: 12, color: 'var(--text3)' }}>
              No restore points yet. Apply a tweak in <b>System Tweaks</b>, <b>Game FPS Boost</b> or the <b>Registry Editor</b> and its
              original value is captured here automatically.
            </div>
          ) : (
            points.map((p) => (
              <div className="sec-item" key={p.id}>
                <div className="sec-text">
                  <div className="sec-name">
                    {p.label}
                    <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>
                      {p.count} value{p.count === 1 ? '' : 's'}
                    </span>
                    {p.reboot && (
                      <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }} title="A restart is needed to fully revert this">
                        ⟳ REBOOT
                      </span>
                    )}
                    <span style={{ fontSize: 10, color: 'var(--text3)', marginLeft: 6 }}>captured {ago(p.latest)}</span>
                  </div>
                  <div className="sec-desc" style={{ fontFamily: 'var(--mono)', fontSize: 10.5, wordBreak: 'break-all' }}>
                    {p.targets.join('  •  ')}
                  </div>
                </div>
                <div className="btn-row" style={{ margin: 0 }}>
                  <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={busy !== null} onClick={() => void restoreOne(p)}>
                    {busy === p.id ? 'Restoring…' : '↩ Restore'}
                  </button>
                </div>
              </div>
            ))
          )}
        </div>
      </div>
    </>
  );
}
