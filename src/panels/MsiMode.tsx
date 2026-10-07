// MSI Mode & Interrupt Affinity (lever 2 — v3). Drives the native, AC-gated
// msimode_list / msimode_apply commands. Enabling Message-Signaled Interrupts and
// (optionally) pinning a device's interrupt affinity to chosen CPU cores writes
// under …\Enum\<instance>\Device Parameters\Interrupt Management. The backend
// resolves the instance string from a vetted snapshot index (a raw registry path
// is never accepted), captures the true original to Restore Points before any
// write, and needs a reboot to take effect. The whole panel hard-disables when an
// anti-cheat is detected — touching interrupt affinity is exactly what kernel AC
// flags, so GridLock refuses to even offer it while one is present.
//
// NOTE (release gate): this lever is reboot-to-revert. Until the Phase 1c boot
// watchdog ships, a bad write is only recoverable via Restore Points after a
// successful boot — fine for on-hardware testing, NOT yet release-safe.
import { Fragment, useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { ProofRun } from '../components/ProofRun';
import { RefreshCw, ShieldAlert, MonitorPlay, HardDrive, ChevronUp, SlidersHorizontal, Info, Cpu, Zap, ShieldCheck } from 'lucide-react';

interface Device {
  index: number;
  kind: 'GPU' | 'Storage';
  desc: string;
  instance: string;
  nvidia: boolean;
  msi_supported: number | null; // 1 = MSI on, 0 = line-based, null = driver default
  device_policy: number | null; // 4 = IRQ_POLICY_SPECIFIED_PROCESSORS (affinity pinned)
  is_boot_disk: boolean;        // the controller backing Windows — capability.rs; never written
}
interface MsiList { ok: boolean; blocked: boolean; probe_failed?: boolean; blocked_anticheat: string[]; devices: Device[]; error?: string }
interface ApplyResult { ok: boolean; msg?: string; error?: string; needs_admin?: boolean; blocked_anticheat?: string[] }

// KAFFINITY is a 64-bit mask, so only cores 0..63 can be pinned; the webview
// reports the logical core count directly (no backend round-trip needed).
const CORES = Math.min(typeof navigator !== 'undefined' ? navigator.hardwareConcurrency || 0 : 0, 64);

function MsiBadge({ d }: { d: Device }) {
  if (d.msi_supported === 1) return <span className="sec-badge badge-ok">msi on</span>;
  if (d.msi_supported === 0) return <span className="sec-badge badge-neutral">line-based</span>;
  return <span className="sec-badge badge-neutral">driver default</span>;
}

export function MsiMode() {
  const [list, setList] = useState<MsiList | null>(null);
  const [busy, setBusy] = useState<number | null>(null);            // device index currently applying
  const [pins, setPins] = useState<Record<number, Set<number>>>({}); // per-device pinned cores
  const [open, setOpen] = useState<Record<number, boolean>>({});     // per-device "advanced affinity" expanded

  async function refresh() {
    const res = await invoke<MsiList>('msimode_list');
    setList(res ?? { ok: false, blocked: false, blocked_anticheat: [], devices: [], error: 'no response from backend' });
  }
  useEffect(() => { void refresh(); }, []);

  function toggleCore(idx: number, core: number) {
    setPins((p) => {
      const cur = new Set(p[idx] ?? []);
      if (cur.has(core)) cur.delete(core); else cur.add(core);
      return { ...p, [idx]: cur };
    });
  }

  function confirmApply(d: Device, enableMsi: boolean) {
    const cores = enableMsi ? [...(pins[d.index] ?? [])].sort((a, b) => a - b) : [];
    const name = d.desc || d.instance;
    const title = enableMsi
      ? `Enable MSI${cores.length ? ` + pin interrupts to core(s) ${cores.join(', ')}` : ''} for “${name}”?`
      : `Disable MSI (back to line-based interrupts) for “${name}”?`;
    showConfirm(
      title,
      'This writes the device’s interrupt settings and needs a reboot to take effect. The original values are captured to Restore Points first, so it’s fully reversible.',
      () => void doApply(d, enableMsi, cores),
    );
  }

  async function doApply(d: Device, enableMsi: boolean, cores: number[]) {
    setBusy(d.index);
    const res = await invoke<ApplyResult>('msimode_apply', { index: d.index, enableMsi, cores });
    setBusy(null);
    if (res?.ok) {
      showNotif(res.msg ?? 'Applied — reboot to take effect', '✓');
      addAudit('MSI MODE', res.msg ?? `${enableMsi ? 'enabled' : 'disabled'} MSI for ${d.desc || d.instance}`, 'ok');
    } else if (res?.needs_admin) {
      showNotif(res.error || 'Restart GridLock as administrator', '⚠');
    } else if (res?.blocked_anticheat?.length) {
      showNotif(`Blocked — anti-cheat present (${res.blocked_anticheat.join(', ')})`, '⚠');
      addAudit('MSI MODE', `blocked by anti-cheat: ${res.blocked_anticheat.join(', ')}`, 'warn');
    } else {
      showNotif(res?.error || 'Write failed', '✕');
      addAudit('MSI MODE', res?.error ?? 'write failed', 'warn');
    }
    await refresh();
  }

  const blocked = !!list?.blocked;
  const devices = list?.devices ?? [];

  return (
    <>
      <div className="page-header">
        <div className="page-title">MSI Mode &amp; IRQ Affinity</div>
        <div className="page-sub">How the GPU and SSD interrupt the CPU — less stutter, not more FPS. Restart required; reversible.</div>
        <div className="page-actions">
          <button type="button" className="btn btn-ghost" disabled={busy !== null} onClick={() => void refresh()}><RefreshCw aria-hidden strokeWidth={1.75} /> Refresh devices</button>
        </div>
      </div>

      {blocked && (list?.blocked_anticheat?.length ? (
        <div className="alert alert-danger" role="alert">
          <span className="alert-icon"><ShieldAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            <b>Disabled — anti-cheat detected ({list.blocked_anticheat.join(', ')}).</b> Rearranging device interrupts is exactly
            the low-level change anti-cheat watches for — <b>doing it could get your game account permanently banned</b>. Close the
            game and its anti-cheat, then refresh, and this page will unlock.
          </div>
        </div>
      ) : (
        <div className="alert alert-danger" role="alert">
          <span className="alert-icon"><ShieldAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            <b>Disabled — anti-cheat status could not be verified.</b> When GridLock can't be sure, it keeps this page locked rather
            than risk a ban. Restart GridLock as administrator and refresh; if it keeps happening, a security tool is probably
            blocking the check.
          </div>
        </div>
      ))}

      <div className="card mb8">
        <div className="card-title"><Info aria-hidden strokeWidth={1.75} />What this does</div>
        <div className="sec-item">
          <span className="sec-icon"><Zap size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">MSI mode</div>
            <div className="sec-desc">Instead of taking turns on a shared interrupt wire, the device leaves a message in memory, so it never waits its turn — fewer momentary stalls, felt as less stutter rather than higher FPS.</div>
          </div>
        </div>
        <div className="sec-item">
          <span className="sec-icon"><Cpu size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Affinity pinning <span className="sec-badge badge-neutral">advanced</span></div>
            <div className="sec-desc">Sends a device's interrupts to chosen cores, so they stop landing on the core running your game.</div>
          </div>
        </div>
        <div className="sec-item">
          <span className="sec-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
          <div className="sec-text">
            <div className="sec-name">Safety</div>
            <div className="sec-desc">Nothing applies without a click. Originals are captured to Restore Points first, and changes take effect after a restart. Use the before/after measurement below to confirm a gain.</div>
          </div>
        </div>
      </div>

      <ProofRun lever="msi_mode" label="MSI Mode" />

      <div className="card mb8">
        <div className="card-title"><Cpu aria-hidden strokeWidth={1.75} />Devices {devices.length ? <span className="meta">{devices.length}</span> : null}</div>
        {list === null ? (
          <div className="empty">Enumerating devices…</div>
        ) : !list.ok ? (
          <div className="empty">{list.error ?? 'Could not enumerate devices.'}</div>
        ) : devices.length === 0 ? (
          <div className="empty">No eligible GPU or NVMe devices found.</div>
        ) : (
          devices.map((d) => {
            const picked = pins[d.index] ?? new Set<number>();
            // The disk that backs Windows: the backend (capability.rs) refuses
            // to touch its interrupt policy — a bad value here can stop boot and
            // isn't auto-recoverable. Surface that here so we never offer a write
            // that will only fail, and disable its controls.
            const isBoot = d.is_boot_disk;
            const showAff = !isBoot && open[d.index] && CORES > 0;
            return (
              <Fragment key={d.index}>
                <div className={`sec-item hw-dev${showAff ? ' has-aff' : ''}`}>
                  <span className="sec-icon">{d.kind === 'GPU' ? <MonitorPlay size={16} strokeWidth={1.75} aria-hidden /> : <HardDrive size={16} strokeWidth={1.75} aria-hidden />}</span>
                  <div className="sec-text">
                    <div className="sec-name">
                      {d.desc || d.kind}
                      {d.nvidia && <span className="sec-badge badge-neutral">nvidia</span>}
                      <MsiBadge d={d} />
                      {d.device_policy === 4 && <span className="sec-badge badge-ok">affinity pinned</span>}
                      {isBoot && <span className="sec-badge badge-danger">boot disk · protected</span>}
                    </div>
                    <div className="sec-desc mono hw-break">{d.instance}</div>
                    {isBoot && (
                      <div className="sec-desc hw-tone-bad">
                        GridLock won’t change the interrupt policy of the disk Windows boots from — a bad value could prevent boot and the
                        watchdog can’t recover it.
                      </div>
                    )}
                  </div>
                  <div className="hw-actions">
                    {!isBoot && CORES > 0 && (
                      <button type="button" className="btn btn-quiet" disabled={blocked} aria-expanded={!!open[d.index]}
                        onClick={() => setOpen((o) => ({ ...o, [d.index]: !o[d.index] }))}>
                        {open[d.index] ? <ChevronUp aria-hidden strokeWidth={1.75} /> : <SlidersHorizontal aria-hidden strokeWidth={1.75} />}
                        {open[d.index] ? 'Hide affinity' : 'Pin affinity'}
                      </button>
                    )}
                    <button type="button" className="btn btn-quiet" disabled={blocked || busy !== null || isBoot}
                      onClick={() => confirmApply(d, false)}>Disable MSI</button>
                    <button type="button" className="btn btn-ghost" disabled={blocked || busy !== null || isBoot}
                      onClick={() => confirmApply(d, true)}>
                      {busy === d.index ? 'Applying…' : `Enable MSI${picked.size ? ' + affinity' : ''}`}
                    </button>
                  </div>
                </div>

                {showAff && (
                  <div className="hw-affinity">
                    <div className="hw-affinity-k">
                      Pin interrupts to core(s){picked.size ? <> — selected: <span className="num">{[...picked].sort((a, b) => a - b).join(', ')}</span></> : ' (none = MSI only, no affinity change)'}
                    </div>
                    <div className="hw-cores" role="group" aria-label={`CPU cores for ${d.desc || d.kind}`}>
                      {Array.from({ length: CORES }, (_, c) => (
                        <button type="button" key={c} className="hw-core num" aria-pressed={picked.has(c)}
                          aria-label={`Core ${c}`} onClick={() => toggleCore(d.index, c)}>
                          {c}
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </Fragment>
            );
          })
        )}
      </div>
    </>
  );
}
