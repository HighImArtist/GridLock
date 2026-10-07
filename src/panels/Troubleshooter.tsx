// Troubleshooter (v4). Five tabs:
//   Diagnose  — one-click read-only health report with a safe fix per finding
//   Repair    — Microsoft repair tools (SFC/DISM/CHKDSK) and quick fixes
//   Drivers   — problem devices, driver updates from Windows Update, inventory
//   Windows troubleshooters — Microsoft's own diagnostic packs
//   Anti-cheat — compatibility check
// Long jobs (repairs, driver installs, the health check) keep their state at
// module level (ui/jobs.ts) so they survive navigating away.
import { useEffect, useState } from 'react';
import {
  BatteryMedium, Bluetooth, Globe, Keyboard, LifeBuoy, Mic, Plug, Printer, RefreshCw, Search, ShieldCheck,
  Stethoscope, TriangleAlert, Volume2, Wifi, Wrench, type LucideIcon,
} from 'lucide-react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { createStore, useStore } from '../ui/jobs';
import { Seg } from '../components/Controls';
import { REPAIRS, repairJob, requestRepair, type Repair } from './troubleshoot/repairs';
import { Diagnose } from './troubleshoot/Diagnose';
import { Drivers } from './troubleshoot/Drivers';
import '../styles/panels-troubleshoot.css';

interface PackLaunch { ok: boolean; via?: string; msg?: string; error?: string }
interface AcHit { name: string; vendor: string; games: string; kernel: boolean; installed: boolean; running: boolean; via: string[] }
interface AcCheck { ok: boolean; error?: string; blocked?: boolean; probe_failed?: boolean; anticheats?: AcHit[] }

type Tab = 'diagnose' | 'repair' | 'drivers' | 'packs' | 'anticheat';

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

// Remember the open tab across navigation (same lifetime as the job stores).
const tabStore = createStore<Tab>('diagnose');

function RepairRows({ rows }: { rows: Repair[] }) {
  const { running, id } = useStore(repairJob);
  return (
    <>
      {rows.map((r) => (
        <div className="sec-item" key={r.id}>
          <span className="sec-icon"><r.icon size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">{r.label}{r.admin && <span className="sec-badge badge-neutral">admin</span>}</div>
            <div className="sec-desc">{r.desc}</div>
          </div>
          {running && id === r.id
            ? <span className="sec-badge badge-blue">running</span>
            : <span className="num opt-mins">{r.mins}</span>}
          <button type="button" className="btn btn-ghost" disabled={running} onClick={() => requestRepair(r.id)} aria-label={`Run ${r.label}`}>Run</button>
        </div>
      ))}
    </>
  );
}

function RepairTab() {
  const { status, console: consoleText } = useStore(repairJob);
  return (
    <>
      {(status || consoleText !== null) && (
        <div className="card mb8">
          <div className="card-title"><Wrench aria-hidden strokeWidth={1.75} />Output</div>
          <div className="opt-console">
            <div className="opt-status" role="status" aria-live="polite">{status}</div>
            {consoleText !== null && <pre className="terminal">{consoleText}</pre>}
          </div>
        </div>
      )}
      <div className="card mb8">
        <div className="card-title"><Wrench aria-hidden strokeWidth={1.75} />Repair Windows files and drive</div>
        <div className="opt-card-sub">
          Classic order for a corrupted Windows: DISM CheckHealth, ScanHealth, RestoreHealth, then SFC /scannow, then CHKDSK. One repair runs at a time.
        </div>
        <RepairRows rows={REPAIRS.filter((r) => r.group === 'windows')} />
      </div>
      <div className="card">
        <div className="card-title"><LifeBuoy aria-hidden strokeWidth={1.75} />Quick fixes</div>
        <div className="opt-card-sub">Targeted fixes for common annoyances. Each uses Windows' own tools and touches only what its description says.</div>
        <RepairRows rows={REPAIRS.filter((r) => r.group === 'fixes')} />
      </div>
    </>
  );
}

function PacksTab() {
  async function launchPack(id: string) {
    const res = await invoke<PackLaunch>('ts_launch_pack', { id });
    if (res?.ok) {
      showNotif(res.msg ?? 'Troubleshooter launched', '✓');
      addAudit('TROUBLESHOOT', res.msg ?? `pack ${id} launched`, 'ok');
    } else {
      showNotif(res?.error || 'Could not launch troubleshooter', '✕');
    }
  }
  return (
    <div className="card">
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
  );
}

function AntiCheatTab() {
  const [acResult, setAcResult] = useState<AcCheck | null>(null);
  async function acCheck() {
    setAcResult(null);
    const res = await invoke<AcCheck>('ts_anticheat_check');
    setAcResult(res ?? { ok: false, error: 'Check failed.' });
  }
  useEffect(() => { void acCheck(); }, []);

  return (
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
  );
}

export function Troubleshooter() {
  const tab = useStore(tabStore);
  const setTab = (t: Tab) => tabStore.set(t);

  return (
    <>
      <div className="page-header">
        <div className="page-title">Troubleshooter</div>
        <div className="page-sub">Find out what is wrong, then fix it with Microsoft's own tools — nothing third-party.</div>
      </div>

      <Seg<Tab>
        label="Troubleshooter sections"
        value={tab}
        onChange={setTab}
        options={[
          { id: 'diagnose', label: 'Diagnose', icon: Stethoscope },
          { id: 'repair', label: 'Repair', icon: Wrench },
          { id: 'drivers', label: 'Drivers', icon: Plug },
          { id: 'packs', label: 'Windows troubleshooters', icon: LifeBuoy },
          { id: 'anticheat', label: 'Anti-cheat', icon: ShieldCheck },
        ]}
      />

      {tab === 'diagnose' && <Diagnose onTab={setTab} />}
      {tab === 'repair' && <RepairTab />}
      {tab === 'drivers' && <Drivers />}
      {tab === 'packs' && <PacksTab />}
      {tab === 'anticheat' && <AntiCheatTab />}
    </>
  );
}
