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
          {s.ogl_only ? <span style={{ fontSize: 9, marginLeft: 6, padding: '1px 5px', borderRadius: 4, border: '0.5px solid #d9a441', color: '#d9a441', verticalAlign: 'middle' }} title="Only affects OpenGL apps — no effect on DirectX or Vulkan games">OpenGL only</span> : null}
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
      showNotif(res.msg ?? 'Performance levers applied', '🚀');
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
    ? [info.gpus?.[0]?.name, `HAGS ${info.hags ? 'ON' : 'OFF'}`, `Game Mode ${info.game_mode ? 'ON' : 'OFF'}`].filter(Boolean).join(' · ')
    : 'GPU & Windows graphics tuning — every switch is a real system write';

  return (
    <>
      <div className="page-header">
        <div className="page-title">NVIDIA Optimizer</div>
        <div className="page-sub">{sub}</div>
      </div>

      {noNvidia && (
        <div className="card mb8" style={{ borderColor: 'var(--border2)' }}>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
            No NVIDIA GPU detected — the NVIDIA Control Panel (NVAPI) and driver controls are hidden. The Windows gaming and
            image-quality tweaks below apply to any GPU.
          </div>
        </div>
      )}

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {tabsShown.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      {tab === 'cpl' && (
        <>
        <div className="card mb8">
          <div className="card-title">⚡ One-Click Performance</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
            The two driver settings with a real, measurable effect: <b>Power Management Mode → Prefer Max Performance</b> (holds GPU
            clocks high instead of down-clocking between frames — fewer 1%-low stutters) and <b>Low Latency Mode → On</b> (caps the
            render queue to one frame; driver-side latency reduction — true Reflex is a per-game feature). Both are captured to
            <b> Restore Points</b> before the write, so this reverts cleanly — prove the gain with a PresentMon before/after capture.
          </div>
          <div className="btn-row" style={{ margin: 0, flexWrap: 'wrap' }}>
            <button className="btn btn-primary" disabled={!cpl?.ok} onClick={() => void applyPerfLevers()}>🚀 Apply Performance Levers</button>
            <button className="btn btn-ghost" onClick={() => void revertPerfLevers()}>↩ Revert</button>
          </div>
        </div>
        <div className="card mb8">
          <div className="card-title">NVIDIA Control Panel · 3D Settings</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 6 }}>
            These are the <b>real</b> Control Panel 3D settings, read and written through NVIDIA's driver API (NVAPI) — not registry
            guesses. They apply to the global profile, exactly like the NVIDIA Control Panel. Options that favour performance are tagged
            <span className="sec-badge badge-ok" style={{ fontSize: 9, verticalAlign: 'middle' }}>PERF</span>.
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)' }}>
            {!cpl && cplError ? <LoadFailed what="NVIDIA 3D settings" onRetry={refreshCpl} busy={cplLoading} />
              : !cpl ? 'Loading NVAPI…'
              : !cpl.ok ? <div style={{ color: 'var(--text3)' }}>{cpl.error ?? 'NVAPI unavailable — NVIDIA GPU + driver required.'}</div>
              : (cpl.settings ?? []).length === 0 ? 'No settings available.'
              : (() => {
                  const all = cpl.settings ?? [], ogl = all.filter((s) => s.ogl_only);
                  return (
                    <>
                      {all.filter((s) => !s.ogl_only).map((s) => <CplRow key={s.id} s={s} onApply={applyCpl} onReset={resetCpl} />)}
                      {ogl.length > 0 && (
                        <div style={{ marginTop: 14, paddingTop: 10, borderTop: '0.5px solid var(--border2)' }}>
                          <div style={{ fontSize: 11, fontWeight: 600, color: 'var(--text2)', marginBottom: 2 }}>OpenGL-only settings</div>
                          <div style={{ fontSize: 11, color: 'var(--text3)', lineHeight: 1.6, marginBottom: 8 }}>
                            These write correctly, but only the <b>OpenGL</b> driver reads them — they do <b>nothing</b> for DirectX 11/12 or
                            Vulkan games (almost everything modern), which is why toggling them rarely changes FPS. Triple Buffering also needs
                            OpenGL V-Sync <b>On</b> to take effect. Use them only for OpenGL titles (Minecraft Java, emulators, older games).
                          </div>
                          {ogl.map((s) => <CplRow key={s.id} s={s} onApply={applyCpl} onReset={resetCpl} />)}
                        </div>
                      )}
                    </>
                  );
                })()}
          </div>
        </div>
        </>
      )}

      {tab === 'perf' && (
        <>
          <div className="card mb8"><div className="card-title">GPU Scheduling</div><TweakRows tweaks={PERF_GPU} auditTag="NVIDIA TWEAK" /></div>
          <div className="card mb8"><div className="card-title">Windows Gaming Settings</div><TweakRows tweaks={PERF_WIN} auditTag="NVIDIA TWEAK" /></div>
        </>
      )}

      {tab === 'quality' && (
        <div className="card mb8"><div className="card-title">How Games Are Drawn On Screen</div><TweakRows tweaks={QUALITY} auditTag="NVIDIA TWEAK" /></div>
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
              <input type="text" aria-label="Path to the app's .exe" spellCheck={false} placeholder="C:\Games\game.exe" value={appPath} onChange={(e) => setAppPath(e.target.value)}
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
            <div className="sec-text"><div className="sec-name">Installed NVIDIA driver</div><div className="sec-desc">{info?.driver ? `Driver version ${info.driver}` : 'No NVIDIA driver detected on this PC'}</div></div>
            <div className={`sec-badge ${info?.driver ? 'badge-ok' : 'badge-neutral'}`}>{info?.driver || 'N/A'}</div>
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginTop: 10, lineHeight: 1.6 }}>
            GridLock reads the version straight from the driver (nvidia-smi) and does not auto-install drivers — driver installs are
            system-critical and belong to NVIDIA's signed installer. Update path: the <b>NVIDIA App</b>, or
            <span style={{ fontFamily: 'var(--mono)' }}> nvidia.com/drivers</span> (pick "Studio" for stability or "Game Ready" for newest game support).
          </div>
        </div>
      )}

      <ProofRun lever="nvidia_perf" label="NVIDIA Optimizer" />
    </>
  );
}
