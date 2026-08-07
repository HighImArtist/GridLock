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
import { useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { ProofRun } from '../components/ProofRun';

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
  if (d.msi_supported === 1) return <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>MSI ON</span>;
  if (d.msi_supported === 0) return <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>line-based</span>;
  return <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>driver default</span>;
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
      showNotif(res.msg ?? 'Applied — reboot to take effect', '⟳');
      addAudit('MSI MODE', res.msg ?? `${enableMsi ? 'enabled' : 'disabled'} MSI for ${d.desc || d.instance}`, 'ok');
    } else if (res?.needs_admin) {
      showNotif(res.error || 'Restart GridLock as administrator', '⚠');
    } else if (res?.blocked_anticheat?.length) {
      showNotif(`Blocked — anti-cheat present (${res.blocked_anticheat.join(', ')})`, '🛡');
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
        <div className="page-sub">
          Changes how your graphics card and SSD interrupt the processor when they need attention. Aimed at smoothing out stutter rather than raising average FPS. Needs a restart, and can be undone from Restore Points.
        </div>
      </div>

      {blocked && (list?.blocked_anticheat?.length ? (
        <div className="card mb8" style={{ borderColor: 'var(--danger)' }}>
          <div className="card-title" style={{ color: 'var(--danger)' }}>🛡 Disabled — anti-cheat detected</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
            This PC has anti-cheat software on it (<b>{list.blocked_anticheat.join(', ')}</b>), so GridLock has locked this page.
            Rearranging how devices interrupt the processor is exactly the sort of low-level change anti-cheat systems watch for —
            <b style={{ color: 'var(--danger)' }}> doing it could get your game account permanently banned</b>.
            Close the game and its anti-cheat, then hit refresh, and this page will unlock.
          </div>
        </div>
      ) : (
        <div className="card mb8" style={{ borderColor: 'var(--danger)' }}>
          <div className="card-title" style={{ color: 'var(--danger)' }}>🛡 Disabled — anti-cheat status could not be verified</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
            GridLock could not finish checking this PC for anti-cheat software. When it cannot be sure, it assumes the worst and
            keeps this page locked rather than risk getting you banned. Try restarting GridLock as administrator and hitting
            refresh. If it keeps happening, a security tool is probably blocking GridLock from looking.
          </div>
        </div>
      ))}

      <div className="card mb8">
        <div className="card-title">What this does, in plain English</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          When a device like your graphics card needs the processor’s attention, it has to interrupt whatever the CPU is doing.
          Older hardware does this by tugging on a shared wire that several devices take turns on. <b>MSI mode</b> lets the device
          leave a message in memory instead, so it never has to wait its turn. The result is fewer momentary stalls — you feel it as
          less stutter rather than a higher FPS number.
          <br /><br />
          <b>Pinning</b> (the advanced part) tells a device to always interrupt specific processor cores, so it stops landing on the
          core that is busy running your game.
          <br /><br />
          Nothing is applied without you clicking it. GridLock writes down the original settings in <b>Restore Points</b> first, and
          the change only takes effect after a <b>restart</b>. Use the before-and-after measurement below to check you actually
          gained something.
        </div>
        <div className="btn-row" style={{ margin: '10px 0 0' }}>
          <button className="btn btn-ghost" disabled={busy !== null} onClick={() => void refresh()}>🔄 Refresh devices</button>
        </div>
      </div>

      <ProofRun lever="msi_mode" label="MSI Mode" />

      <div className="card mb8">
        <div className="card-title">Devices{devices.length ? ` · ${devices.length}` : ''}</div>
        {list === null ? (
          <div style={{ fontSize: 12, color: 'var(--text3)' }}>Enumerating devices…</div>
        ) : !list.ok ? (
          <div style={{ fontSize: 12, color: 'var(--text3)' }}>{list.error ?? 'Could not enumerate devices.'}</div>
        ) : devices.length === 0 ? (
          <div style={{ fontSize: 12, color: 'var(--text3)' }}>No eligible GPU or NVMe devices found.</div>
        ) : (
          devices.map((d) => {
            const picked = pins[d.index] ?? new Set<number>();
            // The disk that backs Windows: the backend (capability.rs) refuses
            // to touch its interrupt policy — a bad value here can stop boot and
            // isn't auto-recoverable. Surface that here so we never offer a write
            // that will only fail, and disable its controls.
            const isBoot = d.is_boot_disk;
            return (
              <div className="sec-item" key={d.index} style={{ alignItems: 'flex-start', flexDirection: 'column', gap: 8 }}>
                <div className="sec-text" style={{ width: '100%' }}>
                  <div className="sec-name">
                    <span style={{ marginRight: 4 }}>{d.kind === 'GPU' ? '🎮' : '💾'}</span>
                    {d.desc || d.kind}
                    {d.nvidia && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>NVIDIA</span>}
                    <MsiBadge d={d} />
                    {d.device_policy === 4 && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>affinity pinned</span>}
                    {isBoot && <span className="sec-badge badge-danger" style={{ fontSize: 9, marginLeft: 6 }}>BOOT DISK · protected</span>}
                  </div>
                  <div className="sec-desc" style={{ fontFamily: 'var(--mono)', fontSize: 10.5, wordBreak: 'break-all' }}>{d.instance}</div>
                  {isBoot && (
                    <div className="sec-desc" style={{ color: 'var(--danger)', marginTop: 4 }}>
                      GridLock won’t change the interrupt policy of the disk Windows boots from — a bad value could prevent boot and the
                      watchdog can’t recover it.
                    </div>
                  )}
                </div>

                {!isBoot && open[d.index] && CORES > 0 && (
                  <div style={{ width: '100%' }}>
                    <div style={{ fontSize: 11, color: 'var(--text2)', marginBottom: 6 }}>
                      Pin this device’s interrupts to core(s){picked.size ? ` — selected: ${[...picked].sort((a, b) => a - b).join(', ')}` : ' (none = MSI only, no affinity change)'}:
                    </div>
                    <div className="btn-row" style={{ margin: 0, flexWrap: 'wrap', gap: 4 }}>
                      {Array.from({ length: CORES }, (_, c) => (
                        <button key={c} className={`btn ${picked.has(c) ? 'btn-primary' : 'btn-ghost'}`}
                          style={{ fontSize: 10, padding: '2px 8px', minWidth: 34 }} onClick={() => toggleCore(d.index, c)}>
                          {c}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                <div className="btn-row" style={{ margin: 0, flexWrap: 'wrap' }}>
                  <button className="btn btn-primary" style={{ fontSize: 11 }} disabled={blocked || busy !== null || isBoot}
                    onClick={() => confirmApply(d, true)}>
                    {busy === d.index ? 'Applying…' : `🚀 Enable MSI${picked.size ? ' + affinity' : ''}`}
                  </button>
                  <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={blocked || busy !== null || isBoot}
                    onClick={() => confirmApply(d, false)}>↩ Disable MSI</button>
                  {!isBoot && CORES > 0 && (
                    <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={blocked}
                      onClick={() => setOpen((o) => ({ ...o, [d.index]: !o[d.index] }))}>
                      {open[d.index] ? '▴ Hide affinity' : '⚙ Pin affinity (advanced)'}
                    </button>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
    </>
  );
}
