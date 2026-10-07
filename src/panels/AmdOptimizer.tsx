// AMD Optimizer — Ryzen/Radeon counterpart to the NVIDIA panel (amd.rs).
// Three tabs:
//  • Processor: dual-CCD X3D V-Cache optimizer health + AMD's recommended setup,
//    the undocumented-but-reversible amd3dvcache CCD preference, power-plan
//    health repairs, and the core-parking switch (guarded on dual-CCD X3D).
//  • Graphics: ULPS (labelled honestly as a multi-GPU / wake fix), Resizable BAR
//    state from PnP resources, and plain-text Adrenalin guidance with a link to
//    AMD Software — GridLock doesn't bind ADLX (licence) or write UMD keys.
//  • Checks: advise-only readouts (Zen branch-prediction update, EXPO/XMP,
//    Memory Integrity, chipset driver) plus BCD timer-override removal.
// Every change is captured to Restore Points first. No kernel drivers, no MSRs,
// no voltage — anti-cheat safe.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { useCapabilities } from '../capabilities';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';
import { Seg, Switch, type SegOption } from '../components/Controls';
import type { AmdActionResult, AmdChecks, AmdCpuStatus, AmdGpuStatus, AmdVcacheCheck } from '../types';
import {
  Ban, CircuitBoard, ClipboardCheck, Cpu, ExternalLink, Gauge, Info, Layers, MemoryStick,
  Plus, RefreshCw, ShieldCheck, SlidersHorizontal, Trash2, TriangleAlert, Wrench,
} from 'lucide-react';

type Tab = 'cpu' | 'gpu' | 'checks';

interface ParkingStatus {
  ok: boolean;
  min_unparked_pct?: number;
  parking_disabled?: boolean;
  error?: string;
}

const ZEN_LABEL: Record<number, string> = { 1: 'Zen / Zen+', 2: 'Zen 2', 3: 'Zen 3', 4: 'Zen 4', 5: 'Zen 5' };
const X3D_LABEL: Record<string, string> = {
  none: 'no 3D V-Cache',
  single_ccd: 'X3D, single CCD',
  dual_ccd: 'X3D, dual CCD (V-Cache on one)',
  dual_cache: 'X3D, V-Cache on both CCDs',
};

function report(tag: string, what: string, r: AmdActionResult | undefined, okMsg?: string): boolean {
  if (r?.ok) {
    const m = r.msg || okMsg || 'Done';
    showNotif(m, '✓');
    addAudit(tag, `${what}: ${m}`, 'ok');
    return true;
  }
  const e = r?.error || `${what} failed`;
  showNotif(e, '✕');
  addAudit(tag, `${what}: ${e}`, 'warn');
  return false;
}

function CheckBadge({ ok, text }: { ok: boolean | null; text?: string }) {
  const cls = ok === true ? 'badge-ok' : ok === false ? 'badge-danger' : 'badge-neutral';
  return <span className={`sec-badge ${cls}`}>{text ?? (ok === true ? 'ok' : ok === false ? 'needs fixing' : 'unknown')}</span>;
}

