// Troubleshooter (v3). System repair (SFC/DISM/CHKDSK), network & Windows Update
// resets, driver health scan, built-in Windows troubleshooter packs, and an
// anti-cheat compatibility check. One repair at a time; long jobs dump tail
// output into the console box. Same backend commands as v2 — all Microsoft tools.
import { useEffect, useState } from 'react';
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

const REPAIRS: { id: string; label: string; desc: string; mins: string; confirm?: string }[] = [
  { id: 'sfc', label: '🔧 SFC /scannow', desc: 'Checks every core Windows file against a known-good copy and repairs any that have been damaged or replaced. The first thing to try when Windows is misbehaving.', mins: '5–20 min', confirm: 'This checks and repairs all of Windows\' core files. It is safe to run, but it takes 5-20 minutes and you should not interrupt it once it starts.' },
  { id: 'dism_check', label: '🩺 DISM CheckHealth', desc: 'A quick look at whether Windows has already flagged its own files as damaged. Changes nothing.', mins: 'seconds' },
  { id: 'dism_scan', label: '🔍 DISM ScanHealth', desc: 'A thorough check of Windows\' own store of system files. Reports what it finds but repairs nothing.', mins: '2–10 min' },
  { id: 'dism_restore', label: '🛠 DISM RestoreHealth', desc: 'Downloads fresh, clean copies of damaged Windows files from Microsoft and puts them back. If the repair above could not fix something, run this first, then run it again.', mins: '10–30 min', confirm: 'This downloads clean copies of Windows files from Microsoft to repair the damaged ones. Safe to run, but it can take 10-30 minutes and needs an internet connection.' },
  { id: 'chkdsk', label: '💽 CHKDSK C: /scan', desc: 'Checks your C: drive for errors. Safe to run while you carry on working - it does not lock the drive or need a restart.', mins: '2–15 min' },
  { id: 'net_reset', label: '🌐 Network Stack Reset', desc: 'Rebuilds all of Windows\' networking settings from scratch. The usual fix when you have no internet after a VPN or proxy has messed things up.', mins: 'seconds', confirm: 'This rebuilds your networking settings. Your connection will drop for a moment, and you should restart afterwards to finish the job. VPN or proxy software may need setting up again.' },
  { id: 'wu_reset', label: '🔄 Windows Update Reset', desc: 'Clears out Windows Update\'s downloaded files and restarts it. Fixes updates that are stuck, failing or repeatedly downloading.', mins: '~1 min', confirm: 'This clears out Windows Update and restarts it. Any updates that were part-way downloaded will start downloading again.' },
];

const PACKS: { id: string; label: string }[] = [
  { id: 'internet', label: '🌐 Internet Connections' },
  { id: 'adapter', label: '📡 Network Adapter / Wi-Fi' },
  { id: 'bluetooth', label: '🔵 Bluetooth' },
  { id: 'audio', label: '🔊 Audio Playback' },
  { id: 'recording', label: '🎙 Audio Recording' },
  { id: 'update', label: '🔄 Windows Update' },
  { id: 'printer', label: '🖨 Printer' },
  { id: 'power', label: '🔋 Power' },
  { id: 'search', label: '🔎 Search & Indexing' },
  { id: 'device', label: '🔌 Hardware & Devices' },
  { id: 'keyboard', label: '⌨ Keyboard' },
];

const stripIcon = (label: string) => label.replace(/^\S+\s/, '');

// Repair job state lives at module level so it survives navigating away: an
// SFC/DISM run can take 30 minutes, and the backend has no lock of its own.
const repairJob = createStore<{ running: boolean; status: string; console: string | null }>({ running: false, status: '', console: null });

