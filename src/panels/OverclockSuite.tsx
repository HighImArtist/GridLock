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
import { Stat } from '../components/Controls';
import { Info, RotateCcw, Save, History, Thermometer, CircuitBoard, Layers, Gauge, Cpu, Fan } from 'lucide-react';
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

  const sub = profiles?.ok && profiles.gpu_name ? `${profiles.gpu_name} · ${profiles.gpu_vram} GB — safe envelope scanned` : 'Hardware-scanned safe tuning — clock offsets and power limit only, never voltage';
  const fmt = (v: number | null | undefined) => (v == null ? '—' : String(Math.round(v)));
  const signed = (n: number) => `${n >= 0 ? '+' : ''}${n}`;

  return (
    <>
      <div className="page-header">
        <div className="page-title">Overclock Suite</div>
        <div className="page-sub">{sub}</div>
      </div>

      {telemetry?.ok ? (
        <div className="stat-strip" aria-label="Live GPU telemetry">
          <Stat label="GPU temp" value={fmt(telemetry.temp)} unit="°C" />
          <Stat label="Fan" value={fmt(telemetry.fan)} unit="%" />
          <Stat label="Core" value={fmt(telemetry.core_clock)} unit="MHz" />
          <Stat label="Memory" value={fmt(telemetry.mem_clock)} unit="MHz" />
          <Stat label="Power" value={fmt(telemetry.power)} unit="W" />
          <Stat label="Load" value={fmt(telemetry.util)} unit="%" />
        </div>
      ) : (
        <div className="alert alert-info">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>Live telemetry unavailable — nvidia-smi requires an NVIDIA driver.</div>
        </div>
      )}

      <div className="grid2 mb8">
        <div className="card">
          <div className="card-title"><Thermometer aria-hidden strokeWidth={1.75} />Throttle status <span className="sec-badge badge-neutral hw-tag">live</span></div>
          <div className="sec-item">
            <span className="sec-icon"><Cpu size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">CPU</div>
              <div className="sec-desc">{throttle?.cpu?.available ? <span className="num">{throttle.cpu.current_mhz} / {throttle.cpu.max_mhz} MHz</span> : 'unavailable'}</div>
            </div>
            {throttle?.cpu?.available && (
              <span className={`sec-badge ${throttle.cpu.limited ? 'badge-danger' : 'badge-ok'}`}>
                {throttle.cpu.limited ? `limited → ${throttle.cpu.limit_mhz} MHz cap` : 'not limited'}
              </span>
            )}
          </div>
          <div className="sec-item">
            <span className="sec-icon"><CircuitBoard size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">GPU</div>
              <div className="sec-desc">{throttle?.gpu?.available ? 'NVML throttle reasons' : 'NVML unavailable (non-NVIDIA or old driver)'}</div>
            </div>
            {throttle?.gpu?.available && (
              (throttle.gpu.reasons?.filter((r) => r !== 'GPU idle').length ?? 0) === 0 ? (
                <span className="sec-badge badge-ok">not throttling</span>
              ) : (
                <span className="hw-badges">
                  {throttle.gpu.reasons!.map((r) => (
                    <span key={r} className={`sec-badge ${/(thermal|power|slowdown)/i.test(r) ? 'badge-danger' : 'badge-neutral'}`}>{r}</span>
                  ))}
                </span>
              )
            )}
          </div>
          <p className="hw-para">Whether thermal or power limits hold the CPU/GPU below rated clocks — measure this first on a thermally-constrained laptop. Read-only.</p>
        </div>

        <div className="card">
          <div className="card-title"><CircuitBoard aria-hidden strokeWidth={1.75} />Safe envelope {profiles?.ok && <span className="sec-badge badge-ok hw-tag">hardware-scanned</span>}</div>
          {!profiles && profilesError ? <LoadFailed what="the GPU envelope" onRetry={refreshProfiles} busy={profilesLoading} />
            : !profiles ? <div className="empty">Scanning hardware…</div>
            : !profiles.ok ? <div className="hw-para">{profiles.error ?? 'GPU scan failed.'}</div> : (
            <dl className="hw-spec">
              {profiles.gpu_name && <div><dt>GPU</dt><dd>{profiles.gpu_name}{profiles.gpu_vram ? ` · ${Number(profiles.gpu_vram) || 0} GB VRAM` : ''}</dd></div>}
              {profiles.power_limit_min != null && profiles.power_limit_max != null && <div><dt>Power limit range</dt><dd className="num">{profiles.power_limit_min}–{profiles.power_limit_max} W</dd></div>}
              {profiles.core_clock_max != null && <div><dt>Max core clock</dt><dd className="num">{profiles.core_clock_max} MHz</dd></div>}
              {profiles.mem_clock_max != null && <div><dt>Max memory clock</dt><dd className="num">{profiles.mem_clock_max} MHz</dd></div>}
            </dl>
          )}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title"><Layers aria-hidden strokeWidth={1.75} />
          Safe profiles
          <button type="button" className="btn btn-quiet" onClick={() => {
            if (stockPower === null) { showNotif('Stock power limit unknown — run a profile scan first', '⚠'); return; }
            showConfirm('Reset to stock?', 'Clears all clock offsets (core +0 / memory +0) and restores the stock power limit.', () => void applyLimits(null, 'Stock', 0, 0, stockPower));
          }}><RotateCcw aria-hidden strokeWidth={1.75} /> Reset to stock</button>
        </div>
        {!profiles && profilesError ? <LoadFailed what="the safe profiles" onRetry={refreshProfiles} busy={profilesLoading} />
          : !profiles?.ok ? <div className="empty">{profiles?.error ?? 'Scanning hardware…'}</div>
          : (profiles.profiles ?? []).map((p) => (
            <div className="sec-item" key={p.id}>
              <span className="sec-icon"><Layers size={16} strokeWidth={1.75} aria-hidden /></span>
              <div className="sec-text">
                <div className="sec-name">
                  {p.name}
                  {p.id === activeId && <span className="sec-badge badge-ok">active</span>}
                </div>
                <div className="sec-desc">{p.desc}</div>
              </div>
              <span className="num hw-mono-meta">core {signed(p.core_offset)} · mem {signed(p.mem_offset)} · {p.power_limit} W</span>
              <button type="button" className="btn btn-ghost" onClick={() => confirmApply(p)}>{p.id === activeId ? 'Re-apply' : 'Apply'}</button>
            </div>
          ))}
        <p className="hw-para">Generated from your GPU's scanned limits and hard-clamped in the backend: worst case is reduced performance, never damage. Resets to stock on reboot.</p>
      </div>

      <ProofRun lever="overclock" label="Overclock" />

      <div className="card mb8">
        <div className="card-title"><Gauge aria-hidden strokeWidth={1.75} />
          Precision overclocking
          <span className={`sec-badge ${precisionBadge ? 'badge-ok' : 'badge-neutral'} hw-title-end`}>{precisionBadge ?? 'inactive'}</span>
        </div>
        <p className="hw-para hw-para-top">Manual offsets inside the same hard-clamped envelope. Clock offsets and power limit only; resets to stock on reboot.</p>
        <div className="hw-sliders">
          <label className="hw-slider">
            <span className="hw-slider-k">Core clock offset</span>
            <span className="hw-slider-v num">{signed(core)} MHz</span>
            <input type="range" min={coreMin} max={env.coreCap} step={5} value={core} onChange={(e) => setCore(Number(e.target.value))} />
          </label>
          <label className="hw-slider">
            <span className="hw-slider-k">Memory clock offset</span>
            <span className="hw-slider-v num">{signed(mem)} MHz</span>
            <input type="range" min={memMin} max={env.memCap} step={10} value={mem} onChange={(e) => setMem(Number(e.target.value))} />
          </label>
          <label className="hw-slider">
            <span className="hw-slider-k">Power limit</span>
            <span className="hw-slider-v num">{pwr === null ? '—' : `${pwr} W`}</span>
            <input type="range" min={pwrSliderMin} max={pwrSliderMax} step={5} value={pwr ?? pwrSliderMax} disabled={pwr === null} onChange={(e) => setPwr(Number(e.target.value))} />
          </label>
        </div>
        <div className="btn-row">
          <button type="button" className="btn btn-primary" disabled={!envelopeKnown} title={envelopeKnown ? undefined : 'Available once the GPU envelope has been scanned'} onClick={precisionConfirm}>Apply precision settings</button>
          <button type="button" className="btn btn-ghost" onClick={() => void precisionReset()}><RotateCcw aria-hidden strokeWidth={1.75} /> Reset GPU to defaults</button>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title"><Cpu aria-hidden strokeWidth={1.75} />CPU performance {cpu?.cpu_name && <span className="meta">{cpu.cpu_name}</span>}</div>
        <p className="hw-para hw-para-top">
          The software-safe slice of CPU tuning (Windows power plan). Multiplier and voltage need BIOS — software vcore tools
          use kernel drivers that break anti-cheat.
        </p>
        <div className="hw-fields hw-fields-inline">
          <label className="hw-field">
            <span>Boost mode</span>
            <select value={boost} onChange={(e) => setBoost(Number(e.target.value))}>
              <option value={0}>Disabled (cool &amp; quiet)</option>
              <option value={1}>Enabled (default)</option>
              <option value={2}>Aggressive (max clocks)</option>
            </select>
          </label>
          <label className="hw-field hw-field-num">
            <span>Max processor state (%)</span>
            <input type="number" min={50} max={100} value={maxState} onChange={(e) => setMaxState(Number(e.target.value))} />
          </label>
          <button type="button" className="btn btn-ghost" onClick={() => void cpuApply()}>Apply CPU plan</button>
          <span className="hw-mono-meta num">{cpuState}</span>
        </div>
      </div>

      <div className="grid2 mb8">
        <div className="card">
          <div className="card-title"><Fan aria-hidden strokeWidth={1.75} />Fan control {fan?.supported && <span className="meta">{fan.coolers} cooler(s)</span>}</div>
          {fan?.supported ? (
            <>
              <div className="sec-item">
                <span className="sec-icon"><Fan size={16} strokeWidth={1.75} aria-hidden /></span>
                <div className="sec-text">
                  <div className="sec-name">Current mode</div>
                  <div className="sec-desc">Manual speed is floored at 30% so airflow never stops. Auto is also restored on reboot.</div>
                </div>
                <span className={`sec-badge ${fan.manual ? 'badge-blue' : 'badge-neutral'}`}>{fan.manual ? `manual ${fan.level}%` : 'auto (driver curve)'}</span>
              </div>
              <label className="hw-slider hw-slider-pad">
                <span className="hw-slider-k">Fan speed</span>
                <span className="hw-slider-v num">{fanPct}%</span>
                <input type="range" min={30} max={100} value={fanPct} onChange={(e) => setFanPct(Number(e.target.value))} />
              </label>
              <div className="btn-row">
                <button type="button" className="btn btn-ghost" onClick={() => void setFan(fanPct)}>Pin fan speed</button>
                <button type="button" className="btn btn-quiet" onClick={() => void setFan(null)}><RotateCcw aria-hidden strokeWidth={1.75} /> Auto (driver curve)</button>
              </div>
            </>
          ) : (
            !fan && fanError
              ? <LoadFailed what="fan control status" onRetry={refreshFan} busy={fanLoading} />
              : <div className="hw-para">{fan?.error ?? 'Probing fan API…'}</div>
          )}
        </div>

        <div className="card">
          <div className="card-title"><History aria-hidden strokeWidth={1.75} />Restore and rollback</div>
          <p className="hw-para hw-para-top">
            GPU settings already revert on reboot. Before a tuning session, create a System Restore point (covers registry and
            power-plan changes too) and roll back any time.
          </p>
          <div className="btn-row">
            <button type="button" className="btn btn-ghost" disabled={restoreBusy} onClick={() => void restoreCreate()}><Save aria-hidden strokeWidth={1.75} /> {restoreBusy ? 'Creating… (~30 s)' : 'Create restore point'}</button>
            <button type="button" className="btn btn-quiet" onClick={() => void invoke<{ ok: boolean; msg?: string; error?: string }>('open_system_restore').then((r) => showNotif(r?.ok ? r.msg ?? 'System Restore opened' : r?.error ?? 'Could not open System Restore', r?.ok ? '↩' : '✕'))}><History aria-hidden strokeWidth={1.75} /> Open System Restore</button>
          </div>
        </div>
      </div>
    </>
  );
}
