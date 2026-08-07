// First-run "at your own risk" gate (P1b). GridLock can change registry, power,
// interrupt-affinity and GPU-driver state — all reversible, but all capable of
// destabilising a boot or tripping an anti-cheat. Nothing in the app is reachable
// until the user has read and accepted these terms ONCE per machine.
//
// The backend (`eula.rs`) is authoritative: it records the accepted version in
// ProgramData and `eula_status` tells us whether the CURRENT terms are accepted.
// This component only blocks the UI and drives accept/decline.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { invoke } from '../ipc';

// Keep in lockstep with `EULA_VERSION` in `src-tauri/src/eula.rs`. Bump BOTH when
// the terms below change materially so every user is forced to re-accept.
const EULA_VERSION = 1;

interface Status { ok?: boolean; accepted?: boolean; current_version?: number }

const C = {
  backdrop: {
    position: 'fixed', inset: 0, zIndex: 9999, display: 'flex',
    alignItems: 'center', justifyContent: 'center', padding: 24,
    background: 'rgba(3,6,12,0.86)', backdropFilter: 'blur(6px)',
    font: 'var(--font, 14px/1.5 system-ui, sans-serif)',
  },
  card: {
    width: 'min(680px, 100%)', maxHeight: '88vh', display: 'flex',
    flexDirection: 'column', background: 'var(--surface, #0e1422)',
    border: '1px solid var(--border, #1e2a3c)', borderRadius: 'var(--radius-lg, 14px)',
    boxShadow: '0 24px 80px rgba(0,0,0,0.6), 0 0 0 1px var(--accent-glow, rgba(52,152,219,0.25))',
    color: 'var(--text, #e6edf6)', overflow: 'hidden',
  },
  head: { padding: '22px 26px 14px', borderBottom: '1px solid var(--border, #1e2a3c)' },
  title: { margin: 0, fontSize: 20, fontWeight: 700, letterSpacing: 0.2 },
  sub: { margin: '6px 0 0', color: 'var(--text3, #8aa0b8)', fontSize: 13 },
  body: {
    padding: '18px 26px', overflowY: 'auto', lineHeight: 1.55,
    color: 'var(--text2, #c4d2e2)', fontSize: 13.5,
  },
  h: { color: 'var(--text, #e6edf6)', fontSize: 13.5, fontWeight: 700, margin: '16px 0 6px' },
  foot: {
    padding: '14px 26px 20px', borderTop: '1px solid var(--border, #1e2a3c)',
    display: 'flex', flexDirection: 'column', gap: 14,
  },
  check: { display: 'flex', alignItems: 'flex-start', gap: 10, fontSize: 13.5, cursor: 'pointer' },
  row: { display: 'flex', gap: 12, justifyContent: 'flex-end' },
  btn: {
    padding: '10px 18px', borderRadius: 'var(--radius, 10px)', fontSize: 13.5,
    fontWeight: 600, border: '1px solid var(--border2, #2a3a52)', cursor: 'pointer',
    background: 'transparent', color: 'var(--text2, #c4d2e2)',
  },
  accent: (on: boolean) => ({
    padding: '10px 22px', borderRadius: 'var(--radius, 10px)', fontSize: 13.5,
    fontWeight: 700, border: '1px solid transparent',
    background: on ? 'var(--accent, #3498db)' : 'var(--surface2, #16202f)',
    color: on ? '#fff' : 'var(--text3, #8aa0b8)',
    cursor: on ? 'pointer' : 'not-allowed',
    boxShadow: on ? '0 0 18px var(--accent-glow, rgba(52,152,219,0.45))' : 'none',
  }),
} as const;

