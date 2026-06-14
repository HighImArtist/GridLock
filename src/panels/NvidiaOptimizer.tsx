// NVIDIA Optimizer (v3). Subtabs: Control Panel · Performance · Image Quality ·
// GPU Selector · Driver. Every setting is a REAL registry write via allowlisted
// apply_registry, a TweakRows toggle, or a live NVAPI call (nvcpl_*) / nvidia_info
// read. Overclocking lives in the dedicated Overclock Suite panel.
import { useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { useSwr } from '../hooks/useSwr';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';
import type { NvidiaInfo, NvcplResult, NvcplSetting } from '../types';

type Tab = 'cpl' | 'perf' | 'quality' | 'selector' | 'driver';

const PERF_GPU: RegTweak[] = [
  { id: 'hags', name: 'Hardware-Accelerated GPU Scheduling (HAGS)', desc: 'Lets the GPU manage its own scheduling queue — lower latency on RTX cards (driver 451+). Requires reboot.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers', value_name: 'HwSchMode', on: { value: '2', kind: 'dword' }, off: { value: '1', kind: 'dword' }, reboot: true },
  { id: 'vrr', name: 'Windowed-Game Optimizations + VRR', desc: 'Global DirectX flip-model upgrade & variable refresh rate for windowed games (Win11).', key: 'HKCU:\\Software\\Microsoft\\DirectX\\UserGpuPreferences', value_name: 'DirectXUserGlobalSettings', on: { value: 'SwapEffectUpgradeEnable=1;VRROptimizeEnable=1;', kind: 'string' }, off: { value: 'SwapEffectUpgradeEnable=0;VRROptimizeEnable=0;', kind: 'string' } },
];
const PERF_WIN: RegTweak[] = [
  { id: 'gamemode', name: 'Windows Game Mode', desc: 'Prioritizes the foreground game and parks background activity (Win10/11 curated default: ON).', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'AutoGameModeEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'gamedvr', name: 'Disable Game DVR / background capture', desc: 'Stops the Xbox capture pipeline recording in the background — frees GPU encode + RAM. (ON = capture disabled.)', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];
const QUALITY: RegTweak[] = [
  { id: 'fse', name: 'Disable Fullscreen Optimizations (global)', desc: 'Forces classic exclusive fullscreen behaviour — sharper presentation/lower latency in some titles, loses fast alt-tab.', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_FSEBehaviorMode', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'transparency', name: 'Disable window transparency effects', desc: 'Removes acrylic/blur compositing cost — crisper UI, a little GPU headroom back. (ON = transparency off.)', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'EnableTransparency', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'visualfx', name: 'Visual effects: best performance', desc: 'Switches Explorer animations/shadows to the performance preset (off restores "let Windows decide"). Sign out/in to fully apply.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects', value_name: 'VisualFXSetting', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const TABS: { id: Tab; label: string }[] = [
  { id: 'cpl', label: '🎛️ Control Panel' },
  { id: 'perf', label: '⚡ Performance' },
  { id: 'quality', label: '🎨 Image Quality' },
  { id: 'selector', label: '🎯 GPU Selector' },
  { id: 'driver', label: '📦 Driver' },
];

function CplRow({ s, onApply, onReset }: { s: NvcplSetting; onApply: (id: number, v: number) => void; onReset: (id: number) => void }) {
  const cur = s.current === null ? 'driver default' : 'set';
  return (
    <div className="sec-item" style={{ alignItems: 'flex-start', flexDirection: 'column', gap: 8 }}>
      <div className="sec-text" style={{ width: '100%' }}>
        <div className="sec-name">
          {s.name}
          <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>{s.perf_label}</span>
          <span style={{ fontSize: 10, color: 'var(--text3)', marginLeft: 4 }}>({cur})</span>
        </div>
        <div className="sec-desc">{s.desc}</div>
      </div>
      <div className="btn-row" style={{ margin: 0, flexWrap: 'wrap' }}>
        {s.options.map((o) => {
          const active = s.current !== null && s.current === o.value;
          return (
            <button key={o.value} className={active ? 'btn btn-primary' : 'btn btn-ghost'} style={{ fontSize: 11 }} onClick={() => onApply(s.id, o.value)}>
              {o.label}{o.perf ? <span style={{ fontSize: 8, opacity: 0.85, border: '0.5px solid currentColor', borderRadius: 3, padding: '0 3px', marginLeft: 4, verticalAlign: 'middle' }}>PERF</span> : null}
            </button>
          );
        })}
        <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => onReset(s.id)}>↩ Driver Default</button>
      </div>
    </div>
  );
}

export function NvidiaOptimizer() {
  const [tab, setTab] = useState<Tab>('cpl');
  const { data: info } = useSwr<NvidiaInfo>('nvidia_info');
  const { data: cpl, refresh: refreshCpl } = useSwr<NvcplResult>('nvcpl_get_settings');
  const [appPath, setAppPath] = useState('');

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

  const sub = info?.ok
    ? [info.gpus?.[0]?.name, `HAGS ${info.hags ? 'ON' : 'OFF'}`, `Game Mode ${info.game_mode ? 'ON' : 'OFF'}`].filter(Boolean).join(' · ')
    : 'GPU & Windows graphics tuning — every switch is a real system write';

  return (
    <>
      <div className="page-header">
        <div className="page-title">NVIDIA Optimizer</div>
        <div className="page-sub">{sub}</div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {TABS.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      {tab === 'cpl' && (
        <div className="card mb8">
          <div className="card-title">NVIDIA Control Panel · 3D Settings</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 6 }}>
            These are the <b>real</b> Control Panel 3D settings, read and written through NVIDIA's driver API (NVAPI) — not registry
            guesses. They apply to the global profile, exactly like the NVIDIA Control Panel. Options that favour performance are tagged
            <span className="sec-badge badge-ok" style={{ fontSize: 9, verticalAlign: 'middle' }}>PERF</span>.
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)' }}>
            {!cpl ? 'Loading NVAPI…'
              : !cpl.ok ? <div style={{ color: 'var(--text3)' }}>{cpl.error ?? 'NVAPI unavailable — NVIDIA GPU + driver required.'}</div>
              : (cpl.settings ?? []).length === 0 ? 'No settings available.'
              : (cpl.settings ?? []).map((s) => <CplRow key={s.id} s={s} onApply={applyCpl} onReset={resetCpl} />)}
          </div>
        </div>
      )}

      {tab === 'perf' && (
        <>
          <div className="card mb8"><div className="card-title">GPU Scheduling</div><TweakRows tweaks={PERF_GPU} auditTag="NVIDIA TWEAK" /></div>
          <div className="card mb8"><div className="card-title">Windows Gaming (curated Win10/11)</div><TweakRows tweaks={PERF_WIN} auditTag="NVIDIA TWEAK" /></div>
        </>
      )}

      {tab === 'quality' && (
        <div className="card mb8"><div className="card-title">Presentation &amp; Compositing</div><TweakRows tweaks={QUALITY} auditTag="NVIDIA TWEAK" /></div>
      )}

      {tab === 'selector' && (
        <>
          <div className="card mb8">
            <div className="card-title">Detected GPUs</div>
            <div style={{ fontSize: 12, color: 'var(--text2)' }}>
              {info?.gpus?.length
                ? info.gpus.map((g, i) => (
                  <div className="sec-item" key={i}><div className="sec-text"><div className="sec-name">{g.name}</div><div className="sec-desc">{Number(g.vram) || 0} GB VRAM</div></div></div>
                ))
                : 'No GPU detected.'}
            </div>
          </div>
          <div className="card mb8">
            <div className="card-title">Per-App GPU Preference</div>
            <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>
              Pin an application to the high-performance GPU (or the power-saving one) — same registry switch the Windows "Graphics
              settings" page writes (DirectX\UserGpuPreferences). Paste the full path to the app's .exe.
            </div>
            <div style={{ display: 'flex', gap: 8, marginBottom: 8 }}>
              <input type="text" placeholder="C:\Games\game.exe" value={appPath} onChange={(e) => setAppPath(e.target.value)}
                style={{ flex: 1, background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '8px 12px', color: 'var(--text)', fontFamily: 'var(--mono)', fontSize: 12, outline: 'none' }} />
            </div>
            <div className="btn-row">
              <button className="btn btn-primary" onClick={() => void setGpuPref('2')}>🚀 High Performance</button>
              <button className="btn btn-ghost" onClick={() => void setGpuPref('1')}>🔋 Power Saving</button>
              <button className="btn btn-ghost" onClick={() => void setGpuPref(null)}>↩ System Default</button>
            </div>
          </div>
        </>
      )}

      {tab === 'driver' && (
        <div className="card mb8">
          <div className="card-title">Driver Status</div>
          <div className="sec-item">
            <div className="sec-text"><div className="sec-name">Installed NVIDIA driver</div><div className="sec-desc">{info?.driver ? `nvidia-smi reports driver ${info.driver}` : 'nvidia-smi not available — NVIDIA driver not detected'}</div></div>
            <div className={`sec-badge ${info?.driver ? 'badge-ok' : 'badge-neutral'}`}>{info?.driver || 'N/A'}</div>
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginTop: 10, lineHeight: 1.6 }}>
            GridLock reads the version straight from the driver (nvidia-smi) and does not auto-install drivers — driver installs are
            system-critical and belong to NVIDIA's signed installer. Update path: the <b>NVIDIA App</b>, or
            <span style={{ fontFamily: 'var(--mono)' }}> nvidia.com/drivers</span> (pick "Studio" for stability or "Game Ready" for newest game support).
          </div>
        </div>
      )}
    </>
  );
}
