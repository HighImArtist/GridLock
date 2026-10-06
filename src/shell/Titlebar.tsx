// Native window controls + live CPU/RAM readout. Close = hide-to-tray (matches
// the Rust on_window_event behaviour), min, and toggle-maximize. The metric
// readout stays live on every panel via the shared metrics bus.
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { isTauri } from '../ipc';
import { useMetrics } from '../hooks/useMetrics';

function win() {
  return isTauri() ? getCurrentWebviewWindow() : null;
}

export function Titlebar() {
  const m = useMetrics();
  return (
    <div className="titlebar">
      <div className="titlebar-dots">
        <div className="dot close" title="Close" onClick={() => void win()?.hide()} />
        <div className="dot min" title="Minimize" onClick={() => void win()?.minimize()} />
        <div className="dot max" title="Maximize" onClick={() => void win()?.toggleMaximize()} />
      </div>
      <div className="titlebar-drag" data-tauri-drag-region />
      <div className="titlebar-title">GridLock — v{__APP_VERSION__} Beta</div>
      <div className="titlebar-right">
        <div className="cpu-bar" id="cpu-display">
          CPU {m ? `${m.cpu}%` : '—'} · RAM {m ? `${m.ram}%` : '—'}
        </div>
        <div className="status-pill" id="vpn-pill">
          <div className="dot2" />
          VPN OFF
        </div>
      </div>
    </div>
  );
}
