// Troubleshooter (v3). System repair (SFC/DISM/CHKDSK), network & Windows Update
// resets, driver health scan, built-in Windows troubleshooter packs, and an
// anti-cheat compatibility check. One repair at a time; long jobs dump tail
// output into the console box. Same backend commands as v2 — all Microsoft tools.
import { useEffect, useState } from 'react';
import {
  BatteryMedium, Bluetooth, CircleCheck, FileSearch, Globe, HardDrive, Keyboard, Mic, Plug, Printer, RefreshCw, Search, ShieldCheck,
  Stethoscope, TriangleAlert, Volume2, Wifi, Wrench, type LucideIcon,
} from 'lucide-react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { createStore, useStore } from '../ui/jobs';

interface RepairResult { ok: boolean; label?: string; output?: string; error?: string }
interface DriverScan { ok: boolean; error?: string; problem_devices?: { status: string; class: string; name: string }[] }
interface PackLaunch { ok: boolean; via?: string; msg?: string; error?: string }
interface AcHit { name: string; vendor: string; games: string; kernel: boolean; installed: boolean; running: boolean; via: string[] }
interface AcCheck { ok: boolean; error?: string; blocked?: boolean; probe_failed?: boolean; anticheats?: AcHit[] }

const REPAIR_ICONS: Record<string, LucideIcon> = {
  sfc: Wrench, dism_check: FileSearch, dism_scan: FileSearch, dism_restore: Wrench, chkdsk: HardDrive, net_reset: Wifi, wu_reset: RefreshCw,
};

const REPAIRS: { id: string; label: string; desc: string; mins: string; confirm?: string }[] = [
  { id: 'sfc', label: 'SFC /scannow', desc: 'Checks every core Windows file against a known-good copy and repairs any that have been damaged or replaced. The first thing to try when Windows is misbehaving.', mins: '5–20 min', confirm: 'This checks and repairs all of Windows\' core files. It is safe to run, but it takes 5-20 minutes and you should not interrupt it once it starts.' },
  { id: 'dism_check', label: 'DISM CheckHealth', desc: 'A quick look at whether Windows has already flagged its own files as damaged. Changes nothing.', mins: 'seconds' },
  { id: 'dism_scan', label: 'DISM ScanHealth', desc: 'A thorough check of Windows\' own store of system files. Reports what it finds but repairs nothing.', mins: '2–10 min' },
  { id: 'dism_restore', label: 'DISM RestoreHealth', desc: 'Downloads fresh, clean copies of damaged Windows files from Microsoft and puts them back. If the repair above could not fix something, run this first, then run it again.', mins: '10–30 min', confirm: 'This downloads clean copies of Windows files from Microsoft to repair the damaged ones. Safe to run, but it can take 10-30 minutes and needs an internet connection.' },
  { id: 'chkdsk', label: 'CHKDSK C: /scan', desc: 'Checks your C: drive for errors. Safe to run while you carry on working - it does not lock the drive or need a restart.', mins: '2–15 min' },
  { id: 'net_reset', label: 'Network stack reset', desc: 'Rebuilds all of Windows\' networking settings from scratch. The usual fix when you have no internet after a VPN or proxy has messed things up.', mins: 'seconds', confirm: 'This rebuilds your networking settings. Your connection will drop for a moment, and you should restart afterwards to finish the job. VPN or proxy software may need setting up again.' },
  { id: 'wu_reset', label: 'Windows Update reset', desc: 'Clears out Windows Update\'s downloaded files and restarts it. Fixes updates that are stuck, failing or repeatedly downloading.', mins: '~1 min', confirm: 'This clears out Windows Update and restarts it. Any updates that were part-way downloaded will start downloading again.' },
];

const PACKS: { id: string; label: string; icon: LucideIcon }[] = [
  { id: 'internet', label: 'Internet connections', icon: Globe },
  { id: 'adapter', label: 'Network adapter and Wi-Fi', icon: Wifi },
  { id: 'bluetooth', label: 'Bluetooth', icon: Bluetooth },
  { id: 'audio', label: 'Audio playback', icon: Volume2 },
  { id: 'recording', label: 'Audio recording', icon: Mic },
  { id: 'update', label: 'Windows Update', icon: RefreshCw },
  { id: 'printer', label: 'Printer', icon: Printer },
  { id: 'power', label: 'Power', icon: BatteryMedium },
  { id: 'search', label: 'Search and indexing', icon: Search },
  { id: 'device', label: 'Hardware and devices', icon: Plug },
  { id: 'keyboard', label: 'Keyboard', icon: Keyboard },
];

// Repair job state lives at module level so it survives navigating away: an
// SFC/DISM run can take 30 minutes, and the backend has no lock of its own.
const repairJob = createStore<{ running: boolean; id: string | null; status: string; console: string | null }>({ running: false, id: null, status: '', console: null });

