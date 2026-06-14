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

export interface TweakRowsHandle {
  applyAll: (dir: 'on' | 'off') => Promise<void>;
}

async function readState(s: RegTweak): Promise<TweakState> {
  const r = await invoke<{ ok: boolean; exists: boolean; value: string }>('read_registry', { key: s.key, name: s.value_name });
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
        { key: s.key, value_name: s.value_name, value: primary.value, kind: primary.kind },
        ...(dir === 'on' ? s.also_on ?? [] : s.also_off ?? []),
      ];
      for (const w of writes) {
        const res = await invoke<{ ok: boolean; error?: string }>('apply_registry', { key: w.key, name: w.value_name, value: w.value, kind: w.kind });
        if (!res?.ok) {
          const msg = res?.error || 'Write failed (admin rights may be required)';
          showNotif(msg, '✕');
          addAudit(auditTag, `${s.name}: ${msg}`, 'warn');
          setState(s.id, await readState(s));
          return false;
        }
      }
      setState(s.id, await readState(s));
      return true;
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
      applyAll: async (dir) => {
        for (const s of tweaks) await applyOne(s, dir);
      },
    }), [tweaks]);

    return (
      <>
        {tweaks.map((s) => {
          const st = states[s.id];
          const needsAdmin = !elevated && tweakNeedsAdmin([
            s.key,
            ...(s.also_on ?? []).map((w) => w.key),
            ...(s.also_off ?? []).map((w) => w.key),
          ]);
          return (
            <div className="sec-item" key={s.id}>
              <div className="sec-text">
                <div className="sec-name">
                  {s.name}
                  <span
                    className={`sec-badge ${st === 'on' ? 'badge-ok' : st === 'off' ? 'badge-danger' : 'badge-neutral'}`}
                    style={{ fontSize: 9, marginLeft: 6 }}
                  >
                    {st === 'on' ? 'ON' : st === 'off' ? 'OFF' : st === 'default' ? 'NOT SET' : '…'}
                  </span>
                  {needsAdmin && (
                    <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}
                      title="System-wide setting — restart as administrator to change it">
                      🔒 ADMIN
                    </span>
                  )}
                </div>
                <div className="sec-desc">{s.desc}</div>
              </div>
              <div className="btn-row" style={{ margin: 0 }}>
                {/* Enabled = green, Disabled = red. Active state filled; the other stays a quiet outline. */}
                <button className={`btn ${st === 'on' ? 'btn-success' : 'btn-ghost'}`} style={{ fontSize: 11 }} onClick={() => void apply(s, 'on')}>Enable</button>
                <button className={`btn ${st === 'off' ? 'btn-danger' : 'btn-ghost'}`} style={{ fontSize: 11 }} onClick={() => void apply(s, 'off')}>Disable</button>
              </div>
            </div>
          );
        })}
      </>
    );
  },
);
