// Game FPS Boost (v3). ONLY safe, performance-positive settings — nothing here
// touches TPM, Secure Boot, memory integrity (VBS/HVCI), test signing or kernel
// drivers, so EAC/BattlEye/Vanguard run unaffected. Same registry tweaks and
// apply_oc_profile power-plan switch as v2.
import { useRef } from 'react';
import { Cpu, Gauge, Monitor, MousePointer2, RotateCcw, ShieldCheck, TriangleAlert, Zap } from 'lucide-react';
import { useCapabilities } from '../capabilities';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { TweakRows, type TweakRowsHandle } from '../components/TweakRows';
import { ProofRun } from '../components/ProofRun';
import type { RegTweak } from '../ui/tweakrows';

const MMPROF = 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Multimedia\\SystemProfile';
const GAMES = `${MMPROF}\\Tasks\\Games`;

// Ids are per registry VALUE, not per panel: the restore manifest captures the
// original first-write-wins by target but restores by id, so a value shared with
// NVIDIA Optimizer / System Tweaks (gamemode, gamedvr, fse, hags, visualfx,
// transparency, tw-powerthrottle) must use the same id there and here.
const PIPELINE: RegTweak[] = [
  { id: 'gamemode', name: 'Windows Game Mode', desc: 'Tells Windows to put the game you are playing first for processor and graphics time, and to hold off on Windows Update while you play. This is Microsoft’s own switch — completely safe with anti-cheat.', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'AutoGameModeEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'gamedvr', name: 'Turn off background game recording', desc: 'Windows quietly records the last few minutes of your gameplay in the background in case you want to clip it. Switching that off gives you back graphics-card capacity, memory and a few frames per second. (ON here means the recording is turned off.)', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR', value_name: 'AppCaptureEnabled', value: '0', kind: 'dword' }], also_off: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR', value_name: 'AppCaptureEnabled', value: '1', kind: 'dword' }] },
  { id: 'fse', name: 'Disable Fullscreen Optimizations (global)', desc: 'Makes games take over the screen completely, the old-fashioned way, instead of Windows managing the window. In some games that means less input lag and a sharper picture — but Alt-Tabbing out becomes slower. If you are unsure, try it on one game first rather than everything at once.', key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_FSEBehaviorMode', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' }, also_on: [{ key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_DXGIHonorFSEWindowsCompatible', value: '1', kind: 'dword' }, { key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_HonorUserFSEBehaviorMode', value: '1', kind: 'dword' }], also_off: [{ key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_DXGIHonorFSEWindowsCompatible', value: '0', kind: 'dword' }, { key: 'HKCU:\\System\\GameConfigStore', value_name: 'GameDVR_HonorUserFSEBehaviorMode', value: '0', kind: 'dword' }] },
  { id: 'fps-gamebarpanel', name: 'Stop the Xbox Game Bar popping up', desc: 'Stops the Xbox Game Bar throwing its panel and tips on screen every time you launch a game. You can still open it yourself with Windows key + G.', key: 'HKCU:\\Software\\Microsoft\\GameBar', value_name: 'ShowStartupPanel', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'hags', name: 'Hardware-Accelerated GPU Scheduling (HAGS)', desc: 'Lets the graphics card manage its own work queue instead of Windows doing it. On newer cards that usually means slightly less input lag, and it is required for NVIDIA’s DLSS 3 Frame Generation. An ordinary Windows graphics setting, safe with anti-cheat. Needs a restart.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers', value_name: 'HwSchMode', on: { value: '2', kind: 'dword' }, off: { value: '1', kind: 'dword' }, reboot: true },
  { id: 'fps-gamedvr-policy', name: 'Keep background recording off for the whole PC', desc: 'Belt and braces for the switch above: keeps background game recording off for the whole PC, so a Windows update can’t quietly turn it back on. (ON here means recording is off everywhere.)', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\GameDVR', value_name: 'AllowGameDVR', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];

const SCHEDULER: RegTweak[] = [
  { id: 'fps-sysresp', name: 'Reserve less of the CPU for background media', desc: 'Windows holds back a fifth of your processor for background audio and video work. This halves that reservation, leaving more of the CPU free for the game.', key: MMPROF, value_name: 'SystemResponsiveness', on: { value: '10', kind: 'dword' }, off: { value: '20', kind: 'dword' } },
  { id: 'fps-netthrottle', name: 'Disable network throttling for multimedia', desc: 'Whenever audio or video is playing, Windows caps how fast network traffic is allowed through. Removing that cap can smooth out lag spikes in online games, especially on a fast connection.', key: MMPROF, value_name: 'NetworkThrottlingIndex', on: { value: '4294967295', kind: 'dword' }, off: { value: '10', kind: 'dword' } },
  { id: 'fps-gametask', name: 'Put games at the front of the queue', desc: 'Windows sorts running programs into categories and gives each one a share of the processor and disk. This moves the "Games" category up the queue so games get served first. These are the same values the well-known gaming guides use, and it reverts cleanly to the Windows defaults.', key: GAMES, value_name: 'Priority', on: { value: '6', kind: 'dword' }, off: { value: '2', kind: 'dword' }, also_on: [{ key: GAMES, value_name: 'Scheduling Category', value: 'High', kind: 'string' }, { key: GAMES, value_name: 'SFIO Priority', value: 'High', kind: 'string' }], also_off: [{ key: GAMES, value_name: 'Scheduling Category', value: 'Medium', kind: 'string' }, { key: GAMES, value_name: 'SFIO Priority', value: 'Normal', kind: 'string' }] },
  { id: 'fps-prisep', name: 'Give the app you are using more CPU time', desc: 'The window you are actually looking at — your game — gets longer uninterrupted turns on the processor than everything running behind it. This is the setting most gaming guides recommend. Disable puts the Windows default back.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl', value_name: 'Win32PrioritySeparation', on: { value: '38', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
  { id: 'tw-powerthrottle', name: 'Stop Windows slowing down the game to save power', desc: 'Stops Windows slowing the game down to save power. Speeds stay steadier, which mostly shows up as fewer sudden stutters. Makes the biggest difference on laptops. Reverts to the Windows default.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Power\\PowerThrottling', value_name: 'PowerThrottlingOff', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const INPUT: RegTweak[] = [
  { id: 'fps-mouseaccel', name: 'Turn off mouse acceleration', desc: 'By default Windows moves your cursor further when you move the mouse faster, so the same physical movement doesn’t always aim the same distance. Turning it off makes mouse movement consistent every time — the first thing most shooter players change.', key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseSpeed', on: { value: '0', kind: 'string' }, off: { value: '1', kind: 'string' }, also_on: [{ key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold1', value: '0', kind: 'string' }, { key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold2', value: '0', kind: 'string' }], also_off: [{ key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold1', value: '6', kind: 'string' }, { key: 'HKCU:\\Control Panel\\Mouse', value_name: 'MouseThreshold2', value: '10', kind: 'string' }], relog: true },
  { id: 'visualfx', name: 'Visual effects: best performance', desc: 'Turns off the animations, shadows and fade effects in windows and menus. Windows looks plainer but feels snappier, and the game gets a little more to work with. Sign out and back in for the full effect.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VisualEffects', value_name: 'VisualFXSetting', on: { value: '2', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'transparency', name: 'Turn off see-through window effects', desc: 'Removes the frosted-glass blur behind the Start menu and window bars. Small job for the graphics card, but it is one it does constantly. (ON here means transparency is off.)', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'EnableTransparency', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];
// Every tweak on this panel — read by the Ctrl+K command palette.
export const CATALOG: RegTweak[] = [...PIPELINE, ...SCHEDULER, ...INPUT];


export function FpsBoost() {
  const pipeline = useRef<TweakRowsHandle>(null);
  const scheduler = useRef<TweakRowsHandle>(null);
  const input = useRef<TweakRowsHandle>(null);
  // Dual-CCD X3D (7900X3D/7950X3D/9900X3D/9950X3D): AMD's V-Cache optimizer
  // needs the Balanced plan (core parking) and Game Mode, so bulk Boost keeps
  // Balanced and bulk Revert leaves Game Mode on. Recording-off tweaks are fine.
  const caps = useCapabilities();
  const x3d = caps?.cpu_x3d === 'dual_ccd';

  // `quiet` suppresses the per-call toast when the bulk apply reports a summary.
  async function setPower(profile: 'performance' | 'balanced', quiet = false): Promise<boolean> {
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('apply_oc_profile', { profile });
    if (res?.ok) {
      if (!quiet) showNotif(`Power plan: ${profile === 'performance' ? 'High Performance' : 'Balanced'}`, '✓');
      addAudit('FPS BOOST', `power plan → ${profile}`, 'ok');
      return true;
    }
    const msg = res?.error || 'Power plan change failed';
    if (!quiet) showNotif(msg, '✕');
    addAudit('FPS BOOST', `power plan → ${profile}: ${msg}`, 'warn');
    return false;
  }

  // Bulk apply: tally every row + the power plan so the summary toast reports
  // what actually happened instead of always claiming success.
  async function applyAll(dir: 'on' | 'off') {
    let ok = 0; let failed = 0;
    for (const h of [pipeline, scheduler, input]) {
      const r = await h.current?.applyAll(dir, x3d ? { skip: ['gamemode'] } : undefined);
      if (r) { ok += r.ok; failed += r.failed; }
    }
    if (await setPower(dir === 'on' && !x3d ? 'performance' : 'balanced', true)) ok++; else failed++;
    const verb = dir === 'on' ? 'Boost' : 'Revert';
    if (failed === 0) {
      showNotif(dir === 'on' ? 'FPS boost applied — reboot to activate HAGS' : 'All FPS settings reverted to Windows defaults', '✓');
      addAudit('FPS BOOST', dir === 'on' ? 'Boost Everything applied' : 'Reverted all to defaults', 'ok');
    } else if (ok === 0) {
      showNotif(`${verb} failed — no settings changed (admin rights may be required)`, '✕');
      addAudit('FPS BOOST', `${verb} all: all ${failed} change(s) failed`, 'danger');
    } else {
      showNotif(`${verb} partly applied — ${ok} succeeded, ${failed} failed`, '⚠');
      addAudit('FPS BOOST', `${verb} all: ${ok} succeeded, ${failed} failed`, 'warn');
    }
  }

  return (
    <>
      <div className="page-header">
        <div className="page-title">Game FPS Boost</div>
        <div className="page-sub">Every safe frame-rate setting in one place. Apply them all at once, or put everything back.</div>
        <div className="page-actions">
          <button type="button" className="btn btn-ghost" onClick={() => void applyAll('off')} title="Put every setting on this page back exactly as Windows had it, and switch to Balanced">
            <RotateCcw aria-hidden strokeWidth={1.75} /> Revert all
          </button>
          <button type="button" className="btn btn-primary" onClick={() => void applyAll('on')} title={x3d ? 'Flip every switch to its faster setting and keep the Balanced plan (dual-CCD X3D)' : 'Flip every switch to its faster setting and use the High Performance power plan'}>
            <Zap aria-hidden strokeWidth={1.75} /> Boost everything
          </button>
        </div>
      </div>

      <div className="alert alert-info">
        <span className="alert-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
        <div>
          <b>Safe with anti-cheat.</b> Ordinary Windows and graphics-driver settings only — nothing touches Secure Boot, TPM, memory
          integrity or system drivers. Settings that change how a game itself behaves (like Fullscreen Optimizations) say so.
        </div>
      </div>

      {x3d && (
        <div className="alert alert-warn">
          <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            <b>Dual-CCD X3D processor.</b> AMD’s V-Cache optimizer needs the Balanced plan and Game Mode to keep games on the
            V-Cache CCD, so <b>Boost everything</b> keeps Balanced here and <b>Revert all</b> leaves Game Mode on. Turning off
            background recording is fine. See <b>AMD Optimizer</b> for the full check.
          </div>
        </div>
      )}

      <ProofRun lever="fps-boost" label="FPS Boost" />

      <div className="card mb8">
        <div className="card-title"><Monitor aria-hidden strokeWidth={1.75} />Game recording and fullscreen<span className="meta">{PIPELINE.length} settings</span></div>
        <TweakRows ref={pipeline} tweaks={PIPELINE} auditTag="FPS BOOST" />
      </div>

      <div className="card mb8">
        <div className="card-title"><Cpu aria-hidden strokeWidth={1.75} />Processor and network priority<span className="meta">{SCHEDULER.length} settings</span></div>
        <TweakRows ref={scheduler} tweaks={SCHEDULER} auditTag="FPS BOOST" />
      </div>

      <div className="card mb8">
        <div className="card-title"><MousePointer2 aria-hidden strokeWidth={1.75} />Input and visuals<span className="meta">{INPUT.length} settings</span></div>
        <TweakRows ref={input} tweaks={INPUT} auditTag="FPS BOOST" />
      </div>

      <div className="card">
        <div className="card-title"><Zap aria-hidden strokeWidth={1.75} />Power plan</div>
        <div className="sec-item">
          <span className="sec-icon"><Gauge size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">High Performance power plan</div>
            <div className="sec-desc">
              Stops the processor idling down between frames, so it is always ready for the next one. Balanced puts the normal Windows setting back.
              {x3d && <b> Not recommended on your dual-CCD X3D CPU: it stops the V-Cache optimizer parking the frequency CCD.</b>}
            </div>
          </div>
          <div className="flex-gap8">
            <button type="button" className="btn btn-ghost" onClick={() => void setPower('performance')}>High Performance</button>
            <button type="button" className="btn btn-quiet" onClick={() => void setPower('balanced')}>Balanced</button>
          </div>
        </div>
      </div>
    </>
  );
}