// ── Adrenalin guidance (plain text; verdicts from the research notes) ──
const ADRENALIN: { name: string; verdict: string; tone: 'ok' | 'warn' | 'neutral'; text: string }[] = [
  { name: 'Radeon Anti-Lag', verdict: 'turn on', tone: 'ok', text: 'Stops the CPU queueing frames ahead of the GPU. Helps only when the GPU is the bottleneck: reviews measured roughly 3–8 ms less latency above 120 fps and more at 60–90 fps; close to nothing when CPU-bound.' },
  { name: 'Anti-Lag 2', verdict: 'in-game', tone: 'ok', text: 'Built into supported games (CS2 and many shooters) and switched on in the game’s own settings. Where a game offers it, it beats the driver-level Anti-Lag.' },
  { name: 'FreeSync', verdict: 'turn on', tone: 'ok', text: 'Variable refresh plus a frame cap a few fps below the refresh rate gives the lowest-latency tear-free result.' },
  { name: 'Enhanced Sync', verdict: 'off with FreeSync', tone: 'warn', text: 'AMD published no frame-time data for it, and users report stutter alongside FreeSync. With a FreeSync display, use FreeSync plus a cap instead.' },
  { name: 'Wait for Vertical Refresh', verdict: 'app decides', tone: 'neutral', text: 'Leave it on “Off, unless application specifies”. “Always on” adds the usual V-Sync queue latency to every game.' },
  { name: 'Radeon Chill', verdict: 'optional cap', tone: 'neutral', text: 'Limits frames before they are submitted, so the queue stays short. Setting min = max a few fps under your refresh rate makes it a low-latency frame cap.' },
  { name: 'Radeon Boost', verdict: 'personal choice', tone: 'neutral', text: 'Drops resolution while the mouse moves fast. Gains vary a lot between games and the image visibly softens during motion.' },
  { name: 'AFMF / HYPR-RX', verdict: 'off for competitive', tone: 'warn', text: 'Driver frame generation (AFMF, also switched on by HYPR-RX) raises the frame counter but adds latency. Use Anti-Lag on its own for competitive play.' },
  { name: 'Image Sharpening (RIS)', verdict: 'personal choice', tone: 'neutral', text: 'A visual preference costing roughly 1–2% fps; no effect on latency.' },
  { name: 'Shader Cache', verdict: 'leave default', tone: 'neutral', text: 'Keep it on “AMD optimized”. Resetting it only helps a corrupted cache, and the next few game launches will stutter while it rebuilds.' },
  { name: 'Tessellation, texture filtering, surface format', verdict: 'leave default', tone: 'neutral', text: 'These mattered on old GCN cards; on RDNA there is no measured benefit from changing them.' },
];

// Commonly circulated tweaks GridLock refuses to ship, and why.
const REFUSED: { name: string; why: string }[] = [
  { name: 'PP_SclkDeepSleepDisable', why: 'Only forum claims of less stutter; no controlled frame-time data. Raises idle power and heat.' },
  { name: 'StutterMode / PP_MCLKStutterModeThreshold', why: 'A memory power-saving feature with a misleading name. Users report black screens after reboot, even in Safe Mode.' },
  { name: 'DisableDMACopy, EnableUlps_NA', why: 'No documented function and no measurement found.' },
  { name: 'KMD_EnableComputePreemption = 0', why: 'Preemption keeps Windows responsive and prevents driver timeouts; turning it off risks hangs.' },
  { name: 'PowerPlay tables (MorePowerTool)', why: 'Clock and voltage modification — outside GridLock’s no-overclock policy.' },
  { name: 'Direct edits of Adrenalin’s UMD keys or profile files', why: 'Undocumented, change between driver releases and get overwritten by Adrenalin; a bad binary value can corrupt the profile.' },
  { name: 'Anti-Lag+ style injection', why: 'AMD’s own Anti-Lag+ injected into game DLLs and got CS2 players VAC-banned before AMD pulled it. GridLock never touches game processes.' },
  { name: 'WinRing0 / SMU drivers (CPU temp, PBO, Curve Optimizer)', why: 'Need a kernel driver. Defender flags WinRing0 as a vulnerable driver and anti-cheats block it. Set PBO and Curve Optimizer in the BIOS instead.' },
];

