// Native window controls + live CPU/RAM readout. Close = hide-to-tray (matches
// the Rust on_window_event behaviour), min, and toggle-maximize. The metric
// readout stays live on every panel via the shared metrics bus; the VPN pill
// reads the shared killswitch_status store (src/vpn.ts).
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { isTauri } from '../ipc';
import { useMetrics } from '../hooks/useMetrics';
import { useKillswitchStatus } from '../vpn';

function win() {
  return isTauri() ? getCurrentWebviewWindow() : null;
}

export function Titlebar() {
  const m = useMetrics();
  const { status: ks } = useKillswitchStatus();
  const vpnUp = ks?.tunnel_found ?? false;
  const vpnText = !ks ? 'VPN —' : vpnUp ? 'VPN ON' : 'VPN OFF';
  return (
    <div className="titlebar">
      <div className="titlebar-dots">
        <button type="button" className="dot close" title="Close to tray" aria-label="Close to tray" onClick={() => void win()?.hide()} />
        <button type="button" className="dot min" title="Minimize" aria-label="Minimize" onClick={() => void win()?.minimize()} />
        <button type="button" className="dot max" title="Maximize" aria-label="Maximize or restore" onClick={() => void win()?.toggleMaximize()} />
      </div>
      <div className="titlebar-drag" data-tauri-drag-region />
      <div className="titlebar-title">GridLock — v{__APP_VERSION__} Beta</div>
      <div className="titlebar-right">
        <div className="cpu-bar" id="cpu-display">
          CPU {m ? `${m.cpu}%` : '—'} · RAM {m ? `${m.ram}%` : '—'}
        </div>
        <div
          className={`status-pill${!ks ? ' unknown' : vpnUp ? ' on' : ''}`}
          id="vpn-pill"
          role="status"
          title={!ks ? 'VPN tunnel state unknown' : vpnUp ? `VPN tunnel detected (${ks.tunnel_count ?? 1})` : 'No VPN tunnel is up'}
        >
          <div className="dot2" />
          {vpnText}
        </div>
      </div>
    </div>
  );
}
