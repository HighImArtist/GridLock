// Game FPS Boost (v3). ONLY safe, performance-positive settings — nothing here
// touches TPM, Secure Boot, memory integrity (VBS/HVCI), test signing or kernel
// drivers, so EAC/BattlEye/Vanguard run unaffected. Same registry tweaks and
// apply_oc_profile power-plan switch as v2.
import { useRef } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { TweakRows, type TweakRowsHandle } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';

const MMPROF = 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile';
const GAMES = `${MMPROF}\\Tasks\\Games`;

const PIPELINE: RegTweak[] = [
  { id: 'fps-gamemode', name: 'Windows Game Mode', desc: 'Prioritizes the foreground game for CPU/GPU and parks Windows Update activity while playing. Microsoft’s own switch — fully anti-cheat safe.', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'AutoGameModeEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'fps-gamedvr', name: 'Disable Game DVR / background capture', desc: 'Stops the Xbox capture pipeline recording gameplay in the background — frees GPU encode, RAM and a few FPS. (ON = capture disabled.)', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR', value_name: 'AppCaptureEnabled', value: '0', kind: 'dword' }], also_off: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR', value_name: 'AppCaptureEnabled', value: '1', kind: 'dword' }] },
  { id: 'fps-fse', name: 'Disable Fullscreen Optimizations (global)', desc: 'Forces classic exclusive-fullscreen presentation — lower latency and sharper output in some titles; you lose instant alt-tab. Try per-game first if unsure.', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_FSEBehaviorMode', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' }, also_on: [{ key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_DXGIHonorFSEWindowsCompatible', value: '1', kind: 'dword' }, { key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_HonorUserFSEBehaviorMode', value: '1', kind: 'dword' }], also_off: [{ key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_DXGIHonorFSEWindowsCompatible', value: '0', kind: 'dword' }, { key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_HonorUserFSEBehaviorMode', value: '0', kind: 'dword' }] },
  { id: 'fps-gamebarpanel', name: 'Disable Xbox Game Bar startup panel & tips', desc: 'Stops the Game Bar overlay popping its panel and tips when a game launches. The Win+G hotkey still works if you want it.', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'ShowStartupPanel', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'fps-hags', name: 'Hardware-Accelerated GPU Scheduling (HAGS)', desc: 'GPU manages its own scheduling queue — lower latency on RTX-class cards (driver 451+), and required for DLSS 3 Frame Generation. Standard Windows graphics setting, anti-cheat safe. Requires reboot.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers', value_name: 'HwSchMode', on: { value: '2', kind: 'dword' }, off: { value: '1', kind: 'dword' }, reboot: true },
];

