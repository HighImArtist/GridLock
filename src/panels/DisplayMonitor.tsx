// Display & Monitors (v3). Subtabs: Per Monitor · Dual Monitor · HDR · Color.
// Every control drives the real Win32 display stack via the native commands
// (display_list / display_set_mode / display_set_primary / display_topology /
// display_set_hdr / display_set_gamma / display_gamma_reset). Resolution/refresh
// dropdowns come ONLY from driver-enumerated modes, so an unsupported combo can
// never be requested.
import { useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { useSwr } from '../hooks/useSwr';
import type { DisplayInfo, DisplayListResult, DisplayActionResult } from '../types';

type Tab = 'monitors' | 'dual' | 'hdr' | 'color';
const TABS: { id: Tab; label: string }[] = [
  { id: 'monitors', label: '🖥 Per Monitor' },
  { id: 'dual', label: '🖥🖥 Dual Monitor' },
  { id: 'hdr', label: '🌈 HDR' },
  { id: 'color', label: '🎨 Color' },
];

type Act = (cmd: string, args: Record<string, unknown>, audit: string) => Promise<void>;

function MonitorCard({ d, i, act }: { d: DisplayInfo; i: number; act: Act }) {
  const [res, setRes] = useState(`${d.width}x${d.height}`);
  const [hz, setHz] = useState(d.hz);
  const [w, h] = res.split('x').map(Number);

  const resolutions = (() => {
    const seen = new Set<string>();
    return d.modes.filter((m) => { const k = `${m.w}x${m.h}`; if (seen.has(k)) return false; seen.add(k); return true; });
  })();
  const rates = [...new Set(d.modes.filter((m) => m.w === w && m.h === h).map((m) => m.hz))].sort((a, b) => b - a);

  const selStyle = { background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '7px 10px', color: 'var(--text)', fontSize: 12, outline: 'none' } as const;

  return (
    <div className="card mb8">
      <div className="card-title">
        Monitor {i + 1} — {d.name}
        {d.primary && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>PRIMARY</span>}
        {d.hdr_supported && <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 4 }}>HDR CAPABLE</span>}
      </div>
      <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>
        <span style={{ fontFamily: 'var(--mono)' }}>{d.device}</span> · currently <b>{d.width} × {d.height} @ {d.hz}Hz</b> · position ({d.x}, {d.y})
      </div>
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
        <select aria-label={`Resolution for monitor ${i + 1}`} value={res} onChange={(e) => { setRes(e.target.value); const [nw, nh] = e.target.value.split('x').map(Number); const nr = [...new Set(d.modes.filter((m) => m.w === nw && m.h === nh).map((m) => m.hz))].sort((a, b) => b - a); if (nr.length && !nr.includes(hz)) setHz(nr[0]); }} style={selStyle}>
          {resolutions.map((m) => <option key={`${m.w}x${m.h}`} value={`${m.w}x${m.h}`}>{m.w} × {m.h}</option>)}
        </select>
        <select aria-label={`Refresh rate for monitor ${i + 1}`} value={hz} onChange={(e) => setHz(Number(e.target.value))} style={selStyle}>
          {rates.map((r) => <option key={r} value={r}>{r} Hz</option>)}
        </select>
        <button className="btn btn-primary" style={{ fontSize: 11 }} onClick={() => void act('display_set_mode', { device: d.device, width: w, height: h, hz }, `mode ${w}×${h}@${hz} → ${d.device}`)}>Apply Mode</button>
        {!d.primary && <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void act('display_set_primary', { device: d.device }, `primary → ${d.device}`)}>★ Make Primary</button>}
      </div>
    </div>
  );
}

function ColorCard({ d, i, act }: { d: DisplayInfo; i: number; act: Act }) {
  const [bright, setBright] = useState(100);
  const [contrast, setContrast] = useState(100);
  const [gamma, setGamma] = useState(100);
  const slider = (label: string, min: number, max: number, val: number, set: (n: number) => void) => (
    <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 8 }}>
      <span style={{ fontSize: 11, color: 'var(--text2)', width: 80 }}>{label}</span>
      <input type="range" aria-label={`${label} for monitor ${i + 1}`} min={min} max={max} step={1} value={val} onChange={(e) => set(Number(e.target.value))} style={{ flex: 1 }} />
      <span style={{ fontSize: 11, fontFamily: 'var(--mono)', width: 44, textAlign: 'right' }}>{val}</span>
    </div>
  );
  return (
    <div style={{ border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: 12, marginBottom: 10 }}>
      <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 10 }}>Monitor {i + 1} — {d.name}</div>
      {slider('Brightness', 50, 150, bright, setBright)}
      {slider('Contrast', 50, 150, contrast, setContrast)}
      {slider('Gamma ×100', 60, 160, gamma, setGamma)}
      <div className="btn-row" style={{ margin: '6px 0 0' }}>
        <button className="btn btn-primary" style={{ fontSize: 11 }} onClick={() => void act('display_set_gamma', { device: d.device, brightness: bright, contrast, gamma: gamma / 100 }, `color ${d.device}`)}>Apply Color</button>
        <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void act('display_gamma_reset', { device: d.device }, `color reset ${d.device}`)}>↩ Reset Neutral</button>
      </div>
    </div>
  );
}

