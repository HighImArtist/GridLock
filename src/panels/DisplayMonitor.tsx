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
import { Seg, Switch, type SegOption } from '../components/Controls';
import { Columns2, Copy, Info, Monitor, Palette, RotateCcw, Star, SunMedium } from 'lucide-react';
import type { DisplayInfo, DisplayListResult, DisplayActionResult } from '../types';

type Tab = 'monitors' | 'dual' | 'hdr' | 'color';
const TABS: SegOption<Tab>[] = [
  { id: 'monitors', label: 'Per monitor', icon: Monitor },
  { id: 'dual', label: 'Dual monitor', icon: Columns2 },
  { id: 'hdr', label: 'HDR', icon: SunMedium },
  { id: 'color', label: 'Color', icon: Palette },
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
  const resId = `disp-res-${i}`;
  const hzId = `disp-hz-${i}`;

  return (
    <div className="card mb8">
      <div className="card-title"><Monitor aria-hidden strokeWidth={1.75} />
        Monitor {i + 1} — {d.name}
        {d.primary && <span className="sec-badge badge-ok hw-tag">primary</span>}
        {d.hdr_supported && <span className="sec-badge badge-neutral hw-tag">hdr capable</span>}
        {!d.primary && <button type="button" className="btn btn-quiet" onClick={() => void act('display_set_primary', { device: d.device }, `primary → ${d.device}`)}><Star aria-hidden strokeWidth={1.75} /> Make primary</button>}
      </div>
      <dl className="hw-kv">
        <div><dt>Device</dt><dd>{d.device}</dd></div>
        <div><dt>Current mode</dt><dd>{d.width} × {d.height} @ {d.hz} Hz</dd></div>
        <div><dt>Position</dt><dd>({d.x}, {d.y})</dd></div>
      </dl>
      <div className="hw-fields hw-fields-inline">
        <div className="hw-field">
          <label htmlFor={resId}>Resolution</label>
          <select id={resId} value={res} onChange={(e) => { setRes(e.target.value); const [nw, nh] = e.target.value.split('x').map(Number); const nr = [...new Set(d.modes.filter((m) => m.w === nw && m.h === nh).map((m) => m.hz))].sort((a, b) => b - a); if (nr.length && !nr.includes(hz)) setHz(nr[0]); }}>
            {resolutions.map((m) => <option key={`${m.w}x${m.h}`} value={`${m.w}x${m.h}`}>{m.w} × {m.h}</option>)}
          </select>
        </div>
        <div className="hw-field">
          <label htmlFor={hzId}>Refresh rate</label>
          <select id={hzId} value={hz} onChange={(e) => setHz(Number(e.target.value))}>
            {rates.map((r) => <option key={r} value={r}>{r} Hz</option>)}
          </select>
        </div>
        <button type="button" className="btn btn-ghost" onClick={() => void act('display_set_mode', { device: d.device, width: w, height: h, hz }, `mode ${w}×${h}@${hz} → ${d.device}`)}>Apply mode</button>
      </div>
    </div>
  );
}

