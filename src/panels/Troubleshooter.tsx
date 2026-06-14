// Troubleshooter (v3). System repair (SFC/DISM/CHKDSK), network & Windows Update
// resets, driver health scan, built-in Windows troubleshooter packs, and an
// anti-cheat compatibility check. One repair at a time; long jobs dump tail
// output into the console box. Same backend commands as v2 — all Microsoft tools.
import { useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';

interface RepairResult { ok: boolean; label?: string; output?: string; error?: string }
interface DriverScan { ok: boolean; error?: string; problem_devices?: { status: string; class: string; name: string }[] }
interface PackLaunch { ok: boolean; via?: string; msg?: string; error?: string }
interface AcCheck { ok: boolean; error?: string; anticheats?: { name: string; service: string; status: string }[] }

const REPAIRS: { id: string; label: string; desc: string; mins: string; confirm?: string }[] = [
  { id: 'sfc', label: '🔧 SFC /scannow', desc: 'Verifies and repairs every protected system file from the component store.', mins: '5–20 min', confirm: 'SFC scans and repairs all protected Windows system files. It is safe, but takes 5–20 minutes and should not be interrupted.' },
  { id: 'dism_check', label: '🩺 DISM CheckHealth', desc: 'Fast check whether the component store is flagged as corrupted.', mins: 'seconds' },
  { id: 'dism_scan', label: '🔍 DISM ScanHealth', desc: 'Deep scan of the component store for corruption (no changes made).', mins: '2–10 min' },
  { id: 'dism_restore', label: '🛠 DISM RestoreHealth', desc: 'Repairs the component store from Windows Update — run before SFC if SFC fails.', mins: '10–30 min', confirm: 'DISM RestoreHealth downloads clean files from Windows Update to repair the component store. Safe, but can take 10–30 minutes.' },
  { id: 'chkdsk', label: '💽 CHKDSK C: /scan', desc: 'Online NTFS scan of C: — finds disk errors without locking the volume.', mins: '2–15 min' },
  { id: 'net_reset', label: '🌐 Network Stack Reset', desc: 'Flush DNS + winsock reset + IP stack reset. Fixes "no internet" after VPN/proxy issues.', mins: 'seconds', confirm: 'Resets DNS cache, Winsock catalog and the IP stack. Active connections drop for a moment and a reboot completes the reset. VPN/proxy software may need reconfiguring.' },
  { id: 'wu_reset', label: '🔄 Windows Update Reset', desc: 'Restarts update services and clears the SoftwareDistribution download cache.', mins: '~1 min', confirm: 'Stops Windows Update services, renames the SoftwareDistribution cache and restarts the services. Pending downloads will re-download.' },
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

export function Troubleshooter() {
  const [repairRunning, setRepairRunning] = useState(false);
  const [repairStatus, setRepairStatus] = useState('');
  const [consoleText, setConsoleText] = useState<string | null>(null);
  const [driverBtnBusy, setDriverBtnBusy] = useState(false);
  const [driverResult, setDriverResult] = useState<DriverScan | null>(null);
  const [acResult, setAcResult] = useState<AcCheck | null>(null);

  async function runRepair(id: string) {
    const r = REPAIRS.find((x) => x.id === id);
    if (!r || repairRunning) return;
    setRepairRunning(true);
    setRepairStatus(`Running ${stripIcon(r.label)} — expected ${r.mins}. Leave this running; output appears when it finishes.`);
    setConsoleText(`> ${r.label}\nworking…`);
    addAudit('TROUBLESHOOT', `${r.label} started`, 'info');
    const res = await invoke<RepairResult>('ts_repair', { target: id });
    setRepairRunning(false);
    setRepairStatus('');
    setConsoleText(`> ${res?.label ?? r.label}\n${res?.output || ''}${res?.error ? `\n[stderr] ${res.error}` : ''}`.trim());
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
        <div className="page-sub">System repair, driver health, Windows troubleshooters — all built-in Microsoft tools, fully free</div>
      </div>

      <div className="card mb8">
        <div className="card-title">System File &amp; Disk Repair</div>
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
        <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 6 }}>{repairStatus}</div>
        {consoleText !== null && (
          <pre style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: 10, fontFamily: 'var(--mono)', fontSize: 11, color: 'var(--text2)', maxHeight: 260, overflow: 'auto', whiteSpace: 'pre-wrap', marginTop: 10 }}>{consoleText}</pre>
        )}
      </div>

      <div className="card mb8">
        <div className="card-title">Driver Health</div>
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
        <div className="card-title">Windows Troubleshooters</div>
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
        <div className="card-title">🎮 Anti-Cheat Compatibility</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          GridLock is safe alongside kernel-level anti-cheats (<b>Riot Vanguard, FACEIT, Ricochet, Easy Anti-Cheat, BattlEye</b>): it
          loads <b>no kernel driver</b>, performs <b>no process injection or memory hooks</b>, and only uses documented Windows
          interfaces — registry, WFP network filters, nvidia-smi/NVAPI (the same driver API MSI Afterburner uses), and Microsoft's own
          repair tools. Nothing here touches game processes. One caveat: <b>Policy Guard in Enforce mode</b> blocks unsigned executables
          system-wide, which can block unsigned game mods/injectors — anti-cheat services themselves are signed and unaffected.
        </div>
        <div className="btn-row">
          <button className="btn btn-ghost" onClick={() => void acCheck()}>🔍 Detect Installed Anti-Cheats</button>
        </div>
        <div style={{ marginTop: 10, fontSize: 12, color: 'var(--text2)' }}>
          {!acResult ? 'Probing anti-cheat services…'
            : !acResult.ok ? <span style={{ color: 'var(--orange)' }}>{acResult.error ?? 'Check failed.'}</span>
            : (acResult.anticheats?.length ?? 0) === 0 ? <span style={{ color: 'var(--text3)' }}>No kernel anti-cheat services detected on this machine.</span>
            : acResult.anticheats!.map((a, i) => (
              <div className="sec-item" style={{ padding: '6px 0' }} key={i}>
                <div className="sec-text"><div className="sec-name">{a.name}</div><div className="sec-desc">service {a.service} — {a.status}</div></div>
                <span className="sec-badge badge-ok">COMPATIBLE</span>
              </div>
            ))}
        </div>
      </div>
    </>
  );
}
