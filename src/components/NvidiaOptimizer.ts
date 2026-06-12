// NVIDIA Optimizer — four subtabs: Performance · Image Quality · GPU Selector ·
// Driver. Every setting is a REAL registry write through the allowlisted
// `apply_registry` command (HKCU + HKLM\SYSTEM\CurrentControlSet only) or a
// read via `nvidia_info`; nothing here is cosmetic. Settings are curated for
// Win10/11 gaming boxes and grouped in small sub-sections per category.
import type { PanelComponent, NvidiaInfo } from '../types';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';

type Tab = 'perf' | 'quality' | 'selector' | 'driver';

interface RegSetting {
  id: string;
  name: string;
  desc: string;
  key: string;
  value_name: string;
  on: { value: string; kind: 'dword' | 'string' };
  off: { value: string; kind: 'dword' | 'string' };
  reboot?: boolean;
}

// ── Performance ──────────────────────────────────────────────
const PERF_GPU: RegSetting[] = [
  {
    id: 'hags',
    name: 'Hardware-Accelerated GPU Scheduling (HAGS)',
    desc: 'Lets the GPU manage its own scheduling queue — lower latency on RTX cards (driver 451+). Requires reboot.',
    key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers',
    value_name: 'HwSchMode',
    on: { value: '2', kind: 'dword' },
    off: { value: '1', kind: 'dword' },
    reboot: true,
  },
  {
    id: 'vrr',
    name: 'Windowed-Game Optimizations + VRR',
    desc: 'Global DirectX flip-model upgrade & variable refresh rate for windowed games (Win11).',
    key: 'HKCU:\\Software\\Microsoft\\DirectX\\UserGpuPreferences',
    value_name: 'DirectXUserGlobalSettings',
    on: { value: 'SwapEffectUpgradeEnable=1;VRROptimizeEnable=1;', kind: 'string' },
    off: { value: 'SwapEffectUpgradeEnable=0;VRROptimizeEnable=0;', kind: 'string' },
  },
];

const PERF_WIN: RegSetting[] = [
  {
    id: 'gamemode',
    name: 'Windows Game Mode',
    desc: 'Prioritizes the foreground game and parks background activity (Win10/11 curated default: ON).',
    key: 'HKCU:\\Software\\Microsoft\\GameBar',
    value_name: 'AutoGameModeEnabled',
    on: { value: '1', kind: 'dword' },
    off: { value: '0', kind: 'dword' },
  },
  {
    id: 'gamedvr',
    name: 'Disable Game DVR / background capture',
    desc: 'Stops the Xbox capture pipeline recording in the background — frees GPU encode + RAM. (ON = capture disabled.)',
    key: 'HKCU:\\System\\GameConfigStore',
    value_name: 'GameDVR_Enabled',
    on: { value: '0', kind: 'dword' },
    off: { value: '1', kind: 'dword' },
  },
];

// ── Image Quality ────────────────────────────────────────────
const QUALITY: RegSetting[] = [
  {
    id: 'fse',
    name: 'Disable Fullscreen Optimizations (global)',
    desc: 'Forces classic exclusive fullscreen behaviour — sharper presentation/lower latency in some titles, loses fast alt-tab.',
    key: 'HKCU:\\System\\GameConfigStore',
    value_name: 'GameDVR_FSEBehaviorMode',
    on: { value: '2', kind: 'dword' },
    off: { value: '0', kind: 'dword' },
  },
  {
    id: 'transparency',
    name: 'Disable window transparency effects',
    desc: 'Removes acrylic/blur compositing cost — crisper UI, a little GPU headroom back. (ON = transparency off.)',
    key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize',
    value_name: 'EnableTransparency',
    on: { value: '0', kind: 'dword' },
    off: { value: '1', kind: 'dword' },
  },
  {
    id: 'visualfx',
    name: 'Visual effects: best performance',
    desc: 'Switches Explorer animations/shadows to the performance preset (off restores "let Windows decide"). Sign out/in to fully apply.',
    key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects',
    value_name: 'VisualFXSetting',
    on: { value: '2', kind: 'dword' },
    off: { value: '0', kind: 'dword' },
  },
];

const esc = (s: string) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