const SCHEDULER: RegTweak[] = [
  { id: 'fps-sysresp', name: 'System responsiveness: favor games', desc: 'Lowers the CPU share reserved for background multimedia tasks from 20% to 10%, leaving more headroom for the game.', key: MMPROF, value_name: 'SystemResponsiveness', on: { value: '10', kind: 'dword' }, off: { value: '20', kind: 'dword' } },
  { id: 'fps-netthrottle', name: 'Disable network throttling for multimedia', desc: 'Removes the ~10-packets-per-ms cap Windows applies while multimedia plays — can shave latency spikes in online games on fast connections.', key: MMPROF, value_name: 'NetworkThrottlingIndex', on: { value: '4294967295', kind: 'dword' }, off: { value: '10', kind: 'dword' } },
  { id: 'fps-gametask', name: 'High priority for the "Games" scheduler task', desc: 'Raises the multimedia-scheduler class games run under: CPU priority 6, scheduling category High, SFIO High. The same values pro-gaming guides set; reversible to Windows defaults.', key: GAMES, value_name: 'Priority', on: { value: '6', kind: 'dword' }, off: { value: '2', kind: 'dword' }, also_on: [{ key: GAMES, value_name: 'Scheduling Category', value: 'High', kind: 'string' }, { key: GAMES, value_name: 'SFIO Priority', value: 'High', kind: 'string' }], also_off: [{ key: GAMES, value_name: 'Scheduling Category', value: 'Medium', kind: 'string' }, { key: GAMES, value_name: 'SFIO Priority', value: 'Normal', kind: 'string' }] },
  { id: 'fps-prisep', name: 'Foreground app CPU boost (Win32PrioritySeparation)', desc: 'Gives the focused app (your game) longer, weighted CPU timeslices (value 38/0x26 — the common gaming preset). Disable restores the Windows default.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl', value_name: 'Win32PrioritySeparation', on: { value: '38', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
];

const INPUT: RegTweak[] = [
  { id: 'fps-mouseaccel', name: 'Disable mouse acceleration (Enhance Pointer Precision)', desc: 'Raw 1:1 mouse input — the same distance moved is always the same cursor/aim distance. The first thing every FPS player turns off.', key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseSpeed', on: { value: '0', kind: 'string' }, off: { value: '1', kind: 'string' }, also_on: [{ key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold1', value: '0', kind: 'string' }, { key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold2', value: '0', kind: 'string' }], also_off: [{ key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold1', value: '6', kind: 'string' }, { key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold2', value: '10', kind: 'string' }], relog: true },
  { id: 'fps-visualfx', name: 'Visual effects: best performance', desc: 'Switches Explorer animations, shadows and transitions to the performance preset — frees a little GPU/CPU for the game. Sign out/in to fully apply.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects', value_name: 'VisualFXSetting', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'fps-transparency', name: 'Disable window transparency effects', desc: 'Removes acrylic/blur compositing cost — a small slice of GPU headroom back. (ON = transparency off.)', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'EnableTransparency', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];

export function FpsBoost() {
  const pipeline = useRef<TweakRowsHandle>(null);
  const scheduler = useRef<TweakRowsHandle>(null);
  const input = useRef<TweakRowsHandle>(null);

  async function setPower(profile: 'performance' | 'balanced') {
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('apply_oc_profile', { profile });
    if (res?.ok) {
      showNotif(`Power plan: ${profile === 'performance' ? 'High Performance' : 'Balanced'}`, '✓');
      addAudit('FPS BOOST', `power plan → ${profile}`, 'ok');
    } else {
      showNotif(res?.error || 'Power plan change failed', '✕');
    }
  }

  async function applyAll(dir: 'on' | 'off') {
    await pipeline.current?.applyAll(dir);
    await scheduler.current?.applyAll(dir);
    await input.current?.applyAll(dir);
    await setPower(dir === 'on' ? 'performance' : 'balanced');
    showNotif(dir === 'on' ? 'FPS boost applied — reboot to activate HAGS' : 'All FPS settings reverted to Windows defaults', '✓');
    addAudit('FPS BOOST', dir === 'on' ? 'Boost Everything applied' : 'Reverted all to defaults', 'ok');
  }

  return (
    <>
      <div className="page-header">
        <div className="page-title">Game FPS Boost</div>
        <div className="page-sub">Every safe performance switch in one place — one click to boost, one click to revert</div>
      </div>

      <div className="card mb8" style={{ borderLeft: '3px solid var(--accent)' }}>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          🛡 <b>Anti-cheat guarantee:</b> this panel contains ONLY standard Windows and driver settings. Nothing touches TPM, Secure
          Boot, memory integrity (VBS/HVCI), test signing or kernel drivers — Valorant (Vanguard), Fortnite/Apex (EAC) and Rainbow Six
          (BattlEye) all run unaffected. Settings that interact with games in any other way (like Fullscreen Optimizations) say so in
          their description.
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">One-Click Boost</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>
          Applies every switch below to its performance position and sets the High Performance power plan. <b>Revert All</b> returns
          every value to the Windows default.
        </div>
        <div className="btn-row">
          <button className="btn btn-primary" onClick={() => void applyAll('on')}>🚀 Boost Everything</button>
          <button className="btn btn-ghost" onClick={() => void applyAll('off')}>↩ Revert All to Defaults</button>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Gaming Pipeline</div>
        <TweakRows ref={pipeline} tweaks={PIPELINE} auditTag="FPS BOOST" />
      </div>

      <div className="card mb8">
        <div className="card-title">CPU Scheduler &amp; Network</div>
        <TweakRows ref={scheduler} tweaks={SCHEDULER} auditTag="FPS BOOST" />
      </div>

      <div className="card mb8">
        <div className="card-title">Input &amp; Visuals</div>
        <TweakRows ref={input} tweaks={INPUT} auditTag="FPS BOOST" />
      </div>

      <div className="card mb8">
        <div className="card-title">Power Plan</div>
        <div className="sec-item">
          <div className="sec-text">
            <div className="sec-name">High Performance power plan</div>
            <div className="sec-desc">Keeps CPU cores from parking/down-clocking between frames. Balanced restores the Windows default.</div>
          </div>
          <div className="btn-row" style={{ margin: 0 }}>
            <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void setPower('performance')}>High Performance</button>
            <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void setPower('balanced')}>Balanced</button>
          </div>
        </div>
      </div>
    </>
  );
}