export function AmdOptimizer() {
  const caps = useCapabilities();
  const [tab, setTab] = useState<Tab>('cpu');
  const [cpu, setCpu] = useState<AmdCpuStatus | undefined>();
  const [cpuLoading, setCpuLoading] = useState(false);
  const [parking, setParking] = useState<ParkingStatus | undefined>();
  const [busy, setBusy] = useState<string | null>(null);
  const [exe, setExe] = useState('');
  const [checks, setChecks] = useState<AmdChecks | undefined>();
  const [gpu, setGpu] = useState<AmdGpuStatus | undefined>();

  const refreshCpu = useCallback(() => {
    setCpuLoading(true);
    void invoke<ParkingStatus>('core_parking_status').then((r) => setParking(r ?? { ok: false }));
    void invoke<AmdCpuStatus>('amd_cpu_status').then((r) => setCpu(r)).finally(() => setCpuLoading(false));
  }, []);
  const refreshChecks = useCallback(() => { void invoke<AmdChecks>('amd_checks').then(setChecks); }, []);
  const refreshGpu = useCallback(() => { void invoke<AmdGpuStatus>('amd_gpu_status').then(setGpu); }, []);

  useEffect(refreshCpu, [refreshCpu]);
  useEffect(() => { if (tab === 'checks' && !checks) refreshChecks(); }, [tab, checks, refreshChecks]);
  useEffect(() => { if (tab === 'gpu' && !gpu) refreshGpu(); }, [tab, gpu, refreshGpu]);

  async function run(id: string, fn: () => Promise<void>) {
    setBusy(id);
    try { await fn(); } finally { setBusy(null); }
  }

  const dualX3d = (cpu?.x3d ?? caps?.cpu_x3d) === 'dual_ccd';
  const showCpu = !caps || caps.cpu_is_amd; // fail-open until caps resolve
  const showGpu = !caps || caps.has_amd;

  // ── Core parking (existing lever, now X3D-guarded) ──
  async function setPark(disable: boolean, force = false) {
    const res = await invoke<AmdActionResult>('set_core_parking', { disable, force });
    if (res?.x3d_blocked) {
      showConfirm(
        'Disable core parking on a dual-CCD X3D CPU?',
        'AMD’s 3D V-Cache optimizer keeps games on the V-Cache CCD by parking the other CCD. With parking disabled it can’t, and cache-sensitive games can lose double-digit performance. AMD recommends leaving parking on with the Balanced plan. Disable it anyway?',
        () => { void run('park', () => setPark(true, true)); },
        undefined,
        { confirmLabel: 'Disable anyway', cancelLabel: 'Keep parking on' },
      );
      return;
    }
    report('AMD', 'core parking', res, disable ? 'Core parking disabled — all cores stay awake' : 'Core parking returned to Windows control');
    refreshCpu();
  }

  async function applyRecommended() {
    const r = await invoke<AmdActionResult>('amd_x3d_apply_recommended');
    if (r?.steps?.length === 0 && r.ok) showNotif('Everything AMD recommends was already in place', '✓');
    else report('AMD', 'X3D recommended setup', r, 'AMD-recommended setup applied');
    for (const s of r?.steps ?? []) addAudit('AMD', `X3D setup · ${s.step}: ${s.msg}`, s.ok ? 'ok' : 'warn');
    if (r?.game_bar_missing) showNotif('Xbox Game Bar is still missing — install it from the Microsoft Store', '⚠');
    refreshCpu();
  }

  async function repair(id: string) {
    report('AMD', `power repair (${id})`, await invoke<AmdActionResult>('amd_power_repair', { id }));
    refreshCpu();
  }

  async function open(target: 'radeon' | 'gamebar_store' | 'gamemode_settings') {
    const r = await invoke<AmdActionResult>('amd_open', { target });
    if (!r?.ok) showNotif(r?.error || 'Couldn’t open it', '✕');
  }

  async function setDefaultType(preferCache: boolean) {
    report('AMD', 'V-Cache default preference', await invoke<AmdActionResult>('amd_vcache_set_default', { preferCache }),
      preferCache ? 'Cache CCD preferred for all apps (can take a few minutes)' : 'Frequency CCD preferred (AMD default)');
    refreshCpu();
  }

  async function addApp() {
    const r = await invoke<AmdActionResult>('amd_vcache_app_add', { exe });
    if (report('AMD', `V-Cache preference for ${exe}`, r, `${exe} will prefer the V-Cache CCD (can take a few minutes)`)) setExe('');
    refreshCpu();
  }

  async function removeApp(keyName: string) {
    report('AMD', `remove V-Cache preference ${keyName}`, await invoke<AmdActionResult>('amd_vcache_app_remove', { keyName }), 'Preference removed');
    refreshCpu();
  }

  function removeBcd(element: string) {
    showConfirm(
      `Remove ${element} from the boot settings?`,
      `This deletes the ${element} override so Windows goes back to its default timer, which is the right one on Ryzen. GridLock checks BitLocker first and refuses if it is protecting the system drive. The old value is saved to Restore Points. Takes effect after a restart.`,
      () => {
        void run(`bcd-${element}`, async () => {
          report('AMD', `BCD ${element}`, await invoke<AmdActionResult>('amd_bcd_remove', { element }));
          refreshChecks();
        });
      },
      undefined,
      { confirmLabel: 'Remove' },
    );
  }

  // ULPS lever only exists when the backend found EnableUlps on the AMD
  // adapter's driver key (S11: hide, never create it speculatively).
  const ulps = caps?.amd_ulps;
  const ulpsTweaks: RegTweak[] = ulps
    ? [{
        id: 'amd-ulps',
        name: 'Disable ULPS (Ultra-Low Power State)',
        desc: 'A fix, not a speed-up: stops the driver putting an idle Radeon into its deepest sleep. Use it if a second card misbehaves in a multi-GPU setup, or the screen stays black when the PC wakes. No measured latency or fps gain on a single GPU, and idle power rises slightly. Needs a restart.',
        key: ulps.key,
        value_name: 'EnableUlps',
        on: { value: '0', kind: 'dword' },
        off: { value: '1', kind: 'dword' },
        reboot: true,
      }]
    : [];

  const tabs: SegOption<Tab>[] = [
    { id: 'cpu', label: 'Processor', icon: Cpu },
    { id: 'gpu', label: 'Graphics', icon: CircuitBoard },
    { id: 'checks', label: 'Checks', icon: ClipboardCheck },
  ];

  const parkOff = !!parking?.ok && !!parking.parking_disabled;
  const parkText = !parking ? '…' : !parking.ok ? 'unknown' : parking.parking_disabled ? 'parking off' : `${parking.min_unparked_pct}% floor`;
  const vc = cpu?.vcache;
  const vcFailing = (vc?.checks ?? []).filter((c) => c.ok === false);
  const power = cpu?.power;

  return (
    <>
      <div className="page-header">
        <div className="page-title">AMD Optimizer</div>
        <div className="page-sub">Ryzen and Radeon checks, fixes and guidance. Every change is captured to Restore Points first.</div>
        <div className="page-actions">
          <button type="button" className="btn btn-ghost" disabled={cpuLoading}
            onClick={() => { refreshCpu(); if (checks) refreshChecks(); if (gpu) refreshGpu(); }}>
            <RefreshCw aria-hidden strokeWidth={1.75} /> Re-check
          </button>
        </div>
      </div>

      {caps && !caps.cpu_is_amd && !caps.has_amd && (
        <div className="alert alert-info">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div><b>No AMD hardware detected.</b> These checks apply to Ryzen CPUs and Radeon GPUs only — nothing here would affect this machine.</div>
        </div>
      )}

      {dualX3d && vcFailing.length > 0 && (
        <div className="alert alert-danger">
          <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            <b>AMD’s 3D V-Cache setup needs attention.</b> {vcFailing.map((c) => c.label).join(', ')}. On a dual-CCD X3D CPU
            this can stop games running on the V-Cache CCD. Open <b>Processor</b> and use <b>Apply AMD-recommended setup</b>.
          </div>
        </div>
      )}

      <Seg label="AMD Optimizer sections" options={tabs} value={tab} onChange={setTab} />

      {tab === 'cpu' && (
        <>
          {showCpu && cpu && (
            <div className="stat-strip" aria-label="Processor identification">
              <div className="stat"><div className="stat-k"><span>Processor</span></div><div className="stat-sub mono">{cpu.cpu_name || 'unknown'}</div></div>
              <div className="stat"><div className="stat-k"><span>Architecture</span></div><div className="stat-sub mono">{cpu.zen ? ZEN_LABEL[cpu.zen] : 'unknown'}</div></div>
              <div className="stat"><div className="stat-k"><span>3D V-Cache</span></div><div className="stat-sub mono">{X3D_LABEL[cpu.x3d] ?? cpu.x3d}</div></div>
              <div className="stat"><div className="stat-k"><span>Chipset driver</span></div><div className="stat-sub mono">{cpu.chipset_version ?? 'not found'}</div></div>
            </div>
          )}

          {dualX3d && vc && (
            <div className="card mb8">
              <div className="card-title"><Layers aria-hidden strokeWidth={1.75} />3D V-Cache optimizer
                <div className="card-actions">
                  <button type="button" className="btn btn-primary" disabled={busy !== null} onClick={() => void run('rec', applyRecommended)}
                    title="Balanced plan, core parking allowed, Game Mode on, optimizer service running. Each change is captured to Restore Points.">
                    <Wrench aria-hidden strokeWidth={1.75} /> {busy === 'rec' ? 'Applying…' : 'Apply AMD-recommended setup'}
                  </button>
                </div>
              </div>
              <div className="opt-card-sub">
                On dual-CCD X3D parts, AMD’s driver parks the frequency CCD while a game runs so the game stays on the V-Cache CCD.
                That needs the chipset driver, the Balanced plan with parking allowed, Game Mode, and Xbox Game Bar (which tells
                Windows a game is running). Turning off Game Bar’s <i>recording</i> is fine; uninstalling Game Bar is not.
              </div>
              {vc.checks.map((c: AmdVcacheCheck) => (
                <div className="sec-item" key={c.id}>
                  <div className="sec-text">
                    <div className="sec-name">{c.label}</div>
                    <div className="sec-desc">{c.value ?? 'unknown'}{c.ok === false && c.fix ? ` — ${c.fix}` : ''}</div>
                  </div>
                  {c.id === 'service' && vc.service === 'stopped' && (
                    <button type="button" className="btn btn-ghost" disabled={busy !== null}
                      onClick={() => void run('svc', async () => { report('AMD', 'start V-Cache service', await invoke<AmdActionResult>('amd_vcache_start_service')); refreshCpu(); })}>
                      Start
                    </button>
                  )}
                  {c.id === 'gamebar' && c.ok === false && (
                    <button type="button" className="btn btn-ghost" onClick={() => void open('gamebar_store')}><ExternalLink aria-hidden strokeWidth={1.75} /> Store</button>
                  )}
                  {c.id === 'gamemode' && (
                    <button type="button" className="btn btn-quiet" onClick={() => void open('gamemode_settings')} title="Open Windows Game Mode settings">Settings</button>
                  )}
                  <CheckBadge ok={c.ok} />
                </div>
              ))}
            </div>
          )}

          {dualX3d && vc?.prefs_available && (
            <div className="card mb8">
              <div className="card-title"><SlidersHorizontal aria-hidden strokeWidth={1.75} />V-Cache CCD preference<span className="meta">undocumented AMD interface</span></div>
              <div className="opt-card-sub">
                AMD’s driver reads these preferences from <code>Services\amd3dvcache\Preferences</code>. They aren’t documented by AMD
                and may change with a chipset update; the driver can take a few minutes to notice a change. Needs administrator.
              </div>
              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Prefer the V-Cache CCD for every app</div>
                  <div className="sec-desc">Off is AMD’s default (frequency CCD first; games are moved by Game Bar detection). On sends everything to the cache CCD, which can slow down apps that like high clocks.</div>
                </div>
                <span className={`sec-badge ${vc.default_type === 1 ? 'badge-ok' : 'badge-neutral'}`}>{vc.default_type === 1 ? 'cache ccd' : vc.default_type === 0 ? 'frequency ccd' : 'not set'}</span>
                <Switch label="Prefer the V-Cache CCD for every app" checked={vc.default_type === 1} disabled={busy !== null}
                  onChange={(next) => void run('dt', () => setDefaultType(next))} />
              </div>
              {vc.apps.map((a) => (
                <div className="sec-item" key={a.key_name}>
                  <div className="sec-text">
                    <div className="sec-name mono">{a.ends_with ?? a.key_name}</div>
                    <div className="sec-desc">{a.type === 1 ? 'prefers the V-Cache CCD' : a.type === 0 ? 'prefers the frequency CCD' : 'no preference set'}{a.gridlock ? '' : ' · added outside GridLock'}</div>
                  </div>
                  {a.gridlock && (
                    <button type="button" className="btn btn-quiet" disabled={busy !== null} aria-label={`Remove ${a.ends_with ?? a.key_name}`}
                      onClick={() => void run(`rm-${a.key_name}`, () => removeApp(a.key_name))}>
                      <Trash2 aria-hidden strokeWidth={1.75} /> Remove
                    </button>
                  )}
                </div>
              ))}
              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Add a game</div>
                  <div className="sec-desc">The game’s file name only, e.g. <span className="mono">cs2.exe</span>. Removing it later deletes the entry.</div>
                </div>
                <input type="text" value={exe} placeholder="game.exe" aria-label="Game executable name" maxLength={64}
                  onChange={(e) => setExe(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && exe.trim()) void run('add', addApp); }} />
                <button type="button" className="btn btn-ghost" disabled={busy !== null || !exe.trim()} onClick={() => void run('add', addApp)}>
                  <Plus aria-hidden strokeWidth={1.75} /> Add
                </button>
              </div>
            </div>
          )}

          {showCpu && (
            <div className="card mb8">
              <div className="card-title"><Gauge aria-hidden strokeWidth={1.75} />Power plan health
                <span className="meta">{power?.ok ? power.scheme_name || power.scheme_guid : power ? 'unreadable' : '…'}</span>
              </div>
              {power && !power.ok && <div className="opt-note opt-warn">{power.error}</div>}
              {power?.ok && (power.issues ?? []).length === 0 && (
                <div className="opt-note opt-ok">
                  No problems found: boost is {power.boost_mode === 0 ? 'off' : 'on'}, processor idle states are {power.idle_disabled ? 'disabled' : 'enabled'}
                  {dualX3d ? ', and core parking is allowed' : ''}.
                </div>
              )}
              {(power?.issues ?? []).map((i) => (
                <div className="sec-item" key={`${i.id}-${i.title}`}>
                  <div className="sec-text">
                    <div className="sec-name">{i.title}</div>
                    <div className="sec-desc">{i.detail}</div>
                  </div>
                  <span className={`sec-badge ${i.severity === 'bad' ? 'badge-danger' : 'badge-warn'}`}>{i.severity === 'bad' ? 'problem' : 'advice'}</span>
                  <button type="button" className="btn btn-ghost" disabled={busy !== null} onClick={() => void run(`rep-${i.id}`, () => repair(i.id))}>
                    {i.id === 'balanced' ? 'Switch to Balanced' : 'Repair'}
                  </button>
                </div>
              ))}
            </div>
          )}

          {showCpu && (
            <div className="card mb8">
              <div className="card-title"><Cpu aria-hidden strokeWidth={1.75} />Core parking</div>
              {dualX3d && (
                <div className="alert alert-warn opt-inset-alert">
                  <span className="alert-icon"><TriangleAlert size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div><b>Leave this off on your CPU.</b> AMD’s V-Cache optimizer needs core parking to keep games on the V-Cache CCD.</div>
                </div>
              )}
              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Keep all cores unparked</div>
                  <div className="sec-desc">
                    Stops Windows parking cores between frames — can steady 1% lows on single-CCD and non-X3D Ryzen parts. Documented
                    power-plan setting (no driver, no MSR); the original value is captured to Restore Points first.
                    {parking && !parking.ok ? ` (${parking.error || 'Status unavailable on this scheme.'})` : ''}
                  </div>
                </div>
                <span className={`sec-badge ${parkOff ? (dualX3d ? 'badge-danger' : 'badge-ok') : 'badge-neutral'} hw-state`} aria-hidden>{busy === 'park' ? 'saving' : parkText}</span>
                <Switch
                  label={`Keep all cores unparked: ${parkText}`}
                  checked={parkOff}
                  disabled={busy !== null || parking === undefined}
                  onChange={(next) => void run('park', () => setPark(next))}
                />
              </div>
            </div>
          )}
        </>
      )}

      {tab === 'gpu' && (
        <>
          {showGpu && (
            <div className="card mb8">
              <div className="card-title"><CircuitBoard aria-hidden strokeWidth={1.75} />Radeon driver</div>
              {ulpsTweaks.length > 0 ? (
                <TweakRows tweaks={ulpsTweaks} auditTag="AMD" />
              ) : (
                <p className="hw-para hw-para-flush">
                  This driver doesn’t expose ULPS (normal for single-GPU systems), and GridLock ships no other Radeon registry
                  tweaks — none has measured evidence behind it. See the list below for why.
                </p>
              )}
            </div>
          )}

          <div className="card mb8">
            <div className="card-title"><MemoryStick aria-hidden strokeWidth={1.75} />Resizable BAR / Smart Access Memory</div>
            <div className="opt-card-sub">
              Worth a few percent on average in reviews, up to ~20% in some games. Read from the GPU’s allocated memory range (what
              Device Manager shows), so it works for any vendor. To turn it on: BIOS → Above 4G Decoding and Re-Size BAR on, CSM off.
            </div>
            {!gpu ? <div className="opt-note" role="status">Reading GPU resources…</div>
              : gpu.gpus.length === 0 ? <div className="opt-note">No discrete GPU found.</div>
              : gpu.gpus.map((g) => (
                <div className="sec-item" key={g.name}>
                  <div className="sec-text">
                    <div className="sec-name">{g.name}</div>
                    <div className="sec-desc">{g.largest_bar_mib != null ? `largest memory window ${g.largest_bar_mib >= 1024 ? `${(g.largest_bar_mib / 1024).toFixed(0)} GB` : `${g.largest_bar_mib} MB`}` : 'couldn’t read the allocated resources'}</div>
                  </div>
                  <CheckBadge ok={g.rebar === 'on' ? true : g.rebar === 'off' ? false : null} text={g.rebar === 'on' ? 'on' : g.rebar === 'off' ? 'off' : 'unknown'} />
                </div>
              ))}
          </div>

          {showGpu && (
            <div className="card mb8">
              <div className="card-title"><SlidersHorizontal aria-hidden strokeWidth={1.75} />Adrenalin settings that matter
                {gpu?.radeon_software && (
                  <button type="button" className="btn btn-ghost" onClick={() => void open('radeon')}><ExternalLink aria-hidden strokeWidth={1.75} /> Open AMD Software</button>
                )}
              </div>
              <div className="opt-card-sub">
                Set these in AMD Software (Gaming → Graphics). GridLock doesn’t change them itself: AMD’s settings SDK (ADLX) has a
                licence that doesn’t fit an open-source app, and writing Adrenalin’s registry values directly is unreliable.
              </div>
              {ADRENALIN.map((a) => (
                <div className="sec-item" key={a.name}>
                  <div className="sec-text">
                    <div className="sec-name">{a.name}</div>
                    <div className="sec-desc">{a.text}</div>
                  </div>
                  <span className={`sec-badge ${a.tone === 'ok' ? 'badge-ok' : a.tone === 'warn' ? 'badge-warn' : 'badge-neutral'}`}>{a.verdict}</span>
                </div>
              ))}
            </div>
          )}

          <div className="card mb8">
            <div className="card-title"><Ban aria-hidden strokeWidth={1.75} />Not shipped on purpose</div>
            {REFUSED.map((r) => (
              <div className="sec-item" key={r.name}>
                <div className="sec-text">
                  <div className="sec-name mono">{r.name}</div>
                  <div className="sec-desc">{r.why}</div>
                </div>
              </div>
            ))}
          </div>
        </>
      )}

      {tab === 'checks' && (
        <div className="card mb8">
          <div className="card-title"><ClipboardCheck aria-hidden strokeWidth={1.75} />Windows and firmware checks<span className="meta">read-only unless noted</span></div>
          {!checks ? <div className="opt-note" role="status">Checking…</div> : (
            <>
              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Ryzen branch-prediction update (Windows 11 24H2 / KB5041587)</div>
                  <div className="sec-desc">
                    {checks.branch_fix === 'present' && `Installed (build ${checks.os_build}.${checks.os_ubr}).`}
                    {checks.branch_fix === 'missing' && `Build ${checks.os_build}.${checks.os_ubr} doesn’t have it. Update Windows 11 — reviewers measured single- to low-double-digit % gains in some games on Zen 3–5.`}
                    {checks.branch_fix === 'win10' && 'This scheduler fix shipped for Windows 11 (23H2 and 24H2); Windows 10 doesn’t get it.'}
                    {checks.branch_fix === 'not_applicable' && (checks.zen ? 'Only affects Zen 3 and newer.' : 'Couldn’t identify a Zen 3+ Ryzen CPU.')}
                  </div>
                </div>
                <CheckBadge ok={checks.branch_fix === 'present' ? true : checks.branch_fix === 'missing' || checks.branch_fix === 'win10' ? false : null}
                  text={checks.branch_fix === 'present' ? 'installed' : checks.branch_fix === 'missing' ? 'missing' : checks.branch_fix === 'win10' ? 'windows 10' : 'n/a'} />
              </div>

              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Memory speed (EXPO / XMP)</div>
                  <div className="sec-desc">
                    {checks.memory.modules.length > 0
                      ? `${checks.memory.modules.length} module(s), running at ${[...new Set(checks.memory.modules.map((m) => m.configured))].join('/')} MT/s (rated JEDEC ${[...new Set(checks.memory.modules.map((m) => m.rated))].join('/')}). `
                      : 'Memory speeds couldn’t be read. '}
                    {checks.memory.verdict === 'likely_off' && 'That is a JEDEC base speed — EXPO/XMP is probably off. Enable it in the BIOS; Ryzen 1% lows depend heavily on memory speed (DDR5-6000 is the usual Zen 4/5 target).'}
                    {checks.memory.verdict === 'on' && 'An EXPO/XMP profile is active.'}
                    {checks.memory.verdict === 'ok' && 'Above JEDEC base speeds.'}
                  </div>
                </div>
                <CheckBadge ok={checks.memory.verdict === 'on' || checks.memory.verdict === 'ok' ? true : checks.memory.verdict === 'likely_off' ? false : null}
                  text={checks.memory.verdict === 'likely_off' ? 'likely off' : checks.memory.verdict === 'on' ? 'profile on' : checks.memory.verdict} />
              </div>

              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Memory Integrity (Core isolation)</div>
                  <div className="sec-desc">
                    Shown for information only — GridLock never changes it. Tests measured about 5–8% lower average fps with it on, but some
                    anti-cheats expect it. Your call, in Windows Security → Device security → Core isolation.
                  </div>
                </div>
                <span className="sec-badge badge-neutral">{checks.hvci === 'running' ? 'on' : checks.hvci === 'configured' ? 'on after restart' : checks.hvci}</span>
              </div>

              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">AMD chipset driver</div>
                  <div className="sec-desc">
                    {checks.chipset_version ? `AMD Chipset Software ${checks.chipset_version}. Keep it current from amd.com — it carries the power and V-Cache drivers.` : 'AMD Chipset Software isn’t installed (or isn’t listed). Install it from amd.com.'}
                  </div>
                </div>
                <CheckBadge ok={checks.chipset_version ? true : null} text={checks.chipset_version ? 'installed' : 'not found'} />
              </div>

              <div className="sec-item">
                <div className="sec-text">
                  <div className="sec-name">Boot timer overrides (HPET / useplatformclock)</div>
                  <div className="sec-desc">
                    {!checks.bcd.readable
                      ? (checks.bcd.needs_admin ? 'Reading boot settings needs administrator.' : `Couldn’t read boot settings: ${checks.bcd.error ?? 'unknown error'}`)
                      : (checks.bcd.elements ?? []).length === 0
                        ? 'None set — Windows uses its default timer, which is correct on Ryzen.'
                        : 'Forcing the platform timer makes timing calls slower and can cause stutter. GridLock can remove these overrides; it never sets them.'}
                  </div>
                </div>
                <CheckBadge ok={!checks.bcd.readable ? null : (checks.bcd.elements ?? []).length === 0} text={!checks.bcd.readable ? 'unknown' : (checks.bcd.elements ?? []).length === 0 ? 'default' : 'overridden'} />
              </div>
              {(checks.bcd.elements ?? []).map((e) => (
                <div className="sec-item" key={e.element}>
                  <div className="sec-text">
                    <div className="sec-name mono">{e.element} = {e.value}</div>
                    <div className="sec-desc">Removal needs administrator and a restart; refused while BitLocker protects the system drive.</div>
                  </div>
                  <button type="button" className="btn btn-ghost" disabled={busy !== null} onClick={() => removeBcd(e.element)}>
                    <Trash2 aria-hidden strokeWidth={1.75} /> Remove
                  </button>
                </div>
              ))}
            </>
          )}
        </div>
      )}

      <div className="alert alert-info">
        <span className="alert-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
        <div>
          <b>Scope:</b> clocks, voltages, PBO and Curve Optimizer need a kernel driver or the BIOS — GridLock never installs one. What’s
          here uses documented Windows settings, AMD’s own driver interfaces and read-only checks; the shared Windows gaming tweaks
          in <b>Game FPS Boost</b> apply to Ryzen systems too.
        </div>
      </div>
    </>
  );
}