function settingRow(s: RegSetting): string {
  return `
    <div class="sec-item">
      <div class="sec-text">
        <div class="sec-name">${esc(s.name)}</div>
        <div class="sec-desc">${esc(s.desc)}</div>
      </div>
      <div class="btn-row" style="margin:0">
        <button class="btn btn-primary" data-set="${s.id}" data-dir="on" style="font-size:11px">Enable</button>
        <button class="btn btn-ghost" data-set="${s.id}" data-dir="off" style="font-size:11px">Revert</button>
      </div>
    </div>`;
}

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">NVIDIA Optimizer</div>
    <div class="page-sub" id="nv-sub">GPU &amp; Windows graphics tuning — every switch is a real system write</div>
  </div>

  <div class="btn-row" style="margin-bottom:16px" id="nv-tabs">
    <button class="btn btn-primary" data-tab="perf">⚡ Performance</button>
    <button class="btn btn-ghost" data-tab="quality">🎨 Image Quality</button>
    <button class="btn btn-ghost" data-tab="selector">🎯 GPU Selector</button>
    <button class="btn btn-ghost" data-tab="driver">📦 Driver</button>
  </div>

  <div id="nv-tab-perf">
    <div class="card mb8">
      <div class="card-title">GPU Scheduling</div>
      ${PERF_GPU.map(settingRow).join('')}
    </div>
    <div class="card mb8">
      <div class="card-title">Windows Gaming (curated Win10/11)</div>
      ${PERF_WIN.map(settingRow).join('')}
    </div>
  </div>

  <div id="nv-tab-quality" style="display:none">
    <div class="card mb8">
      <div class="card-title">Presentation &amp; Compositing</div>
      ${QUALITY.map(settingRow).join('')}
    </div>
  </div>

  <div id="nv-tab-selector" style="display:none">
    <div class="card mb8">
      <div class="card-title">Detected GPUs</div>
      <div id="nv-gpus" style="font-size:12px;color:var(--text2)">…</div>
    </div>
    <div class="card mb8">
      <div class="card-title">Per-App GPU Preference</div>
      <div style="font-size:12px;color:var(--text2);margin-bottom:10px">
        Pin an application to the high-performance GPU (or the power-saving one) —
        same registry switch the Windows "Graphics settings" page writes
        (DirectX\\UserGpuPreferences). Paste the full path to the app's .exe.
      </div>
      <div style="display:flex;gap:8px;margin-bottom:8px">
        <input id="nv-app-path" type="text" placeholder="C:\\Games\\game.exe"
          style="flex:1;background:var(--bg3);border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:8px 12px;color:var(--text);font-family:var(--mono);font-size:12px;outline:none" />
      </div>
      <div class="btn-row">
        <button class="btn btn-primary" id="nv-gpu-high">🚀 High Performance</button>
        <button class="btn btn-ghost" id="nv-gpu-save">🔋 Power Saving</button>
        <button class="btn btn-ghost" id="nv-gpu-auto">↩ System Default</button>
      </div>
    </div>
  </div>

  <div id="nv-tab-driver" style="display:none">
    <div class="card mb8">
      <div class="card-title">Driver Status</div>
      <div class="sec-item">
        <div class="sec-text"><div class="sec-name">Installed NVIDIA driver</div><div class="sec-desc" id="nv-driver-desc">querying nvidia-smi…</div></div>
        <div class="sec-badge badge-neutral" id="nv-driver">…</div>
      </div>
      <div style="font-size:12px;color:var(--text2);margin-top:10px;line-height:1.6">
        GridLock reads the version straight from the driver (nvidia-smi) and does not
        auto-install drivers — driver installs are system-critical and belong to NVIDIA's
        signed installer. Update path: the <b>NVIDIA App</b>, or
        <span style="font-family:var(--mono)">nvidia.com/drivers</span> (pick "Studio" for
        stability or "Game Ready" for newest game support).
      </div>
    </div>
  </div>
