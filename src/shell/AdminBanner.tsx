// Shown only when GridLock is running WITHOUT administrator. Per-user (HKCU)
// tweaks work fine in this state; system-wide ones (Registry "Advanced", half of
// FPS Boost, WFP kill switch, WDAC Policy Guard) need admin. One click relaunches
// the app elevated. When already elevated this renders nothing.
import { useEffect, useState } from 'react';
import { isElevated, restartAsAdmin } from '../ui/elevation';
import { showNotif } from '../ui/notify';

export function AdminBanner() {
  const [elevated, setElevated] = useState<boolean | undefined>(undefined);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    void isElevated().then((e) => { if (alive) setElevated(e); });
    return () => { alive = false; };
  }, []);

  // Hidden while we don't know yet, and whenever we're already elevated.
  if (elevated === undefined || elevated) return null;

  async function onRestart() {
    setBusy(true);
    const ok = await restartAsAdmin();
    // If it worked the process is already exiting; we only get here on decline.
    if (!ok) {
      setBusy(false);
      showNotif('Administrator restart was cancelled', '✕');
    }
  }

  return (
    <div
      className="card"
      style={{
        display: 'flex', alignItems: 'center', gap: 12,
        borderLeft: '3px solid var(--warn, #e0a83e)', marginBottom: 12,
      }}
    >
      <div style={{ fontSize: 18, lineHeight: 1 }}>🛡</div>
      <div style={{ flex: 1, fontSize: 12, color: 'var(--text2)', lineHeight: 1.5 }}>
        <b style={{ color: 'var(--text)' }}>Running without administrator.</b> Per-user tweaks work now;
        system-wide settings (Registry&nbsp;Editor “Advanced”, some FPS Boost switches, the WFP kill switch
        and Policy Guard) need admin.
      </div>
      <button className="btn btn-primary" style={{ fontSize: 11, whiteSpace: 'nowrap' }}
        onClick={() => void onRestart()} disabled={busy}>
        {busy ? 'Restarting…' : '🛡 Restart as Administrator'}
      </button>
    </div>
  );
}