function ColorCard({ d, i, act }: { d: DisplayInfo; i: number; act: Act }) {
  const [bright, setBright] = useState(100);
  const [contrast, setContrast] = useState(100);
  const [gamma, setGamma] = useState(100);
  const slider = (label: string, min: number, max: number, val: number, set: (n: number) => void, shown: string) => (
    <label className="hw-slider">
      <span className="hw-slider-k">{label}</span>
      <span className="hw-slider-v num">{shown}</span>
      <input type="range" aria-label={`${label} for monitor ${i + 1}`} min={min} max={max} step={1} value={val} onChange={(e) => set(Number(e.target.value))} />
    </label>
  );
  return (
    <div className="card mb8">
      <div className="card-title"><Palette aria-hidden strokeWidth={1.75} />
        Monitor {i + 1} — {d.name}
        <button type="button" className="btn btn-quiet" onClick={() => void act('display_gamma_reset', { device: d.device }, `color reset ${d.device}`)}><RotateCcw aria-hidden strokeWidth={1.75} /> Reset neutral</button>
      </div>
      <div className="hw-sliders hw-sliders-3">
        {slider('Brightness', 50, 150, bright, setBright, `${bright}`)}
        {slider('Contrast', 50, 150, contrast, setContrast, `${contrast}`)}
        {slider('Gamma', 60, 160, gamma, setGamma, (gamma / 100).toFixed(2))}
      </div>
      <div className="btn-row">
        <button type="button" className="btn btn-ghost" onClick={() => void act('display_set_gamma', { device: d.device, brightness: bright, contrast, gamma: gamma / 100 }, `color ${d.device}`)}>Apply color</button>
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
    ? displays.map((d, i) => `Monitor ${i + 1}: ${d.width}×${d.height}@${d.hz}Hz${d.primary ? ' (primary)' : ''}`).join(' · ')
    : list?.error ?? 'Resolution, refresh rate, HDR and color — native Win32 display control';
  const none = <div className="empty">No active displays found.</div>;

  return (
    <>
      <div className="page-header">
        <div className="page-title">Display &amp; Monitors</div>
        <div className="page-sub">{sub}</div>
      </div>

      <Seg label="Display sections" options={TABS} value={tab} onChange={setTab} />

      {tab === 'monitors' && (
        displays.length ? displays.map((d, i) => <MonitorCard key={d.device} d={d} i={i} act={act} />) : <div className="card mb8">{none}</div>
      )}

      {tab === 'dual' && (
        <>
          <div className="card mb8">
            <div className="card-title"><Columns2 aria-hidden strokeWidth={1.75} />Multi-monitor topology <span className="hw-title-sub">same as Win+P</span></div>
            <p className="hw-para hw-para-top">
              Extend spans the desktop across monitors, Duplicate mirrors the primary, and the single-screen modes blank the other display.
            </p>
            <div className="btn-row">
              <button type="button" className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'extend' }, 'topology extend')}><Columns2 aria-hidden strokeWidth={1.75} /> Extend</button>
              <button type="button" className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'clone' }, 'topology clone')}><Copy aria-hidden strokeWidth={1.75} /> Duplicate</button>
              <button type="button" className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'internal' }, 'topology internal')}><Monitor aria-hidden strokeWidth={1.75} /> First screen only</button>
              <button type="button" className="btn btn-ghost" onClick={() => void act('display_topology', { mode: 'external' }, 'topology external')}><Monitor aria-hidden strokeWidth={1.75} /> Second screen only</button>
            </div>
          </div>
          <div className="card mb8">
            <div className="card-title"><Star aria-hidden strokeWidth={1.75} />Primary monitor <span className="hw-title-sub">owns the taskbar, new windows and most game launches</span></div>
            {displays.length ? displays.map((d, i) => (
              <div className="sec-item" key={d.device}>
                <span className="sec-icon"><Monitor size={16} strokeWidth={1.75} aria-hidden /></span>
                <div className="sec-text"><div className="sec-name">Monitor {i + 1} — {d.name}</div><div className="sec-desc mono">{d.device} · {d.width}×{d.height} @ {d.hz} Hz</div></div>
                {d.primary ? <span className="sec-badge badge-ok">primary</span> : <button type="button" className="btn btn-ghost" onClick={() => void act('display_set_primary', { device: d.device }, `primary → ${d.device}`)}><Star aria-hidden strokeWidth={1.75} /> Make primary</button>}
              </div>
            )) : none}
          </div>
        </>
      )}

      {tab === 'hdr' && (
        <div className="card mb8">
          <div className="card-title"><SunMedium aria-hidden strokeWidth={1.75} />HDR (high dynamic range)</div>
          {displays.length ? displays.map((d, i) => {
            const state = d.hdr_supported ? (d.hdr_enabled ? 'on' : 'off') : 'not supported';
            return (
              <div className="sec-item" key={d.device}>
                <span className="sec-icon"><Monitor size={16} strokeWidth={1.75} aria-hidden /></span>
                <div className="sec-text">
                  <div className="sec-name">Monitor {i + 1} — {d.name}</div>
                  <div className="sec-desc mono">{d.device}</div>
                </div>
                <span className={`sec-badge ${d.hdr_enabled ? 'badge-ok' : 'badge-neutral'} hw-state`} aria-hidden>{state}</span>
                <Switch
                  label={`HDR for monitor ${i + 1}: ${state}`}
                  checked={!!d.hdr_enabled}
                  disabled={!d.hdr_supported}
                  onChange={() => void act('display_set_hdr', { device: d.device, enable: !d.hdr_enabled }, `HDR toggle ${d.device}`)}
                />
              </div>
            );
          }) : none}
          <p className="hw-para">
            The same switch as Settings → Display → HDR, for monitors whose driver reports HDR capability. SDR content may look
            washed out with HDR on; that's normal.
          </p>
        </div>
      )}

      {tab === 'color' && (
        <>
          <div className="alert alert-info">
            <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
            <div>
              Software gamma LUT through the GPU's gamma ramp — non-destructive: Reset or a reboot restores neutral color.
              Gamma below 1.0 brightens shadows, above 1.0 deepens them.
            </div>
          </div>
          {displays.length ? displays.map((d, i) => <ColorCard key={d.device} d={d} i={i} act={act} />) : <div className="card mb8">{none}</div>}
        </>
      )}
    </>
  );
}