export function Troubleshooter() {
  const { running: repairRunning, id: repairId, status: repairStatus, console: consoleText } = useStore(repairJob);
  const [driverBtnBusy, setDriverBtnBusy] = useState(false);
  const [driverResult, setDriverResult] = useState<DriverScan | null>(null);
  const [acResult, setAcResult] = useState<AcCheck | null>(null);

  async function runRepair(id: string) {
    const r = REPAIRS.find((x) => x.id === id);
    // Read the store, not the render snapshot: a confirm dialog may have been
    // open while another repair started.
    if (!r) return;
    if (repairJob.get().running) { showNotif('A repair is already running', '⚠'); return; }
    repairJob.set({
      running: true,
      id,
      status: `Running ${r.label} — expected ${r.mins}. Leave this running; output appears when it finishes.`,
      console: `> ${r.label}\nworking…`,
    });
    addAudit('TROUBLESHOOT', `${r.label} started`, 'info');
    const res = await invoke<RepairResult>('ts_repair', { target: id });
    repairJob.set({
      running: false,
      id: null,
      status: '',
      console: `> ${res?.label ?? r.label}\n${res?.output || ''}${res?.error ? `\n[stderr] ${res.error}` : ''}`.trim(),
    });
    if (res?.ok) {
      showNotif(`${res.label ?? r.label}: finished`, '✓');
      addAudit('TROUBLESHOOT', `${res.label ?? r.label} finished`, 'ok');
    } else {
      showNotif(res?.error || 'Repair failed', '✕');
      addAudit('TROUBLESHOOT', `${r.label}: ${res?.error ?? 'failed'}`, 'warn');
    }
  }

  const repairClicked = (id: string) => {
    const r = REPAIRS.find((x) => x.id === id);
    if (!r) return;
    if (r.confirm) showConfirm(`Run ${r.label}?`, r.confirm, () => void runRepair(id));
    else void runRepair(id);
  };

  async function driverScan() {
    setDriverBtnBusy(true);
    setDriverResult(null);
    const res = await invoke<DriverScan>('ts_driver_scan');
    setDriverBtnBusy(false);
    setDriverResult(res ?? { ok: false, error: 'Scan failed.' });
    if (res?.ok) {
      const n = res.problem_devices?.length ?? 0;
      addAudit('TROUBLESHOOT', n ? `Driver scan: ${n} problem device(s)` : 'Driver scan: all devices healthy', n ? 'warn' : 'ok');
    }
  }

  async function launchPack(id: string) {
    const res = await invoke<PackLaunch>('ts_launch_pack', { id });
    if (res?.ok) {
      showNotif(res.msg ?? 'Troubleshooter launched', '✓');
      addAudit('TROUBLESHOOT', res.msg ?? `pack ${id} launched`, 'ok');
    } else {
      showNotif(res?.error || 'Could not launch troubleshooter', '✕');
    }
  }

  async function acCheck() {
    setAcResult(null);
    const res = await invoke<AcCheck>('ts_anticheat_check');
    setAcResult(res ?? { ok: false, error: 'Check failed.' });
  }

  useEffect(() => { void acCheck(); }, []);

  return (
    <>
      <div className="page-header">
        <div className="page-title">Troubleshooter</div>
        <div className="page-sub">Fix a misbehaving PC with Microsoft's own repair tools — nothing third-party.</div>
      </div>

      <div className="card mb8">
        <div className="card-title"><Wrench aria-hidden strokeWidth={1.75} />Repair Windows files and drive<span className="meta">needs administrator</span></div>
        <div className="opt-card-sub">
          Classic order for a corrupted Windows: DISM CheckHealth, ScanHealth, RestoreHealth, then SFC /scannow, then CHKDSK. One repair runs at a time.
        </div>
        {REPAIRS.map((r) => (
          <div className="sec-item" key={r.id}>
            <span className="sec-icon">{(() => { const Icon = REPAIR_ICONS[r.id] ?? Wrench; return <Icon size={16} strokeWidth={1.75} aria-hidden />; })()}</span>
            <div className="sec-text">
              <div className="sec-name">{r.label}</div>
              <div className="sec-desc">{r.desc}</div>
            </div>
            {repairRunning && repairId === r.id
              ? <span className="sec-badge badge-blue">running</span>
              : <span className="num opt-mins">{r.mins}</span>}
            <button type="button" className="btn btn-ghost" disabled={repairRunning} onClick={() => repairClicked(r.id)} aria-label={`Run ${r.label}`}>Run</button>
          </div>
        ))}
        {(repairStatus || consoleText !== null) && (
          <div className="opt-console">
            <div className="opt-status" role="status" aria-live="polite">{repairStatus}</div>
            {consoleText !== null && <pre className="terminal">{consoleText}</pre>}
          </div>
        )}
      </div>

      <div className="card mb8">
        <div className="card-title">
          <Plug aria-hidden strokeWidth={1.75} />
          Driver problems
          <button type="button" className="btn btn-ghost" disabled={driverBtnBusy} onClick={() => void driverScan()}>
            <Search aria-hidden strokeWidth={1.75} /> {driverBtnBusy ? 'Scanning…' : 'Scan devices'}
          </button>
        </div>
        <div className="opt-card-sub">
          Re-enumerates the device tree (<code>pnputil /scan-devices</code>) and lists every device Plug and Play reports as broken — missing
          drivers, code-43 GPUs, ghost devices. Driver installs stay with Windows Update or the vendor's signed installer.
        </div>
        {driverBtnBusy ? <div className="opt-note" role="status">Re-enumerating devices and checking PnP status…</div>
          : !driverResult ? null
          : !driverResult.ok ? <div className="opt-note opt-warn">{driverResult.error ?? 'Scan failed.'}</div>
          : (driverResult.problem_devices?.length ?? 0) === 0
            ? <div className="opt-note opt-ok"><CircleCheck size={14} strokeWidth={1.75} aria-hidden /> Device tree rescanned — no devices report driver problems.</div>
          : (
            <>
              {driverResult.problem_devices!.map((d, i) => (
                <div className="sec-item" key={i}>
                  <span className="sec-icon"><Plug size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div className="sec-text">
                    <div className="sec-name">{d.name}</div>
                    <div className="sec-desc">{d.class}</div>
                  </div>
                  <span className="sec-badge badge-warn">{d.status}</span>
                </div>
              ))}
              <div className="opt-note">
                {driverResult.problem_devices!.length} device(s) reporting problems. Fix: Device Manager, right-click, Update driver — or reinstall the vendor's signed driver package.
              </div>
            </>
          )}
      </div>

      <div className="card mb8">
        <div className="card-title"><Stethoscope aria-hidden strokeWidth={1.75} />Windows troubleshooters</div>
        <div className="opt-card-sub">
          Launches Microsoft's own diagnostic packs. On newer Windows 11 builds where the classic wizards are retired, the matching Settings page opens instead.
        </div>
        <div className="opt-packs">
          {PACKS.map((p) => (
            <button key={p.id} type="button" className="btn btn-ghost" onClick={() => void launchPack(p.id)}>
              <p.icon aria-hidden strokeWidth={1.75} /> {p.label}
            </button>
          ))}
        </div>
      </div>

      <div className="card">
        <div className="card-title">
          <ShieldCheck aria-hidden strokeWidth={1.75} />
          Anti-cheat on this PC
          <button type="button" className="btn btn-quiet" onClick={() => void acCheck()}>
            <RefreshCw aria-hidden strokeWidth={1.75} /> Detect again
          </button>
        </div>
        <div className="alert alert-info opt-inset-alert">
          <span className="alert-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            GridLock is safe alongside Vanguard, Ricochet, Easy Anti-Cheat, BattlEye and FACEIT: no driver of its own, no reading other
            programs' memory, only official Windows interfaces (plus the graphics-driver interface MSI Afterburner uses). One caveat:
            <b> Policy Guard</b> on Enforce blocks unsigned programs PC-wide, including unsigned game mods; anti-cheats are signed and unaffected.
          </div>
        </div>
        {!acResult ? <div className="opt-note" role="status">Probing anti-cheat services, drivers and processes…</div>
          : !acResult.ok ? <div className="opt-note opt-warn">{acResult.error ?? 'Check failed.'}</div>
          : (acResult.anticheats?.length ?? 0) === 0
            ? (acResult.probe_failed
              ? (
                <div className="alert alert-danger opt-inset-alert">
                  <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div>The check could not finish, so GridLock is assuming the worst and has switched off the riskiest tweaks. Restart GridLock as administrator and try again; if it keeps happening, a security tool is probably blocking it from looking.</div>
                </div>
              )
              : <div className="opt-note">No anti-cheat software found on this PC.</div>)
          : (
            <>
              {acResult.blocked && (
                <div className="opt-note">
                  Anti-cheat software is on this PC, so GridLock has automatically switched off the handful of tweaks that could get you banned. Everything else still works as normal.
                </div>
              )}
              {acResult.anticheats!.map((a, i) => (
                <div className="sec-item" key={i}>
                  <span className="sec-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div className="sec-text">
                    <div className="sec-name">{a.name}{a.kernel && <span className="sec-badge badge-neutral">kernel-level</span>}</div>
                    <div className="sec-desc">{a.vendor} — {a.games}</div>
                    <div className="sec-desc opt-via">{a.via.join('  ·  ')}</div>
                  </div>
                  <span className={`sec-badge ${a.running ? 'badge-warn' : 'badge-ok'}`}>{a.running ? 'active' : 'installed'}</span>
                </div>
              ))}
              <div className="opt-note">All detected anti-cheats are compatible with GridLock — it loads no kernel driver and never touches a game process.</div>
            </>
          )}
      </div>
    </>
  );
}
