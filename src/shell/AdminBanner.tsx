// Shown only when GridLock is running WITHOUT administrator. Per-user (HKCU)
// tweaks work fine in this state; system-wide ones (Registry "Advanced", half of
// FPS Boost, WFP kill switch, WDAC Policy Guard) need admin. One click relaunches
// the app elevated. When already elevated this renders nothing.
import { useEffect, useState } from 'react';
import { ShieldAlert } from 'lucide-react';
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
    <div className="alert alert-warn" role="status">
      <span className="alert-icon"><ShieldAlert size={16} aria-hidden /></span>
      <div>
        <b>Running without administrator.</b> Per-user tweaks work. System-wide settings — Registry Editor
        “Advanced”, some FPS Boost switches, the kill switch and Policy Guard — need admin.
      </div>
      <button type="button" className="btn btn-ghost" onClick={() => void onRestart()} disabled={busy}>
        {busy ? 'Restarting…' : 'Restart as administrator'}
      </button>
    </div>
  );
}
