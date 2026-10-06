// Overclock Suite (v3). Live telemetry, hardware-scanned safe profiles, precision
// sliders, software-safe CPU tuning, restore points and fan control. Profile
// applies go through a confirm modal; the backend hard-clamps every value to the
// GPU's scanned envelope — offsets + power limit only, never voltage. Everything
// resets to stock on reboot unless re-applied. Same backend commands as v2.
import { useEffect, useRef, useState } from 'react';
import { invoke } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { ProofRun } from '../components/ProofRun';
import { LoadFailed } from '../components/LoadFailed';
import type { GpuTelemetry, OcProfilesResult, OcApplyResult, FanInfo } from '../types';

const ACTIVE_KEY = 'gridlock-oc-active-profile';
const PRECISION_KEY = 'gridlock-oc-precision';

// localStorage can throw (quota, disabled storage); the markers are best-effort.
const lsSet = (k: string, v: string) => { try { localStorage.setItem(k, v); } catch { /* best-effort */ } };
const lsRemove = (k: string) => { try { localStorage.removeItem(k); } catch { /* best-effort */ } };

interface ThrottleStatus {
  ok: boolean;
  cpu: { available: boolean; cores?: number; max_mhz?: number; current_mhz?: number; limit_mhz?: number; limited?: boolean };
  gpu: { available: boolean; bits?: number; thermal?: boolean; power_cap?: boolean; hw_slowdown?: boolean; reasons?: string[] };
}

function Cell({ label, v, unit }: { label: string; v: number | null | undefined; unit: string }) {
  return (
    <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '8px 10px' }}>
      <div style={{ fontSize: 10, color: 'var(--text3)', textTransform: 'uppercase' }}>{label}</div>
      <div style={{ fontFamily: 'var(--mono)', fontSize: 16, color: 'var(--text)' }}>{v == null ? '—' : `${Math.round(v)}${unit}`}</div>
    </div>
  );
}

