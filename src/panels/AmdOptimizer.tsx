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

interface ParkingStatus {
  ok: boolean;
  min_unparked_pct?: number;
  parking_disabled?: boolean;
  error?: string;
}

export function AmdOptimizer() {
  const caps = useCapabilities();
  const [parking, setParking] = useState<ParkingStatus | undefined>();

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

  return (
    <>
      <div className="page-header">
        <div className="page-title">AMD Optimizer</div>
        <div className="page-sub">Safe Ryzen and Radeon settings. Every change is saved to Restore Points before it is made, so you can always put it back.</div>
      </div>

      {caps && !caps.cpu_is_amd && !caps.has_amd && (
        <div className="card mb8">
          <div className="card-title">No AMD hardware detected</div>
          <div style={{ fontSize: 12, color: 'var(--text2)' }}>
            This panel's levers apply to AMD Ryzen CPUs and Radeon GPUs only. Nothing here would have any effect on this machine.
          </div>
        </div>
      )}

      {showCpu && (
        <div className="card mb8">
          <div className="card-title">Ryzen CPU — Core Parking</div>
          <div className="sec-item">
            <div className="sec-text">
              <div className="sec-name">
                Keep all cores unparked
                {parking?.ok && (
                  <span className={`sec-badge ${parking.parking_disabled ? 'badge-ok' : 'badge-neutral'}`} style={{ fontSize: 9, marginLeft: 6 }}>
                    {parking.parking_disabled ? 'PARKING OFF' : `${parking.min_unparked_pct}% floor`}
                  </span>
                )}
              </div>
              <div className="sec-desc">
                Stops Windows parking cores between frames — steadier 1% lows on CCX-topology Ryzen parts where a parked core wakes in the
                wrong cache complex. Documented power-plan setting (no driver, no MSR); the original value is captured to Restore Points before
                the first change.
                {parking && !parking.ok ? ` (${parking.error || 'Status unavailable on this scheme.'})` : ''}
              </div>
            </div>
            <div className="btn-row" style={{ margin: 0 }}>
              <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void setPark(true)}>Disable Parking</button>
              <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void setPark(false)}>Windows Default</button>
            </div>
          </div>
        </div>
      )}

      {showGpu && (
        <div className="card mb8">
          <div className="card-title">Radeon GPU</div>
          {ulpsTweaks.length > 0 ? (
            <TweakRows tweaks={ulpsTweaks} auditTag="AMD" />
          ) : (
            <div style={{ fontSize: 12, color: 'var(--text2)' }}>
              No safe driver-level levers detected. ULPS (the one registry toggle GridLock supports without a kernel driver) isn't exposed by
              this driver — typical for single-GPU systems, where it never engages. Generic GPU tweaks (HAGS, Game Mode, DVR) live in{' '}
              <b>Game FPS Boost</b>.
            </div>
          )}
        </div>
      )}

      <div className="card mb8" style={{ borderLeft: '3px solid var(--accent)' }}>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          🛡 <b>Scope, honestly:</b> AMD doesn't ship a public usermode tuning API the way NVIDIA ships NVAPI — clock/voltage control would need
          a kernel driver, which GridLock never installs. That's why this panel stays small: power-plan scheduling and the ULPS switch are the
          levers that are actually safe to reach. Power plans and the shared Windows gaming tweaks in <b>Game FPS Boost</b> apply to Ryzen
          systems in full.
        </div>
      </div>
    </>
  );
}
