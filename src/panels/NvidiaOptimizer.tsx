// NVIDIA Optimizer (v3). Subtabs: Control Panel · Performance · Image Quality ·
// GPU Selector · Driver. Every setting is a REAL registry write via allowlisted
// apply_registry, a TweakRows toggle, or a live NVAPI call (nvcpl_*) / nvidia_info
// read. Overclocking lives in the dedicated Overclock Suite panel.
import { useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { useSwr } from '../hooks/useSwr';
import { LoadFailed } from '../components/LoadFailed';
import { useCapabilities } from '../capabilities';
import { TweakRows } from '../components/TweakRows';
import { ProofRun } from '../components/ProofRun';
import type { RegTweak } from '../ui/tweakrows';
import { pendingTweak } from '../ui/focus';
import { Seg, type SegOption } from '../components/Controls';
import { AppWindow, BatteryMedium, Box, CircuitBoard, Gamepad2, Gauge, Images, Info, Layers, Package, RotateCcw, Settings2, Zap } from 'lucide-react';
import type { NvidiaInfo, NvcplResult, NvcplSetting } from '../types';

type Tab = 'cpl' | 'perf' | 'quality' | 'selector' | 'driver';

const PERF_GPU: RegTweak[] = [
  { id: 'hags', name: 'Hardware-Accelerated GPU Scheduling (HAGS)', desc: 'Lets the graphics card manage its own work queue instead of Windows doing it. On newer cards that usually means slightly less input lag. Needs a restart.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers', value_name: 'HwSchMode', on: { value: '2', kind: 'dword' }, off: { value: '1', kind: 'dword' }, reboot: true },
  { id: 'vrr', name: 'Better windowed games + G-Sync/FreeSync', desc: 'Lets games running in a window behave more like fullscreen ones - smoother, and able to use a variable-refresh-rate monitor (G-Sync / FreeSync). Windows 11 only.', key: 'HKCU:\\Software\\Microsoft\\DirectX\\UserGpuPreferences', value_name: 'DirectXUserGlobalSettings', on: { value: 'SwapEffectUpgradeEnable=1;VRROptimizeEnable=1;', kind: 'string' }, off: { value: 'SwapEffectUpgradeEnable=0;VRROptimizeEnable=0;', kind: 'string' } },
];
const PERF_WIN: RegTweak[] = [
  { id: 'gamemode', name: 'Windows Game Mode', desc: 'Tells Windows to put the game you are playing first and hold back background activity while you play.', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'AutoGameModeEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'gamedvr', name: 'Turn off background game recording', desc: 'Windows quietly records your gameplay in the background in case you want to clip it. Turning that off frees up graphics-card capacity and memory. (ON here means recording is off.)', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];
const QUALITY: RegTweak[] = [
  { id: 'fse', name: 'Disable Fullscreen Optimizations (global)', desc: 'Makes games take over the screen completely instead of Windows managing the window. Sharper and lower-lag in some games, but Alt-Tabbing out gets slower.', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_FSEBehaviorMode', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'transparency', name: 'Turn off see-through window effects', desc: 'Removes the frosted-glass blur behind the Start menu and window bars, giving the graphics card slightly less to do. (ON here means transparency is off.)', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'EnableTransparency', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'visualfx', name: 'Visual effects: best performance', desc: 'Turns off the animations and shadows in windows and menus so the desktop feels snappier. Sign out and back in for the full effect.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects', value_name: 'VisualFXSetting', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];
// Every tweak on this panel — read by the Ctrl+K command palette.
export const CATALOG: RegTweak[] = [...PERF_GPU, ...PERF_WIN, ...QUALITY];


const TABS: SegOption<Tab>[] = [
  { id: 'cpl', label: 'Control Panel', icon: Settings2 },
  { id: 'perf', label: 'Performance', icon: Gauge },
  { id: 'quality', label: 'Image quality', icon: Images },
  { id: 'selector', label: 'GPU selector', icon: Layers },
  { id: 'driver', label: 'Driver', icon: Package },
];

// Which tab holds a given registry tweak (palette jump → open on that tab).
function tabOf(id: string | null): Tab | null {
  if (!id) return null;
  if (PERF_GPU.some((t) => t.id === id) || PERF_WIN.some((t) => t.id === id)) return 'perf';
  if (QUALITY.some((t) => t.id === id)) return 'quality';
  return null;
}

// One NVAPI 3D setting: dense row, select on the right. The empty option is
// "driver default" (nvcpl_reset_setting); any other choice is nvcpl_apply_setting.
function CplRow({ s, onApply, onReset }: { s: NvcplSetting; onApply: (id: number, v: number) => void; onReset: (id: number) => void }) {
  const known = s.current === null || s.options.some((o) => o.value === s.current);
  return (
    <div className="sec-item">
      <div className="sec-text">
        <div className="sec-name">
          {s.name}
          <span className="sec-badge badge-neutral">{s.perf_label}</span>
          {s.ogl_only ? <span className="sec-badge badge-warn" title="Only affects OpenGL apps — no effect on DirectX or Vulkan games">opengl only</span> : null}
        </div>
        <div className="sec-desc">{s.desc}</div>
      </div>
      <span className={`sec-badge ${s.current === null ? 'badge-neutral' : 'badge-blue'} hw-state`} aria-hidden>{s.current === null ? 'default' : 'set'}</span>
      <select
        className="hw-row-select"
        aria-label={s.name}
        value={s.current === null ? '' : String(s.current)}
        onChange={(e) => { if (e.target.value === '') onReset(s.id); else onApply(s.id, Number(e.target.value)); }}>
        <option value="">Driver default</option>
        {!known && <option value={String(s.current)}>Custom ({s.current})</option>}
        {s.options.map((o) => (
          <option key={o.value} value={String(o.value)}>{o.label}{o.perf ? '  · perf' : ''}</option>
        ))}
      </select>
    </div>
  );
}

export function NvidiaOptimizer() {
  const [tab, setTab] = useState<Tab>(() => tabOf(pendingTweak()) ?? 'cpl');
  const { data: info } = useSwr<NvidiaInfo>('nvidia_info');
  const { data: cpl, refresh: refreshCpl, loading: cplLoading, error: cplError } = useSwr<NvcplResult>('nvcpl_get_settings');
  const [appPath, setAppPath] = useState('');

  // P2: this panel is normally hidden from the sidebar on non-NVIDIA hosts. If
  // it's still reached (direct nav), hide the NVIDIA-only tabs — NVAPI 3D
  // settings and the nvidia-smi driver read — and keep the generic Windows
  // gaming/quality tweaks, which apply to any GPU.
  const caps = useCapabilities();
  const noNvidia = caps ? !caps.has_nvidia : false;
  const tabsShown = noNvidia ? TABS.filter((t) => t.id !== 'cpl' && t.id !== 'driver') : TABS;
  useEffect(() => {
    if (noNvidia && (tab === 'cpl' || tab === 'driver')) setTab('perf');
  }, [noNvidia, tab]);

  async function setGpuPref(pref: '1' | '2' | null) {
    const path = appPath.trim();
    if (!path || !path.toLowerCase().endsWith('.exe')) { showNotif('Enter the full path to an .exe', '⚠'); return; }
    const value = `GpuPreference=${pref ?? '0'};`;
    const res = await invoke<{ ok: boolean; error?: string }>('apply_registry', { key: 'HKCU:\\Software\\Microsoft\\DirectX\\UserGpuPreferences', name: path, value, kind: 'string' });
    if (res?.ok) {
      const label = pref === '2' ? 'high performance' : pref === '1' ? 'power saving' : 'system default';
      showNotif(`GPU preference for ${path.split('\\').pop()}: ${label}`, '✓');
      addAudit('GPU SELECTOR', `${path} → ${label}`, 'ok');
    } else {
      showNotif(res?.error || 'Write failed', '✕');
    }
  }

  async function applyCpl(id: number, value: number) {
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('nvcpl_apply_setting', { settingId: id, value });
    if (res?.ok) {
      showNotif(res.msg ?? 'Control Panel setting applied', '✓');
      addAudit('NVCPL', res.msg ?? `setting ${id} → ${value}`, 'ok');
      refreshCpl();
    } else {
      const msg = res?.error || 'NVAPI write failed (NVIDIA driver required)';
      showNotif(msg, '✕');
      addAudit('NVCPL', msg, 'warn');
    }
  }

  async function resetCpl(id: number) {
    const r = await invoke<{ ok: boolean; msg?: string; error?: string }>('nvcpl_reset_setting', { settingId: id });
    showNotif(r?.ok ? r.msg ?? 'Reset to driver default' : r?.error ?? 'Reset failed', r?.ok ? '✓' : '✕');
    if (r?.ok) refreshCpl();
  }

  async function applyPerfLevers() {
    const res = await invoke<{ ok: boolean; msg?: string; applied?: string[]; error?: string }>('nvcpl_apply_perf_levers');
    if (res?.ok) {
      showNotif(res.msg ?? 'Performance levers applied', '✓');
      addAudit('NVCPL', (res.applied ?? []).join(' · ') || 'performance levers', 'ok');
      refreshCpl();
    } else {
      const msg = res?.error || 'NVAPI write failed (NVIDIA driver required)';
      showNotif(msg, '✕');
      addAudit('NVCPL', msg, 'warn');
    }
  }

  async function revertPerfLevers() {
    const res = await invoke<{ ok: boolean; restored?: number; msg?: string; error?: string }>('nvcpl_reset_perf_levers');
    showNotif(res?.ok ? res.msg ?? `Reverted (${res.restored ?? 0})` : res?.error || 'Revert failed', res?.ok ? '✓' : '✕');
    if (res?.ok) refreshCpl();
  }

  const sub = info?.ok
    ? [info.gpus?.[0]?.name, `HAGS ${info.hags ? 'on' : 'off'}`, `Game Mode ${info.game_mode ? 'on' : 'off'}`].filter(Boolean).join(' · ')
    : 'GPU and Windows graphics tuning — every switch is a real system write';

  return (
    <>
      <div className="page-header">
        <div className="page-title">NVIDIA Optimizer</div>
        <div className="page-sub">{sub}</div>
      </div>

      {noNvidia && (
        <div className="alert alert-info">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>No NVIDIA GPU detected — the NVIDIA Control Panel (NVAPI) and driver controls are hidden. The Windows gaming and image-quality tweaks apply to any GPU.</div>
        </div>
      )}

      <Seg label="NVIDIA Optimizer sections" options={tabsShown} value={tab} onChange={setTab} />

      {tab === 'cpl' && (
        <>
        <div className="card mb8">
          <div className="card-title"><Zap aria-hidden strokeWidth={1.75} />
            One-click performance
            <button type="button" className="btn btn-quiet" onClick={() => void revertPerfLevers()}><RotateCcw aria-hidden strokeWidth={1.75} /> Revert</button>
          </div>
          <div className="sec-item">
            <span className="sec-icon"><Zap size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">Power management: prefer max performance · Low latency mode: on</div>
              <div className="sec-desc">
                Holds GPU clocks high between frames (fewer 1%-low stutters) and caps the render queue to one frame. Both are
                captured to Restore Points first, so this reverts cleanly — prove it with a PresentMon before/after.
              </div>
            </div>
            <button type="button" className="btn btn-primary" disabled={!cpl?.ok} onClick={() => void applyPerfLevers()}>Apply performance levers</button>
          </div>
        </div>
        <div className="card mb8">
          <div className="card-title"><Box aria-hidden strokeWidth={1.75} />3D settings <span className="hw-title-sub">NVAPI · global profile</span></div>
          {!cpl && cplError ? <LoadFailed what="NVIDIA 3D settings" onRetry={refreshCpl} busy={cplLoading} />
            : !cpl ? <div className="empty">Loading NVAPI…</div>
            : !cpl.ok ? <div className="empty">{cpl.error ?? 'NVAPI unavailable — NVIDIA GPU + driver required.'}</div>
            : (cpl.settings ?? []).length === 0 ? <div className="empty">No settings available.</div>
            : (() => {
                const all = cpl.settings ?? [], ogl = all.filter((s) => s.ogl_only);
                return (
                  <>
                    {all.filter((s) => !s.ogl_only).map((s) => <CplRow key={s.id} s={s} onApply={applyCpl} onReset={resetCpl} />)}
                    {ogl.length > 0 && (
                      <>
                        <div className="hw-subhead">
                          <div className="hw-subhead-t">OpenGL-only settings</div>
                          <div className="hw-subhead-d">
                            Only the OpenGL driver reads these — they do nothing for DirectX 11/12 or Vulkan games. Triple buffering also
                            needs OpenGL V-Sync on. Use them for OpenGL titles (Minecraft Java, emulators, older games).
                          </div>
                        </div>
                        {ogl.map((s) => <CplRow key={s.id} s={s} onApply={applyCpl} onReset={resetCpl} />)}
                      </>
                    )}
                  </>
                );
              })()}
          <p className="hw-para">The real Control Panel 3D settings, read and written through NVIDIA's driver API — not registry guesses. Options tagged “perf” favour performance.</p>
        </div>
        </>
      )}

      {tab === 'perf' && (
        <>
          <div className="card mb8"><div className="card-title"><CircuitBoard aria-hidden strokeWidth={1.75} />GPU scheduling</div><TweakRows tweaks={PERF_GPU} auditTag="NVIDIA TWEAK" /></div>
          <div className="card mb8"><div className="card-title"><Gamepad2 aria-hidden strokeWidth={1.75} />Windows gaming settings</div><TweakRows tweaks={PERF_WIN} auditTag="NVIDIA TWEAK" /></div>
        </>
      )}

      {tab === 'quality' && (
        <div className="card mb8"><div className="card-title"><Images aria-hidden strokeWidth={1.75} />How games are drawn on screen</div><TweakRows tweaks={QUALITY} auditTag="NVIDIA TWEAK" /></div>
      )}

      {tab === 'selector' && (
        <>
          <div className="card mb8">
            <div className="card-title"><CircuitBoard aria-hidden strokeWidth={1.75} />Detected GPUs</div>
            {info?.gpus?.length
              ? info.gpus.map((g, i) => (
                <div className="sec-item" key={i}>
                  <span className="sec-icon"><CircuitBoard size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div className="sec-text"><div className="sec-name">{g.name}</div></div>
                  <span className="num hw-mono-meta">{Number(g.vram) || 0} GB VRAM</span>
                </div>
              ))
              : <div className="empty">No GPU detected.</div>}
          </div>
          <div className="card mb8">
            <div className="card-title"><AppWindow aria-hidden strokeWidth={1.75} />Per-app GPU preference</div>
            <p className="hw-para hw-para-top">
              Pin an app to the high-performance or power-saving GPU — the same DirectX\UserGpuPreferences switch Windows' Graphics
              settings page writes.
            </p>
            <label className="hw-field hw-field-wide">
              <span>Full path to the app's .exe</span>
              <input type="text" className="mono" spellCheck={false} placeholder="C:\Games\game.exe" value={appPath} onChange={(e) => setAppPath(e.target.value)} />
            </label>
            <div className="btn-row">
              <button type="button" className="btn btn-ghost" onClick={() => void setGpuPref('2')}><Gauge aria-hidden strokeWidth={1.75} /> High performance</button>
              <button type="button" className="btn btn-ghost" onClick={() => void setGpuPref('1')}><BatteryMedium aria-hidden strokeWidth={1.75} /> Power saving</button>
              <button type="button" className="btn btn-quiet" onClick={() => void setGpuPref(null)}><RotateCcw aria-hidden strokeWidth={1.75} /> System default</button>
            </div>
          </div>
        </>
      )}

      {tab === 'driver' && (
        <div className="card mb8">
          <div className="card-title"><Package aria-hidden strokeWidth={1.75} />Driver status</div>
          <div className="sec-item">
            <span className="sec-icon"><Package size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text"><div className="sec-name">Installed NVIDIA driver</div><div className="sec-desc">{info?.driver ? `Driver version ${info.driver}` : 'No NVIDIA driver detected on this PC'}</div></div>
            <span className={`sec-badge ${info?.driver ? 'badge-ok' : 'badge-neutral'}`}>{info?.driver || 'n/a'}</span>
          </div>
          <p className="hw-para">
            Read straight from the driver (nvidia-smi). GridLock does not install drivers — use the NVIDIA App or
            <span className="mono"> nvidia.com/drivers</span> (Studio for stability, Game Ready for newest game support).
          </p>
        </div>
      )}

      <ProofRun lever="nvidia_perf" label="NVIDIA Optimizer" />
    </>
  );
}