export function OverclockSuite() {
  const [bootId, setBootId] = useState('');
  const [telemetry, setTelemetry] = useState<GpuTelemetry | null>(null);
  const [throttle, setThrottle] = useState<ThrottleStatus | null>(null);
  const { data: profiles, refresh: refreshProfiles, loading: profilesLoading, error: profilesError } = useSwr<OcProfilesResult>('oc_profiles');
  const { data: cpu, refresh: refreshCpu } = useSwr<{ ok: boolean; cpu_name?: string; boost_mode?: number; max_state?: number }>('cpu_tune_get');
  const { data: fan, refresh: refreshFan, loading: fanLoading, error: fanError } = useSwr<FanInfo>('fan_info');

  const [activeId, setActiveId] = useState<string | null>(null);
  const [precisionBadge, setPrecisionBadge] = useState<string | null>(null);

  // Precision sliders
  const [core, setCore] = useState(0);
  const [mem, setMem] = useState(0);
  // null until the scanned envelope reports a power range — never send (or
  // show) a 0 W power limit for an unknown envelope.
  const [pwr, setPwr] = useState<number | null>(null);
  const pwrInit = useRef(false);

  // CPU plan
  const [boost, setBoost] = useState(1);
  const [maxState, setMaxState] = useState(100);

  // Fan
  const [fanPct, setFanPct] = useState(60);
  const [restoreBusy, setRestoreBusy] = useState(false);

  // Resolve a boot-session id from uptime so the ACTIVE markers are only trusted
  // for this boot (GPU offsets reset on reboot).
  useEffect(() => {
    void invoke<string>('get_uptime').then((up) => {
      const parts = (up ?? '').split(':').map(Number);
      const upSecs = parts.length === 3 && parts.every((n) => Number.isFinite(n)) ? parts[0] * 3600 + parts[1] * 60 + parts[2] : 0;
      setBootId(upSecs > 0 ? String(Math.round((Date.now() / 1000 - upSecs) / 60)) : '');
    });
  }, []);

  // Restore the per-boot ACTIVE / precision markers once bootId is known.
  useEffect(() => {
    if (!bootId) return;
    try {
      const raw = localStorage.getItem(ACTIVE_KEY);
      if (raw) { const { id, boot } = JSON.parse(raw); setActiveId(boot === bootId ? id : null); }
    } catch { /* ignore */ }
    try {
      const raw = localStorage.getItem(PRECISION_KEY);
      if (raw) { const { summary, boot } = JSON.parse(raw); if (boot === bootId) setPrecisionBadge(summary); else lsRemove(PRECISION_KEY); }
    } catch { /* ignore */ }
  }, [bootId]);

  const setActiveProfile = (id: string | null) => {
    setActiveId(id);
    if (id === null || !bootId) lsRemove(ACTIVE_KEY);
    else lsSet(ACTIVE_KEY, JSON.stringify({ id, boot: bootId }));
  };

  // Telemetry poll every 2s.
  useEffect(() => {
    let alive = true;
    const poll = async () => {
      const [t, th] = await Promise.all([
        invoke<GpuTelemetry>('gpu_telemetry'),
        invoke<ThrottleStatus>('power_throttle_status'),
      ]);
      if (!alive) return;
      setTelemetry(t ?? null);
      setThrottle(th ?? null);
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 2000);
    return () => { alive = false; clearInterval(timer); };
  }, []);

  // Envelope from the scan.
  const env = {
    coreCap: profiles?.core_clock_max ?? 0,
    memCap: profiles?.mem_clock_max ?? 0,
    pwrMin: profiles?.power_limit_min ?? 0,
    pwrMax: profiles?.power_limit_max ?? 0,
  };
  const coreMin = -Math.floor(env.coreCap / 2);
  const memMin = -Math.floor(env.memCap / 2);
  const pwrSliderMin = env.pwrMin || 50;
  const pwrSliderMax = env.pwrMax || 300;

  // First scan: start the power slider at the hardware max.
  useEffect(() => {
    if (!pwrInit.current && env.pwrMax) { setPwr(env.pwrMax); pwrInit.current = true; }
  }, [env.pwrMax]);

  // Sync CPU plan fields from the read.
  useEffect(() => {
    if (cpu?.ok) {
      if (cpu.boost_mode != null && cpu.boost_mode <= 2) setBoost(cpu.boost_mode);
      if (cpu.max_state) setMaxState(cpu.max_state);
    }
  }, [cpu]);

  const stockPower = (() => {
    const stock = (profiles?.profiles ?? []).find((p) => p.core_offset === 0 && p.mem_offset === 0);
    return stock?.power_limit ?? profiles?.power_limit_max ?? null;
  })();

  async function applyLimits(id: string | null, name: string, c: number, m: number, p: number) {
    const res = await invoke<OcApplyResult>('apply_oc_limits', { coreOffset: c, memOffset: m, powerLimit: p });
    if (res?.ok) {
      const note = `OC profile "${name}": ${res.applied?.join(', ') ?? 'applied'}`;
      showNotif(note, '✓');
      addAudit('OC SUITE', note, 'ok');
      setActiveProfile(id);
      refreshProfiles();
    } else {
      const msg = res?.msg || res?.error || 'Apply failed — admin rights may be required.';
      showNotif(msg, '✕');
      addAudit('OC SUITE', `profile "${name}": ${msg}`, 'warn');
    }
  }

  const confirmApply = (p: { id: string; name: string; core_offset: number; mem_offset: number; power_limit: number }) =>
    showConfirm(
      `Apply "${p.name}"?`,
      `Core ${p.core_offset >= 0 ? '+' : ''}${p.core_offset} MHz · Memory ${p.mem_offset >= 0 ? '+' : ''}${p.mem_offset} MHz · ${p.power_limit} W power limit. Values are clamped to your GPU's scanned safe envelope and reset to stock on reboot.`,
      () => void applyLimits(p.id, p.name, p.core_offset, p.mem_offset, p.power_limit),
    );

  const envelopeKnown = !!profiles?.ok && env.pwrMax > 0 && pwr !== null;
  const precisionConfirm = () => {
    if (!envelopeKnown || pwr === null) { showNotif('GPU envelope not scanned yet — wait for the hardware scan', '⚠'); return; }
    showConfirm(
      'Apply precision settings?',
      `Core ${core >= 0 ? '+' : ''}${core} MHz · Memory ${mem >= 0 ? '+' : ''}${mem} MHz · ${pwr} W. Values stay inside the hardware-scanned safe envelope and reset to stock on reboot.`,
      () => void precisionApply(pwr),
    );
  };

  async function precisionApply(powerLimit: number) {
    const res = await invoke<OcApplyResult & { core?: number; mem?: number; power?: number }>('precision_apply', { coreOffset: core, memOffset: mem, powerLimit });
    if (res?.ok) {
      const summary = `ACTIVE · core ${res.core! >= 0 ? '+' : ''}${res.core} / mem ${res.mem! >= 0 ? '+' : ''}${res.mem} / ${res.power}W`;
      setPrecisionBadge(summary);
      if (bootId) lsSet(PRECISION_KEY, JSON.stringify({ summary, boot: bootId }));
      setActiveProfile(null);
      refreshProfiles();
      const note = `Precision OC: ${res.applied?.join(', ') ?? 'applied'}${res.clamped ? ' — request was clamped to the envelope' : ''}`;
      showNotif(note, '✓');
      addAudit('PRECISION OC', note, 'ok');
    } else {
      showNotif(res?.error || 'Apply failed — admin rights may be required.', '✕');
      addAudit('PRECISION OC', res?.error ?? 'apply failed', 'warn');
    }
  }

  async function precisionReset() {
    const res = await invoke<{ ok: boolean; applied?: string[]; error?: string }>('precision_reset');
    if (res?.ok) {
      setPrecisionBadge(null);
      lsRemove(PRECISION_KEY);
      setActiveProfile(null);
      refreshProfiles();
      showNotif(`GPU reset: ${res.applied?.join(', ') ?? 'defaults restored'}`, '✓');
      addAudit('PRECISION OC', 'GPU reset to defaults', 'ok');
    } else {
      showNotif(res?.error ?? 'Reset failed', '✕');
    }
  }

  async function cpuApply() {
    const r = await invoke<{ ok: boolean; msg?: string; error?: string }>('cpu_tune_apply', { boostMode: boost, maxState });
    if (r?.ok) { showNotif(r.msg ?? 'CPU plan applied', '✓'); addAudit('PRECISION OC', r.msg ?? 'CPU plan applied', 'ok'); }
    else showNotif(r?.error || 'CPU plan change failed', '✕');
    refreshCpu();
  }

  async function restoreCreate() {
    setRestoreBusy(true);
    const r = await invoke<{ ok: boolean; msg?: string; error?: string }>('create_restore_point');
    setRestoreBusy(false);
    if (r?.ok) { showNotif(r.msg ?? 'Restore point created', '✓'); addAudit('RESTORE POINT', r.msg ?? 'created', 'ok'); }
    else { showNotif(r?.error ?? 'Restore point failed', '⚠'); addAudit('RESTORE POINT', r?.error ?? 'failed', 'warn'); }
  }

  async function setFan(percent: number | null) {
    const res = percent === null
      ? await invoke<{ ok: boolean; msg?: string; error?: string }>('fan_restore_auto')
      : await invoke<{ ok: boolean; msg?: string; error?: string }>('fan_set', { percent });
    if (res?.ok) { showNotif(res.msg ?? 'Fan updated', '✓'); addAudit('OC SUITE', res.msg ?? 'fan change', 'ok'); }
    else showNotif(res?.error ?? 'Fan change failed', '✕');
    refreshFan();
  }

  const cpuState = cpu?.ok
    ? `current: boost ${cpu.boost_mode === 2 ? 'Aggressive' : cpu.boost_mode === 0 ? 'Disabled' : 'Enabled'}, max state ${cpu.max_state ?? '—'}%`
    : 'could not read current power plan';

  const inputStyle = { background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '7px 10px', color: 'var(--text)', fontSize: 12, outline: 'none' } as const;
  const sub = profiles?.ok && profiles.gpu_name ? `${profiles.gpu_name} · ${profiles.gpu_vram} GB — safe envelope scanned` : 'Hardware-scanned safe tuning — clock offsets & power limit only, never voltage';

  return (
    <>
      <div className="page-header">
        <div className="page-title">Overclock Suite</div>
        <div className="page-sub">{sub}</div>
      </div>

      <div className="card mb8">
        <div className="card-title">Live Telemetry</div>
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(110px,1fr))', gap: 10, fontSize: 12, color: 'var(--text2)' }}>
          {telemetry?.ok ? (
            <>
              <Cell label="GPU Temp" v={telemetry.temp} unit="°C" />
              <Cell label="Fan" v={telemetry.fan} unit="%" />
              <Cell label="Core" v={telemetry.core_clock} unit=" MHz" />
              <Cell label="Memory" v={telemetry.mem_clock} unit=" MHz" />
              <Cell label="Power" v={telemetry.power} unit=" W" />
              <Cell label="Load" v={telemetry.util} unit="%" />
            </>
          ) : <div style={{ color: 'var(--text3)' }}>nvidia-smi unavailable — telemetry requires an NVIDIA driver.</div>}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Throttle Status <span className="sec-badge badge-neutral" style={{ fontSize: 9, marginLeft: 6 }}>LIVE</span></div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          Whether the CPU or GPU is being held below its rated clocks by thermal or power limits — the first thing to measure on a
          thermally-constrained laptop before chasing FPS. Read-only (CPU: native power info; GPU: NVML throttle reasons).
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit,minmax(220px,1fr))', gap: 12 }}>
          <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '10px 12px' }}>
            <div style={{ fontSize: 11, color: 'var(--text3)', textTransform: 'uppercase', marginBottom: 4 }}>CPU</div>
            {throttle?.cpu?.available ? (
              <>
                <div style={{ fontFamily: 'var(--mono)', fontSize: 14, color: 'var(--text)' }}>{throttle.cpu.current_mhz} / {throttle.cpu.max_mhz} MHz</div>
                <span className={`sec-badge ${throttle.cpu.limited ? 'badge-danger' : 'badge-ok'}`} style={{ fontSize: 9, marginTop: 6, display: 'inline-block' }}>
                  {throttle.cpu.limited ? `LIMITED → ${throttle.cpu.limit_mhz} MHz cap` : 'NOT LIMITED'}
                </span>
              </>
            ) : <div style={{ fontSize: 12, color: 'var(--text3)' }}>unavailable</div>}
          </div>
          <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '10px 12px' }}>
            <div style={{ fontSize: 11, color: 'var(--text3)', textTransform: 'uppercase', marginBottom: 4 }}>GPU</div>
            {throttle?.gpu?.available ? (
              (throttle.gpu.reasons?.filter((r) => r !== 'GPU idle').length ?? 0) === 0 ? (
                <span className="sec-badge badge-ok" style={{ fontSize: 9 }}>NOT THROTTLING</span>
              ) : (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
                  {throttle.gpu.reasons!.map((r) => (
                    <span key={r} className={`sec-badge ${/(thermal|power|slowdown)/i.test(r) ? 'badge-danger' : 'badge-neutral'}`} style={{ fontSize: 9 }}>{r}</span>
                  ))}
                </div>
              )
            ) : <div style={{ fontSize: 12, color: 'var(--text3)' }}>NVML unavailable (non-NVIDIA or old driver)</div>}
          </div>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Safe Envelope <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>HARDWARE-SCANNED</span></div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          {!profiles && profilesError ? <LoadFailed what="the GPU envelope" onRetry={refreshProfiles} busy={profilesLoading} />
            : !profiles ? 'Scanning hardware…' : !profiles.ok ? (profiles.error ?? 'GPU scan failed.') : (
            <>
              {profiles.gpu_name && <><b>{profiles.gpu_name}</b>{profiles.gpu_vram ? ` · ${Number(profiles.gpu_vram) || 0} GB VRAM` : ''}<br /></>}
              {profiles.power_limit_min != null && profiles.power_limit_max != null && <>Power limit range: <span style={{ fontFamily: 'var(--mono)' }}>{profiles.power_limit_min}–{profiles.power_limit_max} W</span><br /></>}
              {profiles.core_clock_max != null && <>Max core clock: <span style={{ fontFamily: 'var(--mono)' }}>{profiles.core_clock_max} MHz</span><br /></>}
              {profiles.mem_clock_max != null && <>Max memory clock: <span style={{ fontFamily: 'var(--mono)' }}>{profiles.mem_clock_max} MHz</span></>}
            </>
          )}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Safe Profiles</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          Profiles are generated from <b>your</b> GPU's scanned limits (model, VRAM, hardware power range) and hard-clamped in the
          backend. Worst case is reduced performance, never damage. Settings reset to stock on reboot unless re-applied.
        </div>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          {!profiles && profilesError ? <LoadFailed what="the safe profiles" onRetry={refreshProfiles} busy={profilesLoading} />
            : !profiles?.ok ? <div style={{ color: 'var(--text3)' }}>{profiles?.error ?? 'Scanning hardware…'}</div>
            : (profiles.profiles ?? []).map((p) => (
              <div className="sec-item" style={{ alignItems: 'center' }} key={p.id}>
                <div className="sec-text">
                  <div className="sec-name">
                    {p.name}
                    {p.id === activeId && <span className="sec-badge badge-ok" style={{ fontSize: 9, marginLeft: 6 }}>ACTIVE</span>}
                    <span style={{ fontSize: 10, color: 'var(--text3)', fontFamily: 'var(--mono)', marginLeft: 6 }}>core {p.core_offset >= 0 ? '+' : ''}{p.core_offset} · mem {p.mem_offset >= 0 ? '+' : ''}{p.mem_offset} · {p.power_limit}W</span>
                  </div>
                  <div className="sec-desc">{p.desc}</div>
                </div>
                <button className={`btn ${p.id === activeId ? 'btn-ghost' : 'btn-primary'}`} style={{ fontSize: 11 }} onClick={() => confirmApply(p)}>{p.id === activeId ? 'Re-apply' : 'Apply'}</button>
              </div>
            ))}
        </div>
        <div className="btn-row" style={{ marginTop: 12 }}>
          <button className="btn btn-ghost" onClick={() => {
            if (stockPower === null) { showNotif('Stock power limit unknown — run a profile scan first', '⚠'); return; }
            showConfirm('Reset to stock?', 'Clears all clock offsets (core +0 / memory +0) and restores the stock power limit.', () => void applyLimits(null, 'Stock', 0, 0, stockPower));
          }}>↩ Reset to Stock</button>
        </div>
      </div>

      <ProofRun lever="overclock" label="Overclock" />

      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>Precision Overclocking</div>
          <span className={`sec-badge ${precisionBadge ? 'badge-ok' : 'badge-neutral'}`}>{precisionBadge ?? 'INACTIVE'}</span>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 14 }}>
          Manual sliders instead of profiles — same hard-clamped safe envelope, your numbers. Clock <b>offsets</b> and power limit only;
          settings reset to stock on reboot.
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: '14px 24px' }}>
          <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '10px 12px' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--text3)', marginBottom: 6 }}>
              <span>CORE CLOCK OFFSET</span><span style={{ fontFamily: 'var(--mono)', fontSize: 13, color: 'var(--text)' }}>{core >= 0 ? '+' : ''}{core} MHz</span>
            </div>
            <input type="range" aria-label="Core clock offset (MHz)" min={coreMin} max={env.coreCap} step={5} value={core} onChange={(e) => setCore(Number(e.target.value))} style={{ width: '100%' }} />
          </div>
          <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '10px 12px' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--text3)', marginBottom: 6 }}>
              <span>MEMORY CLOCK OFFSET</span><span style={{ fontFamily: 'var(--mono)', fontSize: 13, color: 'var(--text)' }}>{mem >= 0 ? '+' : ''}{mem} MHz</span>
            </div>
            <input type="range" aria-label="Memory clock offset (MHz)" min={memMin} max={env.memCap} step={10} value={mem} onChange={(e) => setMem(Number(e.target.value))} style={{ width: '100%' }} />
          </div>
          <div style={{ background: 'var(--bg3)', borderRadius: 'var(--radius-sm)', padding: '10px 12px', gridColumn: '1 / -1' }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--text3)', marginBottom: 6 }}>
              <span>POWER LIMIT</span><span style={{ fontFamily: 'var(--mono)', fontSize: 13, color: 'var(--text)' }}>{pwr === null ? '—' : `${pwr} W`}</span>
            </div>
            <input type="range" aria-label="Power limit (W)" min={pwrSliderMin} max={pwrSliderMax} step={5} value={pwr ?? pwrSliderMax} disabled={pwr === null} onChange={(e) => setPwr(Number(e.target.value))} style={{ width: '100%' }} />
          </div>
        </div>
        <div className="btn-row" style={{ marginTop: 14 }}>
          <button className="btn btn-primary" disabled={!envelopeKnown} title={envelopeKnown ? undefined : 'Available once the GPU envelope has been scanned'} onClick={precisionConfirm}>Apply Precision Settings</button>
          <button className="btn btn-ghost" onClick={() => void precisionReset()}>↩ Reset GPU to Defaults</button>
        </div>

        <div style={{ borderTop: '0.5px solid var(--border2)', margin: '16px 0 12px' }} />
        <div style={{ fontSize: 12, color: 'var(--text)', fontWeight: 600, marginBottom: 4 }}>CPU Performance <span style={{ color: 'var(--text3)', fontWeight: 400, fontSize: 11 }}>{cpu?.cpu_name ? `— ${cpu.cpu_name}` : ''}</span></div>
        <div style={{ fontSize: 11, color: 'var(--text3)', lineHeight: 1.6, marginBottom: 10 }}>
          The software-safe slice of CPU tuning (Windows power plan): turbo-boost behaviour and max processor state. CPU
          multiplier/voltage need motherboard-level access — set those in BIOS; software vcore tools use kernel drivers that break
          anti-cheat compatibility.
        </div>
        <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
          <select aria-label="CPU boost mode" value={boost} onChange={(e) => setBoost(Number(e.target.value))} style={inputStyle}>
            <option value={0}>Boost: Disabled (cool & quiet)</option>
            <option value={1}>Boost: Enabled (default)</option>
            <option value={2}>Boost: Aggressive (max clocks)</option>
          </select>
          <label style={{ fontSize: 12, color: 'var(--text2)' }}>Max state
            <input type="number" min={50} max={100} value={maxState} onChange={(e) => setMaxState(Number(e.target.value))} style={{ ...inputStyle, width: 60, padding: '6px 8px', marginLeft: 4 }} />%
          </label>
          <button className="btn btn-ghost" style={{ fontSize: 11 }} onClick={() => void cpuApply()}>Apply CPU Plan</button>
          <span style={{ fontSize: 11, color: 'var(--text3)' }}>{cpuState}</span>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Restore &amp; Rollback</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
          GPU settings already self-revert on every reboot. For belt-and-braces before a tuning session: create a Windows
          <b> System Restore point</b> (covers registry/power-plan changes too), and roll back any time via System Restore.
        </div>
        <div className="btn-row">
          <button className="btn btn-primary" disabled={restoreBusy} onClick={() => void restoreCreate()}>{restoreBusy ? '💾 Creating… (~30 s)' : '💾 Create Restore Point'}</button>
          <button className="btn btn-ghost" onClick={() => void invoke<{ ok: boolean; msg?: string; error?: string }>('open_system_restore').then((r) => showNotif(r?.ok ? r.msg ?? 'System Restore opened' : r?.error ?? 'Could not open System Restore', r?.ok ? '⏪' : '✕'))}>⏪ Open System Restore (revert)</button>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">Fan Control</div>
        {fan?.supported ? (
          <>
            <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>
              Fan API active — <b>{fan.coolers}</b> cooler(s), currently <b>{fan.manual ? `manual ${fan.level}%` : 'automatic (driver curve)'}</b>.
            </div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12, marginBottom: 10 }}>
              <input type="range" aria-label="Fan speed (%)" min={30} max={100} value={fanPct} onChange={(e) => setFanPct(Number(e.target.value))} style={{ flex: 1 }} />
              <span style={{ fontFamily: 'var(--mono)', fontSize: 13, minWidth: 42, textAlign: 'right' }}>{fanPct}%</span>
            </div>
            <div className="btn-row">
              <button className="btn btn-primary" onClick={() => void setFan(fanPct)}>Pin Fan Speed</button>
              <button className="btn btn-ghost" onClick={() => void setFan(null)}>↩ Auto (driver curve)</button>
            </div>
            <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 8 }}>
              Manual speed is floored at 30% so airflow can never stop. "Auto" hands control back to the driver's own curve — also restored automatically on reboot.
            </div>
          </>
        ) : (
          !fan && fanError
            ? <LoadFailed what="fan control status" onRetry={refreshFan} busy={fanLoading} />
            : <div style={{ fontSize: 12, color: 'var(--text2)' }}>{fan?.error ?? 'Probing fan API…'}</div>
        )}
      </div>
    </>
  );
}