export function Troubleshooter() {
  const { running: repairRunning, status: repairStatus, console: consoleText } = useStore(repairJob);
  const [driverBtnBusy, setDriverBtnBusy] = useState(false);
  const [driverResult, setDriverResult] = useState<DriverScan | null>(null);
  const [acResult, setAcResult] = useState<AcCheck | null>(null);

  async function runRepair(id: string) {
    const r = REPAIRS.find((x) => x.id === id);
    // Read the store, not the render snapshot: a confirm dialog may have been
    // open while another repair started.
    if (!r) return;
    if (repairJob.get().running) { showNotif('A repair is already running', '⏳'); return; }
    repairJob.set({
      running: true,
      status: `Running ${stripIcon(r.label)} — expected ${r.mins}. Leave this running; output appears when it finishes.`,
      console: `> ${r.label}\nworking…`,
    });
    addAudit('TROUBLESHOOT', `${r.label} started`, 'info');
    const res = await invoke<RepairResult>('ts_repair', { target: id });
    repairJob.set({
      running: false,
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
    if (r.confirm) showConfirm(`Run ${stripIcon(r.label)}?`, r.confirm, () => void runRepair(id));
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
        <div className="page-sub">Fix a misbehaving PC. Everything here runs Microsoft's own repair tools for you - nothing third-party, nothing to pay for.</div>
      </div>

      <div className="card mb8">
        <div className="card-title">Repair Windows Files &amp; Your Drive</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          The classic repair chain for a corrupted Windows: <b>DISM CheckHealth → ScanHealth → RestoreHealth</b>, then
          <b> SFC /scannow</b>, then <b>CHKDSK</b> for the disk itself. One repair runs at a time; output appears in the console below.
          Repairs need GridLock running <b>as Administrator</b>.
        </div>
        <div className="btn-row" style={{ flexWrap: 'wrap' }}>
          {REPAIRS.map((r) => (
            <button key={r.id} className="btn btn-ghost" disabled={repairRunning} title={`${r.desc} (${r.mins})`} style={{ fontSize: 11 }} onClick={() => repairClicked(r.id)}>{r.label}</button>
          ))}
        </div>
        <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 6 }} role="status" aria-live="polite">{repairStatus}</div>
        {consoleText !== null && (
          <pre style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: 10, fontFamily: 'var(--mono)', fontSize: 11, color: 'var(--text2)', maxHeight: 260, overflow: 'auto', whiteSpace: 'pre-wrap', marginTop: 10 }}>{consoleText}</pre>
        )}
      </div>

      <div className="card mb8">
        <div className="card-title">Driver Problems</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          Re-enumerates the device tree (<span style={{ fontFamily: 'var(--mono)' }}>pnputil /scan-devices</span>) and lists every
          device the Plug-and-Play manager reports as broken — missing drivers, code-43 GPUs, ghost devices. Driver <i>installs</i> stay
          with Windows Update / the vendor's signed installer; GridLock won't fetch third-party driver packs.
        </div>
        <div className="btn-row">
          <button className="btn btn-primary" disabled={driverBtnBusy} onClick={() => void driverScan()}>🔍 Scan Drivers &amp; Devices</button>
        </div>
        <div style={{ marginTop: 10, fontSize: 12, color: 'var(--text2)' }}>
          {driverBtnBusy ? 'Re-enumerating devices and checking PnP status…'
            : !driverResult ? null
            : !driverResult.ok ? <span style={{ color: 'var(--orange)' }}>{driverResult.error ?? 'Scan failed.'}</span>
            : (driverResult.problem_devices?.length ?? 0) === 0 ? <span style={{ color: 'var(--green)' }}>✓ Device tree rescanned — no devices report driver problems.</span>
            : (
              <>
                <div style={{ color: 'var(--orange)', marginBottom: 6 }}>{driverResult.problem_devices!.length} device(s) reporting problems:</div>
                {driverResult.problem_devices!.map((d, i) => (
                  <div className="audit-row audit-warn" key={i}>
                    <span className="audit-action">{d.class}</span>
                    <span className="audit-detail">{d.name} — {d.status}</span>
                  </div>
                ))}
                <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 6 }}>Fix path: Device Manager → right-click → Update driver, or reinstall the vendor's signed driver package.</div>
              </>
            )}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Windows' Built-in Fix-it Wizards</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          Launches Microsoft's own diagnostic packs (Wi-Fi, Bluetooth, audio, printer…). On newer Windows 11 builds where the classic
          wizards are retired, the matching Settings page opens instead.
        </div>
        <div className="btn-row" style={{ flexWrap: 'wrap' }}>
          {PACKS.map((p) => (
            <button key={p.id} className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void launchPack(p.id)}>{p.label}</button>
          ))}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">🎮 Anti-Cheat On This PC</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          GridLock is safe to run alongside anti-cheat software (<b>Riot Vanguard, Ricochet, Easy Anti-Cheat, BattlEye, FACEIT</b>).
          It installs <b>no driver of its own</b>, never <b>reaches into another program's memory</b>, and only uses the official
          Windows interfaces any normal app is allowed to use — plus the same graphics-driver interface MSI Afterburner uses, and
          Microsoft's own repair tools. It never touches a running game.
          One thing to know: if you turn <b>Policy Guard</b> up to Enforce, it blocks unsigned programs across the whole PC, which
          will also block unsigned game mods. Anti-cheat software itself is signed, so it carries on working normally.
        </div>
        <div className="btn-row">
          <button className="btn btn-ghost" onClick={() => void acCheck()}>🔍 Detect Installed Anti-Cheats</button>
        </div>
        <div style={{ marginTop: 10, fontSize: 12, color: 'var(--text2)' }}>
          {!acResult ? 'Probing anti-cheat services, drivers and processes…'
            : !acResult.ok ? <span style={{ color: 'var(--orange)' }}>{acResult.error ?? 'Check failed.'}</span>
            : (acResult.anticheats?.length ?? 0) === 0
              ? (acResult.probe_failed
                ? <span style={{ color: 'var(--red)' }}>⚠ The check could not finish, so GridLock is assuming the worst and has switched off the riskiest tweaks. Restart GridLock as administrator and try again; if it keeps happening, a security tool is probably blocking it from looking.</span>
                : <span style={{ color: 'var(--text3)' }}>No anti-cheat software found on this PC.</span>)
            : (
              <>
                {acResult.blocked && (
                  <div style={{ fontSize: 11, color: 'var(--accent)', marginBottom: 8 }}>
                    🔒 Anti-cheat software is on this PC, so GridLock has automatically switched off the handful of tweaks
                    that could get you banned. Everything else above still works as normal.
                  </div>
                )}
                {acResult.anticheats!.map((a, i) => (
                  <div className="sec-item" style={{ padding: '6px 0' }} key={i}>
                    <div className="sec-text">
                      <div className="sec-name">{a.name}{a.kernel ? ' · kernel-level' : ''}</div>
                      <div className="sec-desc">{a.vendor} — {a.games}</div>
                      <div className="sec-desc" style={{ fontFamily: 'var(--mono)', fontSize: 10, color: 'var(--text3)' }}>{a.via.join('  ·  ')}</div>
                    </div>
                    <span className={`sec-badge ${a.running ? 'badge-warn' : 'badge-ok'}`}>{a.running ? 'ACTIVE' : 'INSTALLED'}</span>
                  </div>
                ))}
                <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 6 }}>
                  All detected anti-cheats are <b>compatible</b> with GridLock — it loads no kernel driver and never touches a game process.
                </div>
              </>
            )}
        </div>
      </div>
    </>
  );
}