`;

export function create(): PanelComponent {
  const ALL = [...PERF_GPU, ...PERF_WIN, ...QUALITY];
  const el = (id: string) => document.getElementById(id);

  async function applySetting(s: RegSetting, dir: 'on' | 'off') {
    const v = s[dir];
    const res = await invoke<{ ok: boolean; error?: string }>('apply_registry', {
      key: s.key, name: s.value_name, value: v.value, kind: v.kind,
    });
    if (res?.ok) {
      const note = `${s.name}: ${dir === 'on' ? 'enabled' : 'reverted'}${s.reboot ? ' (reboot required)' : ''}`;
      showNotif(note, '✓');
      addAudit('NVIDIA TWEAK', note, 'ok');
    } else {
      const msg = res?.error || 'Write failed (admin rights may be required)';
      showNotif(msg, '✕');
      addAudit('NVIDIA TWEAK', `${s.name}: ${msg}`, 'warn');
    }
  }

  async function setGpuPref(pref: '1' | '2' | null) {
    const path = (el('nv-app-path') as HTMLInputElement | null)?.value?.trim();
    if (!path || !path.toLowerCase().endsWith('.exe')) {
      showNotif('Enter the full path to an .exe', '⚠');
      return;
    }
    // pref null = system default → write GpuPreference=0; (the OS treats 0 as auto)
    const value = `GpuPreference=${pref ?? '0'};`;
    const res = await invoke<{ ok: boolean; error?: string }>('apply_registry', {
      key: 'HKCU:\\Software\\Microsoft\\DirectX\\UserGpuPreferences',
      name: path, value, kind: 'string',
    });
    if (res?.ok) {
      const label = pref === '2' ? 'high performance' : pref === '1' ? 'power saving' : 'system default';
      showNotif(`GPU preference for ${path.split('\\').pop()}: ${label}`, '✓');
      addAudit('GPU SELECTOR', `${path} → ${label}`, 'ok');
    } else {
      showNotif(res?.error || 'Write failed', '✕');
    }
  }

  async function loadInfo() {
    const info = await invoke<NvidiaInfo>('nvidia_info');
    const gpus = el('nv-gpus');
    if (gpus) {
      gpus.innerHTML = info?.gpus?.length
        ? info.gpus.map((g) => `<div class="sec-item"><div class="sec-text"><div class="sec-name">${esc(g.name)}</div><div class="sec-desc">${g.vram} GB VRAM</div></div></div>`).join('')
        : 'No GPU detected.';
    }
    const drv = el('nv-driver');
    const drvDesc = el('nv-driver-desc');
    if (drv) {
      drv.textContent = info?.driver || 'N/A';
      drv.className = `sec-badge ${info?.driver ? 'badge-ok' : 'badge-neutral'}`;
    }
    if (drvDesc) {
      drvDesc.textContent = info?.driver
        ? `nvidia-smi reports driver ${info.driver}`
        : 'nvidia-smi not available — NVIDIA driver not detected';
    }
    const sub = el('nv-sub');
    if (sub && info?.ok) {
      const bits = [
        info.gpus?.[0]?.name,
        `HAGS ${info.hags ? 'ON' : 'OFF'}`,
        `Game Mode ${info.game_mode ? 'ON' : 'OFF'}`,
      ].filter(Boolean);
      sub.textContent = bits.join(' · ');
    }
  }

  function switchTab(tab: Tab) {
    (['perf', 'quality', 'selector', 'driver'] as Tab[]).forEach((t) => {
      const pane = el(`nv-tab-${t}`);
      if (pane) pane.style.display = t === tab ? '' : 'none';
    });
    document.querySelectorAll<HTMLButtonElement>('#nv-tabs [data-tab]').forEach((b) => {
      b.className = `btn ${b.dataset.tab === tab ? 'btn-primary' : 'btn-ghost'}`;
    });
  }

  return {
    init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;
      vp.querySelector('#nv-tabs')?.addEventListener('click', (e) => {
        const btn = (e.target as HTMLElement).closest('[data-tab]') as HTMLElement | null;
        if (btn?.dataset.tab) switchTab(btn.dataset.tab as Tab);
      });
      // One delegated listener covers every Enable/Revert button.
      vp.addEventListener('click', (e) => {
        const btn = (e.target as HTMLElement).closest('[data-set]') as HTMLElement | null;
        if (!btn) return;
        const s = ALL.find((x) => x.id === btn.dataset.set);
        if (s) void applySetting(s, btn.dataset.dir === 'off' ? 'off' : 'on');
      });
      el('nv-gpu-high')?.addEventListener('click', () => void setGpuPref('2'));
      el('nv-gpu-save')?.addEventListener('click', () => void setGpuPref('1'));
      el('nv-gpu-auto')?.addEventListener('click', () => void setGpuPref(null));
      void loadInfo();
    },
  };
}
