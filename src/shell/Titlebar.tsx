// Custom titlebar (the window is undecorated): brand + current page on the
// left, the command-palette trigger in the middle, live CPU/RAM and VPN state,
// then real Windows caption buttons. Close = hide to tray, matching the Rust
// on_window_event behaviour. The empty area is a native drag region.
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { Lock, Minus, Search, Square, X } from 'lucide-react';
import { isTauri } from '../ipc';
import { useMetrics } from '../hooks/useMetrics';
import { useKillswitchStatus } from '../vpn';
import { titleOf } from './nav';

function win() {
  return isTauri() ? getCurrentWebviewWindow() : null;
}

export function Titlebar({ active, onOpenPalette }: { active: string; onOpenPalette: () => void }) {
  const m = useMetrics();
  const { status: ks } = useKillswitchStatus();
  const vpnUp = ks?.tunnel_found ?? false;
  return (
    <header className="titlebar">
      <div className="titlebar-drag" data-tauri-drag-region />
      <div className="tb-brand" data-tauri-drag-region>
        <Lock className="tb-mark" strokeWidth={2} aria-hidden />
        <span className="tb-name">GridLock</span>
      </div>
      <div className="tb-crumb" data-tauri-drag-region>
        <b>{titleOf(active)}</b>
      </div>
      <button type="button" className="tb-search" onClick={onOpenPalette} aria-label="Search panels and tweaks (Ctrl+K)">
        <Search size={13} aria-hidden />
        <span>Search panels and tweaks</span>
        <kbd>Ctrl</kbd><kbd>K</kbd>
      </button>
      <div className="tb-right">
        <div className="tb-meter" aria-label="Live CPU and memory use">
          <span>cpu <b>{m ? `${m.cpu}%` : '—'}</b></span>
          <span>ram <b>{m ? `${m.ram}%` : '—'}</b></span>
        </div>
        <div
          className={`tb-vpn${vpnUp ? ' on' : ''}`}
          role="status"
          title={!ks ? 'VPN tunnel state unknown' : vpnUp ? `VPN tunnel up (${ks.tunnel_count ?? 1})` : 'No VPN tunnel is up'}
        >
          <span className="dot2" aria-hidden />
          {!ks ? 'vpn —' : vpnUp ? 'vpn on' : 'vpn off'}
        </div>
        <div className="caption">
          <button type="button" aria-label="Minimize" title="Minimize" onClick={() => void win()?.minimize()}><Minus size={14} strokeWidth={1.5} /></button>
          <button type="button" aria-label="Maximize or restore" title="Maximize" onClick={() => void win()?.toggleMaximize()}><Square size={11} strokeWidth={1.5} /></button>
          <button type="button" className="close" aria-label="Close to tray" title="Close to tray" onClick={() => void win()?.hide()}><X size={15} strokeWidth={1.5} /></button>
        </div>
      </div>
    </header>
  );
}
