// AMD Optimizer — Ryzen/Radeon counterpart to the NVIDIA panel. Deliberately
// modest: only safe, reversible, capability-gated levers. CPU core parking is a
// documented power-plan knob (powrprof value index, restore-captured before any
// write); the Radeon ULPS toggle is an allowlisted registry write that only
// appears when the installed driver actually exposes EnableUlps (S11: hide,
// never crash). No kernel drivers, no MSRs, no voltage — anti-cheat safe.
import { useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { useCapabilities } from '../capabilities';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';
import { Switch } from '../components/Controls';
import { CircuitBoard, Cpu, Info, ShieldCheck } from 'lucide-react';

interface ParkingStatus {
  ok: boolean;
  min_unparked_pct?: number;
  parking_disabled?: boolean;
  error?: string;
}

export function AmdOptimizer() {
  const caps = useCapabilities();
  const [parking, setParking] = useState<ParkingStatus | undefined>();
  const [parkBusy, setParkBusy] = useState(false);

  const refresh = () => {
    void invoke<ParkingStatus>('core_parking_status').then((r) => setParking(r ?? { ok: false }));
  };
  useEffect(refresh, []);

  async function setPark(disable: boolean) {
    const res = await invoke<{ ok: boolean; error?: string }>('set_core_parking', { disable });
    if (res?.ok) {
      showNotif(disable ? 'Core parking disabled — all cores stay awake' : 'Core parking returned to Windows control', '✓');
      addAudit('AMD', `core parking → ${disable ? 'disabled (100% floor)' : 'Windows default'}`, 'ok');
    } else {
      showNotif(res?.error || 'Core parking change failed', '✕');
    }
    refresh();
  }

  // ULPS lever only exists when the backend found EnableUlps on the AMD
  // adapter's driver key — the RegTweak key is that detected key, so the write
  // stays inside the S2 allowlist and captures a restore entry like any tweak.
  const ulps = caps?.amd_ulps;
  const ulpsTweaks: RegTweak[] = ulps
    ? [{
        id: 'amd-ulps',
        name: 'Disable ULPS (Ultra-Low Power State)',
        desc: 'Stops the driver putting a second Radeon card into its deepest sleep, which is a common cause of stutter when it has to wake back up. You lose a little power saving - not something you would notice on a desktop. Needs a restart.',
        key: ulps.key,
        value_name: 'EnableUlps',
        on: { value: '0', kind: 'dword' },
        off: { value: '1', kind: 'dword' },
        reboot: true,
      }]
    : [];

  const showCpu = !caps || caps.cpu_is_amd; // fail-open until caps resolve
  const showGpu = !caps || caps.has_amd;

  const parkOff = !!parking?.ok && !!parking.parking_disabled;
  const parkText = !parking ? '…' : !parking.ok ? 'unknown' : parking.parking_disabled ? 'parking off' : `${parking.min_unparked_pct}% floor`;

  return (
    <>
      <div className="page-header">
        <div className="page-title">AMD Optimizer</div>
        <div className="page-sub">Safe Ryzen and Radeon settings, each captured to Restore Points before it is changed.</div>
      </div>

      {caps && !caps.cpu_is_amd && !caps.has_amd && (
        <div className="alert alert-info">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div><b>No AMD hardware detected.</b> These levers apply to Ryzen CPUs and Radeon GPUs only — nothing here would affect this machine.</div>
        </div>
      )}

      {showCpu && (
        <div className="card mb8">
          <div className="card-title"><Cpu aria-hidden strokeWidth={1.75} />Ryzen CPU — core parking</div>
          <div className="sec-item">
            <div className="sec-text">
              <div className="sec-name">Keep all cores unparked</div>
              <div className="sec-desc">
                Stops Windows parking cores between frames — steadier 1% lows on CCX-topology Ryzen parts. Documented power-plan
                setting (no driver, no MSR); the original value is captured to Restore Points first.
                {parking && !parking.ok ? ` (${parking.error || 'Status unavailable on this scheme.'})` : ''}
              </div>
            </div>
            <span className={`sec-badge ${parkOff ? 'badge-ok' : 'badge-neutral'} hw-state`} aria-hidden>{parkBusy ? 'saving' : parkText}</span>
            <Switch
              label={`Keep all cores unparked: ${parkText}`}
              checked={parkOff}
              disabled={parkBusy || parking === undefined}
              onChange={(next) => { setParkBusy(true); void setPark(next).finally(() => setParkBusy(false)); }}
            />
          </div>
        </div>
      )}

      {showGpu && (
        <div className="card mb8">
          <div className="card-title"><CircuitBoard aria-hidden strokeWidth={1.75} />Radeon GPU</div>
          {ulpsTweaks.length > 0 ? (
            <TweakRows tweaks={ulpsTweaks} auditTag="AMD" />
          ) : (
            <p className="hw-para hw-para-flush">
              No safe driver-level levers detected. ULPS (the one registry toggle GridLock supports without a kernel driver) isn't
              exposed by this driver — typical for single-GPU systems. Generic GPU tweaks (HAGS, Game Mode, DVR) live in <b>Game FPS Boost</b>.
            </p>
          )}
        </div>
      )}

      <div className="alert alert-info">
        <span className="alert-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
        <div>
          <b>Scope:</b> AMD has no public usermode tuning API like NVAPI — clock and voltage control would need a kernel driver,
          which GridLock never installs. Power-plan scheduling and ULPS are the levers that are safe to reach; the shared Windows
          gaming tweaks in <b>Game FPS Boost</b> apply to Ryzen systems in full.
        </div>
      </div>
    </>
  );
}