export function EulaGate({ children }: { children: ReactNode }) {
  const [state, setState] = useState<'loading' | 'blocked' | 'accepted'>('loading');
  const [agreed, setAgreed] = useState(false);
  const [readAll, setReadAll] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void (async () => {
      const s = await invoke<Status>('eula_status');
      // Outside Tauri (browser dev preview) invoke resolves undefined — don't
      // block local UI work. In the packaged app `s` is always present.
      if (!s) { setState('accepted'); return; }
      setState(s.accepted ? 'accepted' : 'blocked');
    })();
  }, []);

  // Enable the accept checkbox only once the terms have actually been scrolled
  // through (or they fit without scrolling). Defensive "you read it" evidence.
  const onScroll = () => {
    const el = bodyRef.current;
    if (!el) return;
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 8) setReadAll(true);
  };
  useEffect(() => {
    if (state !== 'blocked') return;
    const el = bodyRef.current;
    if (el && el.scrollHeight <= el.clientHeight + 8) setReadAll(true);
  }, [state]);

  if (state === 'loading') return null;
  if (state === 'accepted') return <>{children}</>;

  const accept = async () => {
    if (!agreed || busy) return;
    setBusy(true);
    setErr('');
    const r = await invoke<{ ok?: boolean; error?: string }>('eula_accept');
    if (r?.ok) setState('accepted');
    else {
      // Write failed — keep the gate up, but TELL the user why (a silent retry
      // loop looks exactly like a broken button).
      setErr(r?.error || 'Could not save your acceptance — please try again.');
      setBusy(false);
    }
  };
  const decline = () => { void invoke('eula_decline'); };

  return (
    <div style={C.backdrop as CSSProperties} role="dialog" aria-modal="true" aria-labelledby="eula-title">
      <div style={C.card as CSSProperties}>
        <div style={C.head as CSSProperties}>
          <h1 id="eula-title" style={C.title}>Before you continue</h1>
          <p style={C.sub}>GridLock End-User Agreement · use at your own risk · v{EULA_VERSION}</p>
        </div>

        <div ref={bodyRef} onScroll={onScroll} style={C.body as CSSProperties}>
          <p>
            GridLock is a low-level Windows performance and security utility. It modifies
            system settings that affect how your computer boots and runs. Read this in full —
            you must scroll to the end before you can accept.
          </p>

          <div style={C.h}>1 · What it changes</div>
          <p>
            With your action, GridLock can edit the Windows registry, power and processor
            policy, device interrupt (MSI/IRQ) affinity, NVIDIA driver 3D settings, network
            (firewall/WFP) rules and installed apps. Some changes require Administrator rights.
          </p>

          <div style={C.h}>2 · At your own risk — no warranty</div>
          <p>
            These tweaks are provided <strong>“as is”</strong>, without warranty of any kind.
            You are solely responsible for any outcome on your hardware, software, data or
            online accounts. The authors are not liable for any damage, data loss or downtime.
          </p>

          <div style={C.h}>3 · It can destabilise your system</div>
          <p>
            Aggressive levers — especially interrupt affinity, MSI mode and boot-config
            changes — can cause a machine to boot incorrectly or become unstable. Levers that
            need a reboot to revert are flagged in the UI; the automatic boot-failure recovery
            watchdog is not yet active, so apply those with extra care.
          </p>

          <div style={C.h}>4 · Anti-cheat &amp; online games</div>
          <p>
            Modifying system internals while an anti-cheat is active can be detected and may
            result in <strong>warnings, suspensions or permanent bans</strong>. GridLock
            detects common anti-cheats and blocks risky levers when one is present, but
            detection is best-effort — never assume a change is safe for a protected game.
          </p>

          <div style={C.h}>5 · Reversibility</div>
          <p>
            Every change GridLock applies is captured to a Restore Point first and can be
            reverted from the Restore Points panel. This is a safety net, not a guarantee —
            keep your own backups and consider a Windows System Restore point before big changes.
          </p>

          <div style={C.h}>6 · License</div>
          <p>
            GridLock is released under the MIT License (see <em>LICENSE</em>). Bundled
            third-party components are listed in <em>THIRD-PARTY-NOTICES.txt</em>.
          </p>

          <p style={{ marginTop: 16, color: 'var(--text3, #8aa0b8)' }}>
            By accepting, you confirm you have read and understood the above and choose to
            proceed at your own risk.
          </p>
        </div>

        <div style={C.foot as CSSProperties}>
          <label style={{ ...C.check, opacity: readAll ? 1 : 0.5 } as CSSProperties}>
            <input
              type="checkbox"
              checked={agreed}
              disabled={!readAll}
              onChange={(e) => setAgreed(e.target.checked)}
              style={{ marginTop: 2, width: 16, height: 16, accentColor: 'var(--accent, #3498db)' }}
            />
            <span>
              I have read and accept the terms above.
              {!readAll && <em style={{ color: 'var(--text3, #8aa0b8)' }}> (scroll to the end to enable)</em>}
            </span>
          </label>
          {err && (
            <div role="alert" style={{ color: '#f87171', fontSize: 12.5 }}>{err}</div>
          )}
          <div style={C.row as CSSProperties}>
            <button type="button" style={C.btn} onClick={decline}>Decline &amp; exit</button>
            <button
              type="button"
              style={C.accent(agreed && !busy) as CSSProperties}
              disabled={!agreed || busy}
              onClick={accept}
            >
              {busy ? 'Saving…' : 'Accept & continue'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
