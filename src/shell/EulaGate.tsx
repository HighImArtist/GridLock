// First-run "at your own risk" gate (P1b). GridLock can change registry, power,
// interrupt-affinity and GPU-driver state — all reversible, but all capable of
// destabilising a boot or tripping an anti-cheat. Nothing in the app is reachable
// until the user has read and accepted these terms ONCE per machine.
//
// The backend (`eula.rs`) is authoritative: it records the accepted version in
// ProgramData and `eula_status` tells us whether the CURRENT terms are accepted.
// This component only blocks the UI and drives accept/decline.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { TriangleAlert } from 'lucide-react';
import { invoke } from '../ipc';

// Keep in lockstep with `EULA_VERSION` in `src-tauri/src/eula.rs`. Bump BOTH when
// the terms below change materially so every user is forced to re-accept.
const EULA_VERSION = 1;

interface Status { ok?: boolean; accepted?: boolean; current_version?: number }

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
    <div className="glass-backdrop eula-backdrop" role="dialog" aria-modal="true" aria-labelledby="eula-title">
      <div className="glass-modal eula-modal">
        <div className="eula-head">
          <h1 id="eula-title" className="eula-title">Before you continue</h1>
          <p className="eula-sub">GridLock end-user agreement · use at your own risk · <span className="num">v{EULA_VERSION}</span></p>
        </div>

        <div ref={bodyRef} onScroll={onScroll} className="eula-body">
          <p>
            GridLock is a low-level Windows performance and security utility. It modifies
            system settings that affect how your computer boots and runs. Read this in full —
            you must scroll to the end before you can accept.
          </p>

          <h2 className="eula-h">What it changes</h2>
          <p>
            With your action, GridLock can edit the Windows registry, power and processor
            policy, device interrupt (MSI/IRQ) affinity, NVIDIA driver 3D settings, network
            (firewall/WFP) rules and installed apps. Some changes require Administrator rights.
          </p>

          <h2 className="eula-h">At your own risk — no warranty</h2>
          <p>
            These tweaks are provided <strong>“as is”</strong>, without warranty of any kind.
            You are solely responsible for any outcome on your hardware, software, data or
            online accounts. The authors are not liable for any damage, data loss or downtime.
          </p>

          <h2 className="eula-h">It can destabilise your system</h2>
          <p>
            Aggressive levers — especially interrupt affinity, MSI mode and boot-config
            changes — can cause a machine to boot incorrectly or become unstable. Levers that
            need a reboot to revert are flagged in the UI; the automatic boot-failure recovery
            watchdog is not yet active, so apply those with extra care.
          </p>

          <h2 className="eula-h">Anti-cheat &amp; online games</h2>
          <p>
            Modifying system internals while an anti-cheat is active can be detected and may
            result in <strong>warnings, suspensions or permanent bans</strong>. GridLock
            detects common anti-cheats and blocks risky levers when one is present, but
            detection is best-effort — never assume a change is safe for a protected game.
          </p>

          <h2 className="eula-h">Reversibility</h2>
          <p>
            Every change GridLock applies is captured to a Restore Point first and can be
            reverted from the Restore Points panel. This is a safety net, not a guarantee —
            keep your own backups and consider a Windows System Restore point before big changes.
          </p>

          <h2 className="eula-h">License</h2>
          <p>
            GridLock is released under the MIT License (see <em>LICENSE</em>). Bundled
            third-party components are listed in <em>THIRD-PARTY-NOTICES.txt</em>.
          </p>

          <p className="eula-closing">
            By accepting, you confirm you have read and understood the above and choose to
            proceed at your own risk.
          </p>
        </div>

        <div className="eula-foot">
          <label className={`eula-check${readAll ? '' : ' is-locked'}`}>
            <input
              type="checkbox"
              checked={agreed}
              disabled={!readAll}
              onChange={(e) => setAgreed(e.target.checked)}
            />
            <span>
              I have read and accept the terms above.
              {!readAll && <span className="eula-hint"> Scroll to the end to enable.</span>}
            </span>
          </label>
          {err && (
            <div role="alert" className="alert alert-danger eula-err">
              <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
              <div>{err}</div>
            </div>
          )}
          <div className="eula-actions">
            <button type="button" className="btn btn-quiet" onClick={decline}>Decline and exit</button>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!agreed || busy}
              onClick={accept}
            >
              {busy ? 'Saving…' : 'Accept and continue'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