export function DisplayMonitor() {
  const [tab, setTab] = useState<Tab>('monitors');
  const { data: list, refresh } = useSwr<DisplayListResult>('display_list');
  const displays: DisplayInfo[] = list?.ok && list.displays ? list.displays : [];

  const act: Act = async (cmd, args, audit) => {
    const res = await invoke<DisplayActionResult>(cmd, args);
    if (res?.ok && res.pending) {
      // A new mode is only temporary until kept: if the monitor can't show
      // it, the backend reverts on its own after confirm_secs.
      const device = String(args.device);
      refresh();
      showConfirm(
        'Keep this display mode?',
        `${res.msg ?? 'New mode applied'}\n\nIt reverts automatically in ${res.confirm_secs ?? 15} seconds unless you keep it — so a mode your monitor can't show fixes itself.`,
        () => void act('display_confirm_mode', { device }, `keep mode → ${device}`),
        () => void act('display_revert_mode', { device }, `revert mode → ${device}`),
        { confirmLabel: 'Keep', cancelLabel: 'Revert', timeoutMs: (res.confirm_secs ?? 15) * 1000 },
      );
      return;
    }
    if (res?.ok) {
      showNotif(res.msg ?? 'Applied', '✓');
      addAudit('DISPLAY', res.msg ?? audit, 'ok');
      refresh();
    } else {
      const msg = res?.error || 'Display command failed';
      showNotif(msg, '✕');
      addAudit('DISPLAY', `${audit}: ${msg}`, 'warn');
    }
  };

  const sub = displays.length
    ? displays.map((d, i) => `Monitor ${i + 1}: ${d.width}×${d.height}@${d.hz}Hz${d.primary ? ' ★' : ''}`).join(' · ')
    : list?.error ?? 'Resolution, refresh rate, HDR and color — native Win32 display control';

  return (
    <>
      <div className="page-header">
        <div className="page-title">Display &amp; Monitors</div>
        <div className="page-sub">{sub}</div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {TABS.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      {tab === 'monitors' && (
        <div style={{ fontSize: 12, color: 'var(--text2)' }}>
          {displays.length ? displays.map((d, i) => <MonitorCard key={d.device} d={d} i={i} act={act} />) : <div style={{ color: 'var(--text3)' }}>No active displays found.</div>}
        </div>
      )}

      {tab === 'dual' && (
        <>
          <div className="card mb8">
            <div className="card-title">Multi-Monitor Topology</div>
            <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
              The same presets as <b>Win+P</b>, applied through the OS's own display switcher. <b>Extend</b> spans the desktop across
              monitors, <b>Duplicate</b> mirrors the primary, and the two single-screen modes blank the other display.
            </div>
            <div className="btn-row" style={{ flexWrap: 'wrap' }}>
              <button className="btn btn-primary" onClick={() => void act('display_topology', { mode: 'extend' }, 'topology extend')}>↔ Extend</button>
              <button className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'clone' }, 'topology clone')}>⧉ Duplicate</button>
              <button className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'internal' }, 'topology internal')}>1 First screen only</button>
              <button className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'external' }, 'topology external')}>2 Second screen only</button>
            </div>
          </div>
          <div className="card mb8">
            <div className="card-title">Primary Monitor</div>
            <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>The primary monitor owns the taskbar, new windows and most game launches.</div>
            <div style={{ fontSize: 12, color: 'var(--text2)' }}>
              {displays.length ? displays.map((d, i) => (
                <div className="sec-item" key={d.device}>
                  <div className="sec-text"><div className="sec-name">Monitor {i + 1} — {d.name}</div><div className="sec-desc">{d.device} · {d.width}×{d.height} @ {d.hz}Hz</div></div>
                  {d.primary ? <span className="sec-badge badge-ok">PRIMARY</span> : <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void act('display_set_primary', { device: d.device }, `primary → ${d.device}`)}>★ Make Primary</button>}
                </div>
              )) : 'No displays.'}
            </div>
          </div>
        </>
      )}

      {tab === 'hdr' && (
        <div className="card mb8">
          <div className="card-title">HDR (High Dynamic Range)</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
            Toggles Windows' advanced-color pipeline per display — the same switch as Settings → Display → HDR. Only monitors whose
            driver reports HDR capability can be enabled. SDR content may look washed out with HDR on; that's normal.
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)' }}>
            {displays.length ? displays.map((d, i) => (
              <div className="sec-item" key={d.device}>
                <div className="sec-text">
                  <div className="sec-name">Monitor {i + 1} — {d.name}
                    <span className={`sec-badge ${d.hdr_enabled ? 'badge-ok' : 'badge-neutral'}`} style={{ fontSize: 9, marginLeft: 6 }}>{d.hdr_supported ? (d.hdr_enabled ? 'HDR ON' : 'HDR OFF') : 'NOT SUPPORTED'}</span>
                  </div>
                  <div className="sec-desc">{d.device}</div>
                </div>
                {d.hdr_supported && <button className={`btn ${d.hdr_enabled ? 'btn-ghost' : 'btn-primary'}`} style={{ fontSize: 11 }} onClick={() => void act('display_set_hdr', { device: d.device, enable: !d.hdr_enabled }, `HDR toggle ${d.device}`)}>{d.hdr_enabled ? 'Disable HDR' : 'Enable HDR'}</button>}
              </div>
            )) : 'No displays.'}
          </div>
        </div>
      )}

      {tab === 'color' && (
        <div className="card mb8">
          <div className="card-title">Color Calibration (software gamma LUT)</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
            Per-monitor brightness, contrast and gamma through the GPU's gamma ramp — no driver tooling needed. Non-destructive:
            <b> Reset</b> or a reboot restores neutral color. Gamma &lt; 1.0 brightens shadows (spot enemies in dark scenes), &gt; 1.0 deepens them.
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)' }}>
            {displays.length ? displays.map((d, i) => <ColorCard key={d.device} d={d} i={i} act={act} />) : 'No displays.'}
          </div>
        </div>
      )}
    </>
  );
}
