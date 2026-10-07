// React registry-tweak rows for System Tweaks, Registry Editor and Game FPS
// Boost. Every tweak is a real `apply_registry` write (backend allowlist) with a
// `read_registry` round-trip so the ON/OFF badge reflects reality, not intent.
// Multi-value tweaks carry companion writes in also_on/also_off. Mirrors the v2
// tweakrows.ts logic exactly, minus the manual DOM painting.
//
// Exposes an imperative `applyAll(dir)` via ref so panels (Game FPS Boost) can
// drive a bulk Boost/Revert across every row and have the badges refresh.
import { forwardRef, useEffect, useImperativeHandle, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { isElevated, tweakNeedsAdmin } from '../ui/elevation';
import type { RegTweak, RegWrite, TweakState } from '../ui/tweakrows';
import { takeFocus } from '../ui/focus';
import { Switch } from './Controls';
import { Undo2 } from 'lucide-react';

export interface TweakRowsHandle {
  /** Apply every row in order; resolves with how many writes stuck vs failed. */
  applyAll: (dir: 'on' | 'off', opts?: { skip?: string[] }) => Promise<{ ok: number; failed: number }>;
}

async function readState(s: RegTweak): Promise<TweakState> {
  const r = await invoke<{ ok: boolean; exists: boolean; value: string }>('read_registry', { key: s.key, name: s.value_name });
  if (r?.ok && !r.exists && s.off.remove) return 'off';
  if (!r?.ok || !r.exists) return 'default';
  if (r.value === s.on.value) return 'on';
  if (r.value === s.off.value) return 'off';
  return 'default';
}

export const TweakRows = forwardRef<TweakRowsHandle, { tweaks: RegTweak[]; auditTag: string; quiet?: boolean }>(
  function TweakRows({ tweaks, auditTag, quiet = false }, ref) {
    const [states, setStates] = useState<Record<string, TweakState | undefined>>(() => {
      const seed: Record<string, TweakState | undefined> = {};
      for (const s of tweaks) {
        try { seed[s.id] = (sessionStorage.getItem(`gl-tweak:${s.id}`) as TweakState | null) ?? undefined; } catch { /* best-effort */ }
      }
      return seed;
    });

    const setState = (id: string, st: TweakState) => {
      setStates((prev) => ({ ...prev, [id]: st }));
      try { sessionStorage.setItem(`gl-tweak:${id}`, st); } catch { /* best-effort */ }
    };

    // Tweaks applied this session show an inline Undo that reverts to the
    // captured original via the restore manifest. (The Restore Points panel
    // covers everything, including points captured in earlier sessions.)
    const [undoable, setUndoable] = useState<Set<string>>(() => new Set());
    const markUndoable = (id: string) => setUndoable((prev) => prev.has(id) ? prev : new Set(prev).add(id));
    const clearUndoable = (id: string) => setUndoable((prev) => { if (!prev.has(id)) return prev; const n = new Set(prev); n.delete(id); return n; });

    // Whether we're elevated — drives the per-row "needs admin" hint on HKLM
    // tweaks. Defaults to true so nothing flashes before the check resolves.
    const [elevated, setElevated] = useState(true);
    useEffect(() => {
      let alive = true;
      void isElevated().then((e) => { if (alive) setElevated(e); });
      return () => { alive = false; };
    }, []);

    useEffect(() => {
      let alive = true;
      void Promise.all(tweaks.map(async (s) => {
        const live = await readState(s);
        if (alive) setState(s.id, live);
      }));
      return () => { alive = false; };
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [tweaks]);

    // Single tweak write. `quiet` suppresses per-row toasts during a bulk apply.
    async function applyOne(s: RegTweak, dir: 'on' | 'off'): Promise<boolean> {
      const primary = s[dir];
      const writes: RegWrite[] = [
        { key: s.key, value_name: s.value_name, value: primary.value, kind: primary.kind, remove: dir === 'off' && s.off.remove },
        ...(dir === 'on' ? s.also_on ?? [] : s.also_off ?? []),
      ];
      for (const w of writes) {
        // Pass the tweak id/label so the backend captures the ORIGINAL value to
        // the restore manifest before writing (individual + full rollback).
        // `remove` writes delete the value instead (policy back to "not configured");
        // the backend captures the original first, exactly like apply_registry.
        const res = w.remove
          ? await invoke<{ ok: boolean; error?: string }>('remove_registry', { key: w.key, name: w.value_name, id: s.id, label: s.name })
          : await invoke<{ ok: boolean; error?: string }>('apply_registry', { key: w.key, name: w.value_name, value: w.value, kind: w.kind, id: s.id, label: s.name });
        if (!res?.ok) {
          const msg = res?.error || 'Write failed (admin rights may be required)';
          showNotif(msg, '✕');
          addAudit(auditTag, `${s.name}: ${msg}`, 'warn');
          setState(s.id, await readState(s));
          return false;
        }
      }
      setState(s.id, await readState(s));
      markUndoable(s.id);
      return true;
    }

    // Revert a just-applied tweak to its captured original (deletes the value if
    // it had no original). restore_one reverts every value captured under this id.
    async function restoreOne(s: RegTweak) {
      const res = await invoke<{ ok: boolean; restored?: number; error?: string }>('restore_one', { id: s.id });
      if (res?.ok) {
        clearUndoable(s.id);
        setState(s.id, await readState(s));
        if (!quiet) showNotif(`${s.name}: restored original`, '↩');
        addAudit(auditTag, `${s.name}: restored original value`, 'ok');
      } else {
        showNotif(res?.error || 'Nothing to restore for this tweak', '✕');
        addAudit(auditTag, `${s.name}: ${res?.error ?? 'restore failed'}`, 'warn');
      }
    }

    async function apply(s: RegTweak, dir: 'on' | 'off') {
      const ok = await applyOne(s, dir);
      if (!ok) return;
      const suffix = s.reboot ? ' (reboot required)' : s.relog ? ' (sign out/in to fully apply)' : '';
      const note = `${s.name}: ${dir === 'on' ? 'enabled' : 'disabled'}${suffix}`;
      if (!quiet) showNotif(note, '✓');
      addAudit(auditTag, note, 'ok');
    }

    useImperativeHandle(ref, () => ({
      applyAll: async (dir, opts) => {
        let ok = 0; let failed = 0;
        for (const s of tweaks) {
          if (opts?.skip?.includes(s.id)) continue;
          if (await applyOne(s, dir)) ok++; else failed++;
        }
        return { ok, failed };
      },
    }), [tweaks]);

    // Ctrl+K jump: if the palette asked for one of these tweaks, scroll it into
    // view, flash the row and focus its switch.
    useEffect(() => {
      const id = takeFocus(tweaks.map((t) => t.id));
      if (!id) return;
      requestAnimationFrame(() => {
        const row = document.getElementById(`tweak-${id}`);
        row?.scrollIntoView({ block: 'center' });
        row?.classList.add('flash');
        row?.querySelector<HTMLInputElement>('input[role="switch"]')?.focus();
      });
    }, [tweaks]);

    const [busy, setBusy] = useState<string | null>(null);
    const toggle = async (s: RegTweak, on: boolean) => {
      setBusy(s.id);
      await apply(s, on ? 'on' : 'off');
      setBusy(null);
    };

    return (
      <>
        {tweaks.map((s) => {
          const st = states[s.id];
          const needsAdmin = !elevated && tweakNeedsAdmin([
            s.key,
            ...(s.also_on ?? []).map((w) => w.key),
            ...(s.also_off ?? []).map((w) => w.key),
          ]);
          const stateText = st === 'on' ? 'on' : st === 'off' ? 'off' : st === 'default' ? 'not set' : '…';
          return (
            <div className="sec-item" key={s.id} id={`tweak-${s.id}`}>
              <div className="sec-text">
                <div className="sec-name">
                  {s.name}
                  {needsAdmin && (
                    <span className="sec-badge badge-warn" title="System-wide setting — restart as administrator to change it">needs admin</span>
                  )}
                  {(s.reboot || s.relog) && (
                    <span className="sec-badge badge-neutral" title={s.reboot ? 'Takes effect after a restart' : 'Takes effect after signing out and back in'}>
                      {s.reboot ? 'restart' : 'sign out'}
                    </span>
                  )}
                </div>
                <div className="sec-desc">{s.desc}</div>
              </div>
              {undoable.has(s.id) && (
                <button type="button" className="btn btn-quiet" title="Restore this setting's original value" onClick={() => void restoreOne(s)}>
                  <Undo2 aria-hidden /> Undo
                </button>
              )}
              <span className={`sec-badge ${st === 'on' ? 'badge-ok' : 'badge-neutral'}`} style={{ minWidth: 58, justifyContent: 'flex-end' }} aria-hidden>
                {busy === s.id ? 'saving' : stateText}
              </span>
              <Switch
                label={`${s.name}: ${stateText}`}
                checked={st === 'on'}
                disabled={busy === s.id || st === undefined}
                onChange={(next) => void toggle(s, next)}
              />
            </div>
          );
        })}
      </>
    );
  },
);
