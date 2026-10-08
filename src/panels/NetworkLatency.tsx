// Network & Latency. A bufferbloat test (idle → download under load → upload
// under load, latency probed every 100 ms) against Cloudflare's public
// speed-test endpoints, graded on the latency ADDED under load using Waveform's
// thresholds (the method is GridLock's own: TCP connect time, not Waveform's or
// Cloudflare's request timing). A direction counts only when GridLock's own
// transfer ran and the latency record is complete; a good grade is shown as
// "low at the speed reached", never as proof the line was full, and becomes
// provisional when anything suggests the load fell short. Saved results are
// versioned: older ones are history, never graded or used to size a change.
// A gateway ping alongside gives a likely (not certain) split between
// Wi-Fi/LAN delay and router/ISP queueing. The switches are reversible changes,
// each sized only from a valid measurement of GridLock's own transfer.
// The bufferbloat test doesn't measure game-server ping, frame times or input
// lag; the Game server A/B test below (GamePathTest.tsx) measures the ping part.
import { useEffect, useState } from 'react';
import {
  Activity, ArrowDown, Gamepad2, ArrowUp, Cable, CircleCheck, Download, Gauge, History, Info, Play, RefreshCw, Router,
  Square, TriangleAlert, Upload, Wifi, Zap, type LucideIcon,
} from 'lucide-react';
import { invoke, listen } from '../ipc';
import { showNotif } from '../ui/notify';
import { GamePathTest, useGamePathBusy } from './GamePathTest';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { restartAsAdmin } from '../ui/elevation';
import { createStore, useStore } from '../ui/jobs';
import { Switch } from '../components/Controls';
import type {
  LatencyApplyResult, LatencyDetect, LatencyDirLoad, LatencyPath, LatencyPhaseStats, LatencyProgress, LatencyResult,
} from '../types';
import {
  comparePaths, connectionIdentity, gradedResult, historyEntry, historyVerdict, shownVerdict, sizingBlock, sizingMbps, tcpCapMbps, tcpLevelIsFixedWindow, timelineModel, verdictOf,
  type HistoryEntry, type ShownVerdict,
} from './latencyModel';

// ── Persistence (per-viewer convenience; never required) ──────────────
// Keys are unchanged so earlier history stays visible; each entry carries the
// schema it was measured under, and older ones are shown as legacy.
const HISTORY_KEY = 'gridlock.latency.history';
const LAST_KEY = 'gridlock.latency.last';
const HISTORY_MAX = 10;

/** One-line path label: "Ethernet · Intel I225-V" / "Wi-Fi 5 GHz · … · VPN". */
function pathLabel(h: HistoryEntry): string {
  const kind = h.medium === 'wifi' ? `Wi-Fi${h.band ? ` ${h.band}` : ''}` : h.medium === 'ethernet' ? 'Ethernet' : h.medium === 'tunnel' ? 'Tunnel' : null;
  return [kind, h.adapter_desc || h.adapter, h.vpn ? 'VPN' : null].filter(Boolean).join(' · ') || 'unknown';
}

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}
function saveJson(key: string, value: unknown): void {
  try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* best-effort */ }
}

// ── Test job (module level: survives navigating away mid-test) ────────
interface Job { running: boolean; progress: LatencyProgress | null; result: LatencyResult | null; error: string | null }
const job = createStore<Job>({
  running: false,
  progress: null,
  result: loadJson<LatencyResult | null>(LAST_KEY, null),
  error: null,
});
const history = createStore<HistoryEntry[]>(loadJson<HistoryEntry[]>(HISTORY_KEY, []).filter((h) => h && typeof h.t === 'number'));
// A malformed saved result is dropped; an old-schema one is kept and shown as legacy.
{
  const r = job.get().result as Partial<LatencyResult> | null;
  if (r && (typeof r !== 'object' || !r.idle || !Array.isArray(r.timeline) || !Array.isArray(r.phases) || !Array.isArray(r.warnings))) {
    job.set((s) => ({ ...s, result: null }));
  }
}

async function startTest() {
  if (job.get().running) return;
  job.set((s) => ({ ...s, running: true, progress: null, error: null }));
  const unlisten = await listen<LatencyProgress>('latency_progress', (e) => {
    if (e.payload.phase !== 'done') job.set((s) => ({ ...s, progress: e.payload }));
  });
  addAudit('LATENCY', 'Bufferbloat test started', 'info');
  const res = await invoke<LatencyResult>('latency_run');
  try { unlisten(); } catch { /* a broken event channel must not lose the result */ }
  if (!res || !res.ok) {
    const msg = res?.cancelled ? 'Test cancelled.' : res?.error || 'The test could not run.';
    job.set((s) => ({ ...s, running: false, progress: null, error: msg }));
    if (!res?.cancelled) addAudit('LATENCY', msg, 'warn');
    return;
  }
  job.set({ running: false, progress: null, result: res, error: null });
  saveJson(LAST_KEY, res);
  const entry = historyEntry(res);
  const next = [entry, ...history.get()].slice(0, HISTORY_MAX);
  history.set(next);
  saveJson(HISTORY_KEY, next);
  if (entry.incomplete) {
    addAudit('LATENCY', `Bufferbloat test incomplete, no grade: ${(res.incomplete_reasons ?? []).join(' ') || 'load not established in both directions'}`, 'warn');
  } else {
    const { verdict } = shownVerdict(res, next);
    addAudit('LATENCY',
      `Bufferbloat grade ${res.grade}${res.grade_is_bound ? ' or worse' : ''} median / ${res.grade_p90 ?? '?'} p90 (+${fmtMs(res.down_added_ms)} ms down, +${fmtMs(res.up_added_ms)} ms up at ${fmtMbps(res.down_mbps)}/${fmtMbps(res.up_mbps)} Mbps)${verdict === 'provisional' ? ', provisional: the load may not have filled the line' : ''}`,
      verdict === 'provisional' || res.warnings.length ? 'warn' : 'ok');
  }
}

// ── Formatting ────────────────────────────────────────────────────────
const fmtMs = (v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : v < 10 ? v.toFixed(1) : String(Math.round(v));
const fmtMbps = (v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : v < 10 ? v.toFixed(1) : String(Math.round(v));
const fmtPct = (v: number): string => (v === 0 ? '0' : v < 1 ? v.toFixed(1) : String(Math.round(v)));
/** A latency figure; "≥" when it rests on lost probes (their real time is unknown). */
const fmtBound = (v: number | null | undefined, atLeast: boolean | undefined): string =>
  v == null ? '—' : `${atLeast ? '≥' : ''}${fmtMs(v)} ms`;

const GRADE_TONE: Record<string, string> = { 'A+': 'ok', A: 'ok', B: 'warn', C: 'warn', D: 'danger', F: 'danger' };

/** Tone for a grade under a verdict: a provisional or legacy A+ is not shown as "good". */
const verdictTone = (v: ShownVerdict | null, grade: string | null | undefined): string =>
  v === 'delay' || v === 'low_at_load' ? GRADE_TONE[grade ?? ''] ?? 'neutral' : 'neutral';

const PHASE_LABEL: Record<string, string> = { idle: 'Idle', download: 'Download', cooldown: 'Cooldown', upload: 'Upload' };
const PHASE_PLAN: { id: string; secs: number }[] = [
  { id: 'idle', secs: 5 }, { id: 'download', secs: 12 }, { id: 'cooldown', secs: 2 }, { id: 'upload', secs: 12 },
];
const TOTAL_SECS = PHASE_PLAN.reduce((a, p) => a + p.secs, 0);

const WHERE: Record<'router' | 'lan' | 'both' | 'unknown', { text: string; tone: 'warn' | 'neutral' }> = {
  router: { text: 'Most likely past your router: the router answered ping about as fast as at idle while the internet probe slowed, so the queue was probably in the router/modem uplink or the ISP. SQM on the router targets that queue.', tone: 'warn' },
  lan: { text: 'Most likely your Wi-Fi/LAN link: the router itself got clearly slower to answer under load.', tone: 'warn' },
  both: { text: 'Likely both: the router got slower to answer under load, and the internet path added clearly more on top.', tone: 'warn' },
  unknown: { text: "Can't tell where the delay builds up from this run.", tone: 'neutral' },
};
const WHERE_CAVEAT = 'Routers answer ping at low priority, so the router timing is an indication, not proof.';
const SCOPE = 'This measures TCP connection time to a Cloudflare edge while GridLock loads your line. It does not measure your game server\'s ping, game packet delivery, server tick, frame times or input lag.';

// ── Panel ─────────────────────────────────────────────────────────────
export function NetworkLatency() {
  const { running, progress, result, error } = useStore(job);
  const gpBusy = useGamePathBusy();
  const hist = useStore(history);
  const [detect, setDetect] = useState<LatencyDetect | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);

  async function refresh() {
    setDetecting(true);
    const d = await invoke<LatencyDetect>('latency_detect');
    // Only accept a well-formed answer: an error/partial reply must not crash the panel.
    setDetect(d && Array.isArray(d.bulk_apps) ? d : null);
    setDetecting(false);
  }
  useEffect(() => { void refresh(); }, []);

  async function apply(id: string, on: boolean, mbps: number | null) {
    setBusyId(id);
    const res = await invoke<LatencyApplyResult>('latency_apply', { id, on, mbps });
    setBusyId(null);
    if (res?.ok) {
      showNotif(res.msg ?? 'Done', '✓');
      addAudit('LATENCY', res.msg ?? `${id} ${on ? 'applied' : 'reverted'}`, 'ok');
    } else if (res?.needs_admin) {
      showConfirm('Administrator needed', `${res.error ?? 'This change needs administrator rights.'} Restart GridLock as administrator now?`,
        () => { void restartAsAdmin(); }, undefined, { confirmLabel: 'Restart as admin' });
    } else {
      showNotif(res?.error || 'Change failed', '✕');
      addAudit('LATENCY', `${id}: ${res?.error ?? 'failed'}`, 'warn');
    }
    await refresh();
  }

  const start = () => {
    if (running || gpBusy) return;
    showConfirm('Run the latency test?',
      `About ${TOTAL_SECS} seconds. GridLock loads your connection through Cloudflare's public speed-test servers (speed.cloudflare.com), first downloading, then uploading, while measuring latency. On a fast line this can use up to about 1.5 GB down and 0.75 GB up; on a 100 Mbps line roughly 150 MB. Pause games, calls and big downloads first for a clean result.`,
      () => { void startTest(); }, undefined, { confirmLabel: 'Start test' });
  };
  const cancel = () => { void invoke('latency_cancel'); };

  const shown = shownVerdict(result, hist);
  const ident = connectionIdentity(detect, result);
  const suggestions = buildSuggestions(detect, result, ident.medium, shown.verdict);
  const graded = gradedResult(result);
  const showRouter = !!graded && shown.verdict === 'delay' && graded.bottleneck !== 'lan';

  return (
    <>
      <div className="page-header">
        <div className="page-title">Network &amp; Latency</div>
        <div className="page-sub">
          Measures bufferbloat, the delay your connection adds when it's busy, and suggests changes to try. When a home connection has it, the queue is usually at the router/modem or ISP, not in Windows.
        </div>
      </div>

      <ConnectionCard detect={detect} detecting={detecting} result={result} onRefresh={() => void refresh()} />

      <div className="card mb8">
        <div className="card-title">
          <Gauge aria-hidden strokeWidth={1.75} />
          Latency under load
          <div className="card-actions">
            <span className="meta">uses Cloudflare's public speed-test servers</span>
            {running
              ? <button type="button" className="btn btn-ghost" onClick={cancel}><Square aria-hidden strokeWidth={1.75} /> Cancel</button>
              : <button type="button" className="btn btn-primary" disabled={gpBusy} title={gpBusy ? 'An A/B round is running' : undefined} onClick={start}><Play aria-hidden strokeWidth={1.75} /> {result ? 'Run again' : 'Start test'}</button>}
          </div>
        </div>
        <div className="opt-card-sub">
          Idle 5 s, then 6 parallel downloads for 12 s, a 2 s pause, then 4 parallel uploads for 12 s. Every 100 ms GridLock times a TCP
          connect to the Cloudflare edge (not your game server) and pings your router. The timing is taken in Windows user space, so a
          busy PC can add delay of its own. Grade = median latency added under load, worse direction, on Waveform's thresholds (A+ &lt;5 ms,
          A &lt;30, B &lt;60, C &lt;200, D &lt;400, F ≥400), with the same scale on the 90th percentile beside it. Same thresholds, different
          method: it isn't interchangeable with Waveform's or Cloudflare's own test. A low result only covers the speed GridLock reached,
          which may be below your line's capacity. Nothing is uploaded except filler data; no results are sent anywhere.
        </div>
        {running && <LiveProgress p={progress} />}
        {!running && error && <div className="opt-note opt-warn" role="status"><TriangleAlert size={14} strokeWidth={1.75} aria-hidden /> {error}</div>}
        {!running && result && <ResultView r={result} verdict={shown.verdict} doubts={shown.doubts} />}
        {!running && !result && !error && (
          <div className="opt-note">No test yet. Results are kept on this PC so you can compare before and after a router change.</div>
        )}
      </div>

      {hist.length > 0 && <HistoryCard entries={hist} />}

      <div className="card mb8">
        <div className="card-title"><Zap aria-hidden strokeWidth={1.75} />Things to try<span className="meta">ranked by likely impact</span></div>
        <div className="opt-card-sub">
          Detected from your connection and your last complete test. Switches are reversible: Windows settings are backed up to Restore Points first,
          and the upload throttle lasts only until Windows restarts. None of them removes bufferbloat on the internet link; re-run the test after a change to see what it did.
        </div>
        {suggestions.length === 0
          ? <div className="opt-note"><CircleCheck size={14} strokeWidth={1.75} aria-hidden /> {detect || result ? 'Nothing specific to suggest from what GridLock can see. That is not a clean bill of health: it can only see this PC and its last test.' : 'Detecting…'}</div>
          : suggestions.map((s) => (
            <div className="sec-item" key={s.id}>
              <span className="sec-icon"><s.icon size={16} strokeWidth={1.75} aria-hidden /></span>
              <div className="sec-text">
                <div className="sec-name">{s.title}</div>
                <div className="sec-desc">{s.desc}</div>
              </div>
              <span className={`sec-badge ${s.impact === 'high' ? 'badge-danger' : s.impact === 'medium' ? 'badge-warn' : 'badge-neutral'}`}>{s.impact} impact</span>
              {s.toggle && (
                <span className="lat-toggle" title={s.toggle.disabledReason}>
                  <Switch
                    label={s.title}
                    checked={s.toggle.on}
                    disabled={!!s.toggle.disabledReason || busyId !== null}
                    onChange={(next) => void apply(s.toggle!.id, next, s.toggle!.mbps)}
                  />
                </span>
              )}
            </div>
          ))}
      </div>

      <GamePathTest otherRunning={running} />

      <RouterGuide open={showRouter} result={result} live={detect?.route ?? null} />
      <MythsCard />
    </>
  );
}

// ── Connection card ──────────────────────────────────────────────────
const MEDIUM_LABEL: Record<string, string> = { wifi: 'Wi-Fi', ethernet: 'Ethernet', tunnel: 'VPN / tunnel', other: 'Other' };

function ConnectionCard({ detect, detecting, result, onRefresh }: {
  detect: LatencyDetect | null; detecting: boolean; result: LatencyResult | null; onRefresh: () => void;
}) {
  const id = connectionIdentity(detect, result);
  const wifi = id.medium === 'wifi';
  const w = id.wifi;
  const bg = detect && detect.rx_bps != null ? (detect.rx_bps + (detect.tx_bps ?? 0)) / 1e6 : null;
  const Spec = ({ k, v }: { k: string; v: string | null | undefined }) => (
    <span className="sm-spec"><span className="sm-spec-k">{k}</span><span className="sm-spec-v num">{v || 'unknown'}</span></span>
  );
  return (
    <div className="card mb8">
      <div className="card-title">
        {wifi ? <Wifi aria-hidden strokeWidth={1.75} /> : <Cable aria-hidden strokeWidth={1.75} />}
        Connection
        <button type="button" className="btn btn-ghost" disabled={detecting} onClick={onRefresh}>
          <RefreshCw aria-hidden strokeWidth={1.75} /> {detecting ? 'Detecting…' : 'Refresh'}
        </button>
      </div>
      {!detect ? (
        <div className="opt-note">{detecting ? 'Reading adapter, Wi-Fi link and background traffic…' : 'Connection details unavailable.'}</div>
      ) : (
        <div className="sm-specs lat-specs">
          <Spec k="Adapter" v={id.adapter} />
          <Spec k="Type" v={id.medium ? `${MEDIUM_LABEL[id.medium]}${id.source === 'test' ? ' (last test)' : ''}` : null} />
          <Spec k="Link" v={detect.adapter?.link} />
          {wifi && <>
            <Spec k="Band" v={w?.band} />
            <Spec k="Channel" v={w?.channel != null ? String(w.channel) : null} />
            <Spec k="Standard" v={w?.radio_type} />
            <Spec k="Signal" v={w?.signal_pct != null ? `${w.signal_pct}%` : null} />
            <Spec k="Rate" v={w?.rx_mbps != null ? `${fmtMbps(w.rx_mbps)} / ${fmtMbps(w.tx_mbps)} Mbps` : null} />
          </>}
          <Spec k="Gateway" v={detect.gateway} />
          <Spec k="Traffic now" v={bg != null ? `${fmtMbps(bg)} Mbps` : null} />
          <Spec k="Cloudflare edge" v={result?.colo ?? null} />
        </div>
      )}
      {detect && !id.medium && (
        <div className="opt-note">Windows didn't report which adapter carries internet traffic, so the connection type is unknown and no Wi-Fi or Ethernet advice is given.</div>
      )}
      {id.otherWifi && (
        <div className="opt-note">Wi-Fi is also connected on this PC, but internet traffic is routed over {id.adapter ?? 'another adapter'}, so the Wi-Fi link isn't shown or advised on.</div>
      )}
      {id.testedElsewhere && (
        <div className="opt-note">The last test ran over {id.testedElsewhere}, not the adapter routing traffic now.</div>
      )}
      {detect?.wifi_blocked_by_location && (
        <div className="opt-note">Wi-Fi details need the Windows Location permission (Settings → Privacy &amp; security → Location) on this build.</div>
      )}
    </div>
  );
}

// ── Live progress ────────────────────────────────────────────────────
function LiveProgress({ p }: { p: LatencyProgress | null }) {
  const elapsed = (p?.elapsed_ms ?? 0) / 1000;
  const pct = Math.min(100, (elapsed / TOTAL_SECS) * 100);
  return (
    <div className="lat-live" role="status" aria-live="polite">
      <div className="lat-steps">
        {PHASE_PLAN.map((ph) => (
          <span key={ph.id} className={`lat-step ${p?.phase === ph.id ? 'is-on' : ''}`}>{PHASE_LABEL[ph.id]} <span className="num">{ph.secs}s</span></span>
        ))}
      </div>
      <div className="lat-bar" aria-hidden><span style={{ width: `${pct}%` }} /></div>
      <div className="lat-live-nums">
        <span>{p ? PHASE_LABEL[p.phase] ?? p.phase : 'Starting'} <span className="num">{p ? `${Math.floor(p.phase_ms / 1000)}/${Math.round(p.phase_total_ms / 1000)} s` : ''}</span></span>
        <span>Internet <span className="num">{fmtMs(p?.rtt_ms)} ms</span></span>
        <span>Router <span className="num">{fmtMs(p?.gw_ms)} ms</span></span>
        {p?.mbps != null && <span>Throughput (GridLock's streams) <span className="num">{fmtMbps(p.mbps)} Mbps</span></span>}
      </div>
    </div>
  );
}

// ── Result ───────────────────────────────────────────────────────────
function Notes({ items, tone }: { items: string[]; tone: 'warn' | 'plain' }) {
  return (
    <>
      {items.map((w, i) => (
        <div key={i} className={`opt-note${tone === 'warn' ? ' opt-warn' : ''}`}>
          {tone === 'warn' ? <TriangleAlert size={14} strokeWidth={1.75} aria-hidden /> : <Info size={14} strokeWidth={1.75} aria-hidden />} {w}
        </div>
      ))}
    </>
  );
}

function Headline({ r, verdict }: { r: LatencyResult; verdict: ShownVerdict | null }) {
  const graded = verdict === 'delay' || verdict === 'low_at_load' || verdict === 'provisional';
  const tone = verdictTone(verdict, r.grade);
  const tone90 = verdictTone(verdict, r.grade_p90);
  const label = verdict === 'provisional' ? 'provisional' : verdict === 'low_at_load' ? 'at speed reached' : 'median';
  const speeds = <><b className="num">{fmtMbps(r.down_mbps)}</b> Mbps down / <b className="num">{fmtMbps(r.up_mbps)}</b> Mbps up</>;
  const rise = <>median latency rose by <b className="num">+{fmtMs(r.down_added_ms)} ms</b> on download and <b className="num">+{fmtMs(r.up_added_ms)} ms</b> on upload
    {(r.down_added_p90_ms != null || r.up_added_p90_ms != null) && <> (90th percentile <b className="num">+{fmtMs(r.down_added_p90_ms)}</b> / <b className="num">+{fmtMs(r.up_added_p90_ms)} ms</b>)</>}</>;
  return (
    <div className="lat-headline">
      {graded ? (
        <div className="lat-grades">
          <div className={`lat-grade lat-${tone}`} aria-label={`Median grade ${r.grade}${r.grade_is_bound ? ' or worse' : ''}, ${label}`}>
            {r.grade}{r.grade_is_bound && <sup className="lat-worse">or worse</sup>}<small>{label}</small>
          </div>
          <div className={`lat-grade lat-grade-p90 lat-${tone90}`} aria-label={`90th percentile grade ${r.grade_p90 ?? 'unknown'}`}>
            {r.grade_p90 ?? '—'}{r.grade_p90_is_bound && <sup className="lat-worse">or worse</sup>}<small>p90</small>
          </div>
        </div>
      ) : verdict === 'legacy' ? (
        <div className="lat-grades">
          <div className="lat-grade lat-neutral lat-grade-legacy" aria-label={`Saved grade ${r.grade ?? 'none'} from an older version`}>{r.grade ?? '—'}<small>old rules</small></div>
        </div>
      ) : (
        <div className="lat-grade lat-neutral lat-grade-none" aria-label="No grade: incomplete test">—</div>
      )}
      <div className="lat-summary">
        <div className="lat-sentence">
          {verdict === 'legacy' && <><b>Saved by an older version of GridLock.</b> It was checked with weaker rules (adapter-wide speeds, no baseline or coverage checks), so it's shown for history only: it isn't graded, compared or used to size any change. Run the test again.</>}
          {verdict === 'incomplete' && <><b>Incomplete test: no grade.</b> The evidence below isn't enough for one, and a grade would be misleading.</>}
          {verdict === 'delay' && <>Under GridLock's load ({speeds}) your {rise}. That delay was measured, whatever the line's full capacity.</>}
          {verdict === 'low_at_load' && <>At {speeds} your {rise}. GridLock can't confirm those speeds are your line's full capacity: if your plan is clearly faster, the line wasn't full and this grade may be optimistic.</>}
          {verdict === 'provisional' && <>At {speeds} your {rise}, <b>but the load may not have filled the line</b> (see below), so treat this low grade as provisional, not as a clean result.</>}
        </div>
        <div className="lat-big">
          <span><small>idle</small><span className="num">{fmtMs(r.idle.p50)}</span><small>ms</small></span>
          <span><small>down</small><span className="num">{fmtMbps(r.down_mbps)}</span><small>Mbps</small></span>
          <span><small>up</small><span className="num">{fmtMbps(r.up_mbps)}</span><small>Mbps</small></span>
        </div>
        {r.grade_capped_by_loss && graded && <div className="lat-meta">Median grade capped at C: more than 2% of probes were lost under load.</div>}
        {r.grade_is_bound && graded && <div className="lat-meta">"Or worse": the grade rests on probes that got no answer within 1 s, whose real delay is unknown.</div>}
        <div className="lat-meta">
          {new Date(r.finished_at * 1000).toLocaleString()} · TCP connect time to Cloudflare {r.colo ?? 'edge'} ({r.server_ip}), not to your game server
          {verdict !== 'legacy' && <> · speeds are GridLock's own test traffic</>}
        </div>
      </div>
    </div>
  );
}

function ResultView({ r, verdict, doubts }: { r: LatencyResult; verdict: ShownVerdict | null; doubts: string[] }) {
  const legacy = verdict === 'legacy';
  const graded = verdict === 'delay' || verdict === 'low_at_load' || verdict === 'provisional';
  const bottleneck = r.bottleneck === 'none' ? null : WHERE[r.bottleneck] ?? WHERE.unknown;
  const rows: {
    id: string; label: string; icon: LucideIcon; s: LatencyPhaseStats; gw: LatencyPhaseStats | null;
    added: number | null; added90: number | null; load: LatencyDirLoad | undefined; mbps: number | null;
  }[] = [
    { id: 'idle', label: 'Idle', icon: Activity, s: r.idle, gw: r.gw_idle, added: null, added90: null, load: undefined, mbps: null },
    { id: 'down', label: 'Download', icon: ArrowDown, s: r.download, gw: r.gw_download, added: r.down_added_ms, added90: r.down_added_p90_ms, load: r.down_load, mbps: r.down_mbps },
    { id: 'up', label: 'Upload', icon: ArrowUp, s: r.upload, gw: r.gw_upload, added: r.up_added_ms, added90: r.up_added_p90_ms, load: r.up_load, mbps: r.up_mbps },
  ];
  const dirNotes = legacy ? [] : [r.down_load, r.up_load].flatMap((d) => d?.notes ?? []);
  return (
    <>
      <Headline r={r} verdict={verdict} />

      {verdict === 'incomplete' && (
        <div className="opt-note opt-warn lat-incomplete" role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div>
            <b>Why there's no grade</b>
            <ul>{(r.incomplete_reasons?.length ? r.incomplete_reasons : ['Latency under load couldn\'t be measured in both directions.']).map((x, i) => <li key={i}>{x}</li>)}</ul>
          </div>
        </div>
      )}

      {graded && doubts.length > 0 && (
        <div className={`opt-note ${verdict === 'delay' ? '' : 'opt-warn '}lat-incomplete`} role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div>
            <b>{verdict === 'delay' ? 'Caveats (they don\'t undo the delay that was measured)' : 'Why the load may not have filled the line'}</b>
            <ul>{doubts.map((x, i) => <li key={i}>{x}</li>)}</ul>
          </div>
        </div>
      )}

      {graded && verdict === 'delay' && bottleneck && (
        <div className="lat-where">
          <span className={`sec-badge badge-${bottleneck.tone}`}>where the delay likely is</span>
          <span>
            {bottleneck.text}
            {r.gw_added_ms != null && <> Router ping rose <span className="num">+{fmtMs(r.gw_added_ms)} ms</span>{r.bottleneck_dir ? ` during ${r.bottleneck_dir}` : ''}.</>}
            {r.bottleneck === 'unknown' && r.bottleneck_note && <> {r.bottleneck_note}</>}
            <span className="lat-meta"> {WHERE_CAVEAT}</span>
          </span>
        </div>
      )}

      <div className="lat-table-wrap">
        <table className="lat-table">
          <thead>
            <tr>
              <th>Phase</th>
              <th className="r" title="Includes lost probes as at least 1 s; ≥ marks a figure that rests on them">Median</th>
              <th className="r" title="Includes lost probes as at least 1 s; ≥ marks a figure that rests on them">90th %</th>
              <th className="r" title="≥ when a probe got no answer: its real delay is unknown">Max</th>
              <th className="r" title="Answered probes only; never bridged across a gap">Jitter</th>
              <th className="r" title="Probes more than 50 ms above the idle median (lost probes count)">Spikes</th>
              <th className="r" title="No answer within 1 s, as a share of latency observations">Lost</th>
              <th className="r" title="Probe slots with no latency observation: failed straight away (refused/unreachable) / not launched (too many in flight). Not loss, but too many make the phase unusable.">Failed / skipped</th>
              <th className="r">Added (median)</th>
              <th className="r" title="GridLock's own test traffic in the measured window">Test speed</th>
              <th className="r">Router ping</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const invalid = !legacy && row.load ? !row.load.valid : false;
              const al = row.s.at_least;
              return (
                <tr key={row.id} className={invalid ? 'lat-row-invalid' : undefined}>
                  <td><span className="lat-phase"><row.icon size={14} strokeWidth={1.75} aria-hidden />{row.label}{invalid && <span className="sec-badge badge-warn">not valid</span>}</span></td>
                  <td className="r num">{fmtBound(row.s.p50, al?.p50)}</td>
                  <td className="r num">{fmtBound(row.s.p90, al?.p90)}</td>
                  <td className="r num">{fmtBound(row.s.max, al?.max ?? (legacy && row.s.lost > 0))}</td>
                  <td className="r num">{fmtMs(row.s.jitter)} ms</td>
                  <td className="r num">{row.s.spikes ?? '—'}</td>
                  <td className="r num">{fmtPct(row.s.loss_pct)}%</td>
                  <td className="r num">{row.s.errors ?? '—'} / {row.s.skipped ?? '—'}</td>
                  <td className="r num">{row.added == null || legacy ? '—' : `${al?.p50 ? '≥' : ''}+${fmtMs(row.added)} ms`}{!legacy && row.added != null && row.added90 != null && <small className="lat-sub"> p90 {al?.p90 ? '≥' : ''}+{fmtMs(row.added90)}</small>}</td>
                  <td className="r num">
                    {row.mbps == null ? '—' : `${fmtMbps(row.mbps)} Mbps`}
                    {legacy && row.mbps != null && <small className="lat-sub"> adapter</small>}
                    {!legacy && row.load?.other_mbps != null && <small className="lat-sub" title="Other traffic on the adapter during the window; not test load"> +{fmtMbps(row.load.other_mbps)} other</small>}
                  </td>
                  <td className="r num">{row.gw?.p50 != null ? fmtBound(row.gw.p50, row.gw.at_least?.p50) : '—'}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <div className="lat-meta lat-table-note">
        Median, 90th % and max include probes that got no answer within 1 s as "at least 1 s" (marked ≥); jitter uses answered probes only.
        About 100 probes per load phase support a median and a 90th percentile, not a 99th.
      </div>

      <Timeline r={r} />

      <Notes items={[...dirNotes, ...r.warnings]} tone="warn" />
      <div className="lat-meta lat-scope">{SCOPE}</div>
    </>
  );
}

function Timeline({ r }: { r: LatencyResult }) {
  if (!r.timeline.length) return null;
  const m = timelineModel(r);
  const W = 600;
  const H = 72;
  const x = (t: number) => (t / m.end) * W;
  const y = (v: number) => H - Math.min(1, v / m.top) * (H - 8) - 2;
  const segs = m.segments.map((s) => s.map(([t, v]) => `${x(t).toFixed(1)},${y(v).toFixed(1)}`).join(' '));
  const desc = [
    `scale 0 to ${Math.round(m.top)} ms`,
    m.overflow.length ? `${m.overflow.length} answered probe(s) above the scale, highest ${fmtMs(m.maxAnswered)} ms` : null,
    m.lost.length ? `${m.lost.length} without an answer within 1 s` : null,
    m.errors.length ? `${m.errors.length} failed immediately` : null,
    m.skipped.length ? `${m.skipped.length} skipped` : null,
  ].filter(Boolean).join(', ');
  return (
    <figure className="lat-chart" aria-label={`Latency over the test: ${desc}`}>
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-hidden>
        {r.phases.filter((p) => p.name === 'download' || p.name === 'upload').map((p) => (
          <rect key={p.name} className={`lat-band lat-band-${p.name}`} x={x(p.start_ms)} y={0} width={Math.max(0, x(p.end_ms) - x(p.start_ms))} height={H} />
        ))}
        {segs.map((pts, i) => (m.segments[i].length > 1
          ? <polyline key={i} points={pts} />
          : <line key={i} className="lat-dot" x1={x(m.segments[i][0][0])} x2={x(m.segments[i][0][0]) + 0.01} y1={y(m.segments[i][0][1])} y2={y(m.segments[i][0][1])} />))}
        {m.overflow.map(([t], i) => <line key={`o${i}`} className="lat-over" x1={x(t)} x2={x(t)} y1={0} y2={6} />)}
        {m.lost.map((t, i) => <line key={`l${i}`} className="lat-lost" x1={x(t)} x2={x(t)} y1={0} y2={H} />)}
        {m.errors.map((t, i) => <line key={`e${i}`} className="lat-err" x1={x(t)} x2={x(t)} y1={H - 5} y2={H} />)}
        {m.skipped.map((t, i) => <line key={`s${i}`} className="lat-skip" x1={x(t)} x2={x(t)} y1={H - 5} y2={H} />)}
      </svg>
      <figcaption className="lat-chart-cap">
        {r.phases.filter((p) => p.name !== 'cooldown').map((p) => (
          <span key={p.name} style={{ left: `${(p.start_ms / m.end) * 100}%` }}>{PHASE_LABEL[p.name]}</span>
        ))}
        <span className="lat-chart-scale num">{Math.round(m.top)} ms{m.overflow.length ? ` · ${m.overflow.length} above, max ${fmtMs(m.maxAnswered)}` : ''}</span>
      </figcaption>
      <div className="lat-chart-key">
        <span><i className="k-line" /> answered (line breaks at every gap)</span>
        {m.overflow.length > 0 && <span><i className="k-over" /> above the scale</span>}
        <span><i className="k-lost" /> no answer within 1 s (real delay unknown, at least 1 s)</span>
        {m.errors.length > 0 && <span><i className="k-err" /> failed immediately (no observation)</span>}
        {m.skipped.length > 0 && <span><i className="k-skip" /> skipped slot (no observation)</span>}
        {m.partialRecord && <span>older result: failed and skipped probes weren't recorded</span>}
      </div>
    </figure>
  );
}

// ── History ──────────────────────────────────────────────────────────
function HistoryCard({ entries }: { entries: HistoryEntry[] }) {
  const clear = () => {
    history.set([]);
    try { localStorage.removeItem(HISTORY_KEY); } catch { /* ignore */ }
  };
  const ref = entries[0];
  return (
    <div className="card mb8">
      <div className="card-title">
        <History aria-hidden strokeWidth={1.75} />
        Recent tests
        <div className="card-actions">
          <span className="meta">last {entries.length} on this PC · results vary between runs: compare several runs over the same path</span>
          <button type="button" className="btn btn-quiet" onClick={clear}>Clear</button>
        </div>
      </div>
      <div className="lat-table-wrap">
        <table className="lat-table">
          <thead>
            <tr>
              <th>When</th><th>Grade</th><th className="r">Idle</th><th className="r">+Down</th><th className="r">+Up</th>
              <th className="r">Test speed down / up</th><th>Delay likely at</th><th>Path</th>
            </tr>
          </thead>
          <tbody>
            {entries.map((h, i) => {
              const cmp = i === 0 ? null : comparePaths(h, ref);
              const v = historyVerdict(h);
              const tone = verdictTone(v, h.grade);
              return (
                <tr key={`${h.t}-${i}`} className={cmp?.status === 'different' ? 'lat-row-diff' : v === 'legacy' ? 'lat-row-invalid' : undefined}>
                  <td className="num">{new Date(h.t).toLocaleString()}</td>
                  <td>
                    {v === 'incomplete' && <span className="sec-badge badge-neutral">incomplete</span>}
                    {v === 'legacy' && <span className="lat-grade-sm-pair" title="Saved by an older version with weaker checks; shown for history only">
                      {h.grade && <span className="lat-grade-sm lat-neutral">{h.grade} </span>}<span className="sec-badge badge-neutral">old rules</span>
                    </span>}
                    {(v === 'delay' || v === 'low_at_load' || v === 'provisional') && (
                      <span className="lat-grade-sm-pair">
                        <span className={`lat-grade-sm lat-${tone}`} title="median">{h.grade}{h.grade_is_bound ? ' or worse' : ''}</span>
                        {h.grade_p90 && <span className={`lat-grade-sm lat-${verdictTone(v, h.grade_p90)}`} title="90th percentile"> / {h.grade_p90}</span>}
                        {v === 'provisional' && <span className="sec-badge badge-warn">provisional</span>}
                      </span>
                    )}
                  </td>
                  <td className="r num">{fmtMs(h.idle)} ms</td>
                  <td className="r num">{h.down_added == null || v === 'legacy' ? '—' : `+${fmtMs(h.down_added)} ms`}</td>
                  <td className="r num">{h.up_added == null || v === 'legacy' ? '—' : `+${fmtMs(h.up_added)} ms`}</td>
                  <td className="r num">{fmtMbps(h.down_mbps)} / {fmtMbps(h.up_mbps)} Mbps{v === 'legacy' && <small className="lat-sub"> adapter</small>}</td>
                  <td>{v !== 'delay' ? '—' : ({ none: 'no bloat', router: 'router/ISP', lan: 'Wi-Fi/LAN', both: 'both', unknown: 'unknown' }[h.bottleneck] ?? 'unknown')}</td>
                  <td className="lat-path">
                    <span>{h.colo ? `${h.colo} · ` : ''}{pathLabel(h)}</span>
                    {cmp?.status === 'different' && (
                      <span className="sec-badge badge-warn" title={cmp.differences.join(', ')}>different path</span>
                    )}
                    {cmp?.status === 'different' && (
                      <span className="lat-sub lat-diff-list">{cmp.differences.join(' · ')}</span>
                    )}
                    {cmp?.status === 'unknown' && (
                      <span className="sec-badge badge-neutral" title={`Not recorded or not comparable: ${cmp.unknown.join(', ')}`}>same path not confirmed</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

// ── Suggestions ──────────────────────────────────────────────────────
interface Suggestion {
  id: string;
  impact: 'high' | 'medium' | 'low';
  icon: LucideIcon;
  title: string;
  desc: string;
  toggle?: { id: string; on: boolean; mbps: number | null; disabledReason?: string };
}

const RERUN = 'Re-run the test to see what it did. It only touches traffic from this PC; bufferbloat on the internet link itself is addressed with SQM on the router.';

function buildSuggestions(d: LatencyDetect | null, r: LatencyResult | null, medium: string | null, verdict: ShownVerdict | null): Suggestion[] {
  const out: Suggestion[] = [];
  // Limits are sized only from a recent test on the connection in use now.
  const sizing = { live: d?.route ?? null, nowMs: Date.now() };
  const wifi = medium === 'wifi';
  // Grade-based advice only from a current-schema run that MEASURED delay.
  const delay = verdict === 'delay' ? gradedResult(r) : null;
  const worst = delay ? Math.max(delay.down_added_ms ?? 0, delay.up_added_ms ?? 0) : 0;

  if (delay && (delay.bottleneck === 'router' || delay.bottleneck === 'both' || delay.bottleneck === 'unknown')) {
    out.push({
      id: 'sqm', impact: 'high', icon: Router,
      title: 'Try Smart Queue Management (SQM) on your router',
      desc: `Your median latency rose by up to +${fmtMs(worst)} ms under load. ${delay.bottleneck === 'router' ? 'The router answered ping normally, so the queue was probably past it (router/modem uplink or ISP)' : 'Where the queue sits is less clear from this run, but on home connections it is usually at the router/modem or ISP'}, which Windows can't reach. SQM with CAKE or FQ-CoDel is designed to keep that queue short and often cuts the added delay a lot; how much depends on the router and line, so re-test after turning it on. See the router steps below.`,
    });
  }
  if (delay && (delay.bottleneck === 'lan' || delay.bottleneck === 'both')) {
    out.push({
      id: 'lan', impact: 'high', icon: Wifi,
      title: 'The delay likely builds up on your Wi-Fi/LAN link',
      desc: `Your router answered +${fmtMs(delay.gw_added_ms)} ms slower under load${delay.bottleneck_dir ? ` (${delay.bottleneck_dir})` : ''}. ${WHERE_CAVEAT} If it repeats, try Ethernet, 5/6 GHz, moving closer to the router, or a router with airtime fairness.`,
    });
  }
  if (d && wifi) {
    const w = d.wifi;
    const bits = [w?.band, w?.signal_pct != null ? `signal ${w.signal_pct}%` : null].filter(Boolean).join(', ');
    const tips = ['Ethernet avoids Wi-Fi contention and retries, a common source of spikes'];
    if (w?.band === '2.4 GHz') tips.push('if you must stay on Wi-Fi, 5 or 6 GHz is usually less congested than 2.4 GHz');
    if (w?.signal_pct != null && w.signal_pct < 60) tips.push('a weak signal tends to mean retries and spikes; move closer or add an access point');
    out.push({
      id: 'ethernet', impact: 'high', icon: Cable,
      title: `Internet traffic goes over Wi-Fi${bits ? ` (${bits})` : ''}. Consider Ethernet for games`,
      desc: `${tips.join('; ')}. How much Wi-Fi adds varies a lot by home; compare a test on each.`,
    });
  }

  if (d) {
    const bgMbps = d.rx_bps != null ? (d.rx_bps + (d.tx_bps ?? 0)) / 1e6 : null;
    const trafficSeen = bgMbps != null && bgMbps > 2;
    const doActive = (d.do_active ?? 0) > 0;
    if (trafficSeen || doActive) {
      const parts: string[] = [];
      if (trafficSeen) parts.push(`${fmtMbps(bgMbps)} Mbps of traffic measured on the adapter just now`);
      if (doActive) parts.push(`${d.do_active} Windows Update / Store download(s) in progress`);
      if (d.bulk_apps.length) parts.push(`running now: ${d.bulk_apps.join(', ')}`);
      out.push({
        id: 'bulk', impact: 'high', icon: Download,
        title: 'Something is using the network right now',
        desc: `${parts.join('; ')}. Some of this may be local (NAS, casting) rather than internet traffic. An app that fills the internet line fills the router queue too: pause it while gaming, or set its own limit to about 80–90% of your speed (Steam: Settings → Downloads → Limit bandwidth).`,
      });
    } else if (d.bulk_apps.length) {
      out.push({
        id: 'bulk', impact: 'low', icon: Download,
        title: 'Apps that often transfer in the background are running',
        desc: `Running now: ${d.bulk_apps.join(', ')}. No significant traffic was measured just now${bgMbps == null ? ' (the adapter counters weren\'t readable)' : ''}, but if one starts a download or sync mid-game it can fill the router queue. Pause it or set its own bandwidth limit.`,
      });
    }
    const doOn = d.do_caps.background_kbps != null || d.do_caps.foreground_kbps != null;
    const down = sizingMbps(r, 'down', sizing);
    out.push({
      id: 'do_cap', impact: doActive ? 'high' : 'medium', icon: Download,
      title: 'Cap Windows Update and Store downloads',
      desc: doOn
        ? `Delivery Optimization is capped at ${d.do_caps.background_kbps ?? '—'} KB/s background / ${d.do_caps.foreground_kbps ?? '—'} KB/s foreground. Turn off to restore the previous setting.`
        : `Limits Delivery Optimization to 80% of the download speed GridLock's last valid test reached${down ? ` (${fmtMbps(down.mbps * 0.8)} Mbps)` : ''}, so Windows updates can't fill the line mid-game. From one run, so it may be below your real speed${down?.doubted ? ', and that run\'s load was in doubt' : ''}; updates still download, just slower. ${RERUN}`,
      toggle: {
        id: 'do_cap', on: doOn, mbps: down?.mbps ?? null,
        disabledReason: !doOn && !down
          ? (sizingBlock(r, sizing) ?? 'Run a complete latency test first so the cap can be sized from a valid measurement of GridLock\'s own download.')
          : undefined,
      },
    });
  }

  if (d && (r || (d.qos?.count ?? 0) > 0)) {
    const qosOn = (d.qos?.count ?? 0) > 0;
    const up = sizingMbps(r, 'up', sizing);
    const upMbps = up?.mbps ?? null;
    const running = d.qos_running ?? [];
    const n = Math.max(1, running.length);
    const covered = qosOn ? (d.qos?.apps ?? []) : running;
    out.push({
      id: 'qos_upload', impact: delay && (delay.up_added_ms ?? 0) >= 30 ? 'medium' : 'low', icon: Upload,
      title: "Throttle this PC's bulk uploaders",
      desc: qosOn
        ? `Windows QoS policies set an upload limit of ${d.qos?.bps ? fmtMbps(d.qos.bps / 1e6) : '—'} Mbps each for ${covered.length ? covered.join(', ') : `${d.qos?.count} app(s)`} (the policy reads back as set; GridLock can't observe the pacing on the wire). Removed automatically when Windows restarts. ${RERUN}`
        : running.length
          ? `Uses Windows policy-based QoS on the bulk uploaders running now (${running.join(', ')}), sharing one budget of 85% of the upload speed GridLock's last valid test reached${upMbps ? `: about ${fmtMbps((upMbps * 0.85) / n)} Mbps each` : ''}${up?.doubted ? ' (that run\'s load was in doubt, so this may be low)' : ''}. It doesn't cover other devices or apps started later, and lasts until Windows restarts. ${RERUN}`
          : 'None of the bulk uploaders this covers (OBS, OneDrive, Dropbox, Google Drive, torrent clients, Backblaze) is running right now, so there is nothing to throttle.',
      toggle: {
        id: 'qos_upload', on: qosOn, mbps: upMbps,
        disabledReason: !d.elevated ? 'Needs administrator: restart GridLock as administrator.'
          : !qosOn && !running.length ? 'None of the listed bulk uploaders is running.'
          : !qosOn && !upMbps ? (sizingBlock(r, sizing) ?? 'Run a complete latency test first so the throttle can be sized from a valid measurement of GridLock\'s own upload.') : undefined,
      },
    });
  }

  if (d && wifi) {
    const { ac, dc } = d.wifi_power;
    if (ac != null && dc != null) {
      const on = ac === 0 && dc === 0;
      out.push({
        id: 'wifi_power', impact: on ? 'low' : 'medium', icon: Wifi,
        title: 'Wi-Fi adapter power saving',
        desc: on
          ? 'Your power plan runs the Wi-Fi adapter at Maximum Performance. Turn off to restore the previous setting.'
          : `Power saving is set to level ${ac} when plugged in and ${dc} on battery (0 = Maximum Performance). Power-save naps can add wake-up delay and ping spikes on some adapters. The switch sets Maximum Performance for both. ${RERUN}`,
        toggle: { id: 'wifi_power', on, mbps: null },
      });
    }
    // Only when the last current run actually showed repeated, isolated spikes.
    const cur = r && verdictOf(r) !== 'legacy' ? r : null;
    if ((cur?.isolated_spikes ?? 0) >= 2) {
      out.push({
        id: 'scan', impact: 'medium', icon: Wifi,
        title: `Your last test showed ${cur?.isolated_spikes} short, isolated ping spikes`,
        desc: 'One possible cause on Wi-Fi is Windows scanning for other networks in the background (reported often on Intel adapters). If the spikes keep coming back, try closing the Wi-Fi network list, turning off Location if unused, and setting the adapter\'s "Roaming Aggressiveness" to Lowest on a single-router home (Device Manager → adapter → Advanced), then re-run the test.',
      });
    }
  }

  // Downloads during play: games streaming content, launchers patching. They
  // share the router queue with the game's own (UDP) traffic.
  if (d) {
    const downBloat = delay && (delay.down_added_ms ?? 0) >= 30;
    out.push({
      id: 'ingame_dl', impact: downBloat ? 'medium' : 'low', icon: Gamepad2,
      title: 'Lag when the action starts? Check for downloads during play',
      desc: `Some games download while you play, and so do launchers.${downBloat ? ` Your last test added +${fmtMs(delay!.down_added_ms)} ms while downloading, so a download during a match can lag the game the same way.` : ''} Call of Duty's on-demand texture streaming (a graphics setting in recent titles) downloads textures mid-match, and Battle.net, Steam or Epic may patch in the background. To check, open Resource Monitor (Win+R → resmon → Network → Network Activity) while playing: if the game or a launcher is receiving a lot of data when the lag hits, that's the likely cause. Turn the streaming setting off or pause the launcher first; the TCP download cap below is the blunt fallback.`,
    });
  }

  if (d?.autotuning) {
    const level = d.autotuning;
    const capped = !!d.autotuning_capped;
    const fixed = tcpLevelIsFixedWindow(level);
    const rtt = r?.idle?.p50 ?? null;
    const cap = tcpCapMbps(rtt);
    const downBloat = delay && (delay.down_added_ms ?? 0) >= 30;
    // An illustration for ONE endpoint, never a guarantee: other servers sit at
    // other distances, connections add up, apps can set their own buffers, and
    // QUIC/UDP downloads have no TCP receive window at all.
    const example = cap != null
      ? `For example, at the ${fmtMs(rtt)} ms GridLock measured to Cloudflare's edge, one connection would top out near ${fmtMbps(cap)} Mbps`
      : 'For example, at 25 ms one connection would top out near 21 Mbps';
    const limits = 'Several connections add up, a server farther away is slower and a nearer one faster, apps that set their own receive buffers ignore it, and QUIC/UDP downloads (used by many browsers and some launchers) aren\'t affected at all';
    out.push({
      id: 'tcp_autotune', impact: downBloat ? 'medium' : 'low', icon: Gauge,
      title: capped ? `TCP downloads are limited (auto-tuning "${level}")` : 'Limit TCP downloads (turn off receive-window auto-tuning)',
      desc: capped
        ? `${fixed
            ? `"Disabled" keeps each TCP connection's receive window at about 64 KB, so it moves at most ~64 KB per round trip. ${example}.`
            : `"${level}" still lets the receive window grow, just more slowly than "normal", so there is no fixed per-connection limit to quote.`} ${limits}. That can lower how hard a download pushes while you play, at the cost of slower downloads on this PC; whether it actually helps your game depends on what is downloading. ${d.autotuning_backup ? 'Switching off restores the level GridLock backed up.' : 'GridLock has no backup of the earlier level, so switching off sets the Windows default ("normal").'} Re-run the test and compare the speed it reaches, not only the grade.`
        : `The "low latency" script trick: sets auto-tuning to "disabled", which keeps each TCP connection's receive window at about 64 KB (~64 KB per round trip). ${example}. ${limits}. So it can reduce how much a single TCP download competes with your game, but it can't guarantee the router queue stays short. It doesn't lower ping by itself (games mostly use UDP), and it slows TCP downloads on this PC. Your current level ("${level}") is backed up and restored exactly when you switch off. Router SQM manages the queue for every device without this trade-off. If the test grade improves after turning it on, check the speed beside it: less delay at a lower speed is a trade-off, not a fix.`,
      toggle: {
        id: 'tcp_autotune', on: capped, mbps: null,
        disabledReason: d.autotuning_policy ? 'A Windows Group Policy controls this setting on this PC.'
          : !d.elevated ? 'Needs administrator: restart GridLock as administrator.' : undefined,
      },
    });
  }

  const rank = { high: 0, medium: 1, low: 2 };
  return out.map((s, i) => ({ s, i })).sort((a, b) => rank[a.s.impact] - rank[b.s.impact] || a.i - b.i).map((x) => x.s);
}

// ── Router guidance ──────────────────────────────────────────────────
function RouterGuide({ open, result, live }: { open: boolean; result: LatencyResult | null; live: LatencyPath | null }) {
  // Only speeds fit for sizing: current-schema, valid, GridLock's own traffic,
  // from a recent test on the connection in use now.
  const sizing = { live, nowMs: Date.now() };
  const down = sizingMbps(result, 'down', sizing);
  const up = sizingMbps(result, 'up', sizing);
  return (
    <div className="card mb8">
      <details className="lat-details" open={open}>
        <summary className="card-title"><Router aria-hidden strokeWidth={1.75} />Reducing bufferbloat on your router<span className="meta">{open ? 'relevant to your result' : 'SQM, CAKE, FQ-CoDel'}</span></summary>
        <div className="lat-guide opt-body">
          <p>
            <b>Bufferbloat is a queue that grows when the line is full.</b> On most home connections that queue sits at the slowest link,
            usually the router/modem uplink or the ISP's equipment, where Windows can't reach it. The usual remedy is a router feature called
            <b> Smart Queue Management (SQM)</b>, using <b>CAKE</b> or <b>FQ-CoDel</b>: the router limits traffic slightly below the line's speed
            so the queue forms where it can manage it, and it serves small, latency-sensitive flows (game traffic, calls) ahead of bulk downloads.
          </p>
          <ol>
            <li>Find your real download and upload speeds: your plan, or several speed tests at different times.</li>
            <li>
              In your router, turn on SQM / Smart Queues and set the download and upload limits to <b>about 90%</b> of those speeds.
              {down && up ? <> GridLock's last valid test reached about <b className="num">{fmtMbps(down.mbps)}</b> down / <b className="num">{fmtMbps(up.mbps)}</b> Mbps up
                (90%: <b className="num">{fmtMbps(down.mbps * 0.9)}</b> / <b className="num">{fmtMbps(up.mbps * 0.9)}</b>). That is one run of GridLock's own traffic and may be below your line's speed{down.doubted || up.doubted ? ', and that run\'s load was in doubt' : ''}; prefer a figure you've seen repeatedly.</>
                : <> GridLock has no valid measurement of both directions to suggest figures from.</>}
              {' '}Try anywhere from 85% to 95%: lower means less lag, higher means more speed. The limit has to sit below your real line speed, or the modem's queue fills first and SQM never kicks in.
            </li>
            <li>Run this test again and compare the added delay, ideally over the same path and at a similar time of day.</li>
          </ol>
          <div className="lat-brands">
            <div><b>OpenWrt</b>: Network → SQM QoS, queue <code>cake</code> with <code>piece_of_cake.qos</code>.</div>
            <div><b>ASUS with Merlin firmware</b>: QoS → type <b>Cake</b>. On stock ASUS firmware try Traditional QoS or Bandwidth Limiter. Adaptive QoS alone often doesn't help with bloat, and QoS turns off hardware acceleration.</div>
            <div><b>UniFi</b>: Settings → Internet → Smart Queues. Older gateways may not keep up above roughly 300 Mbps.</div>
            <div><b>eero</b>: eero Labs → "Optimize for Conferencing and Gaming". Test with it on and off, as results vary.</div>
            <div><b>Netgear</b>: Anti-Bufferbloat / QoS. Often best on <b>upload only</b>, and it may cut speeds on faster plans.</div>
            <div><b>ISP-supplied router without SQM</b>: put it in <b>bridge / passthrough mode</b> and use your own SQM-capable router behind it.</div>
            <div><b>Gigabit and faster</b>: shaping at that speed needs a strong CPU. You may need a better router or a small dedicated box (OpenWrt on x86/ARM, OPNsense with FQ-CoDel limiters).</div>
          </div>
          <p className="lat-meta">
            Can't change the router? The switches above throttle this PC's own big uploaders and cap Windows Update downloads. That only
            limits traffic from this PC and doesn't remove the queue in the router, so re-run the test to see what it did.
          </p>
        </div>
      </details>
    </div>
  );
}

// ── Common tweaks ────────────────────────────────────────────────────
// Scoped claims: what each setting actually does, and that GridLock doesn't
// measure its effect. Not "never helps", not "always helps".
const MYTHS: { name: string; why: string }[] = [
  { name: "Nagle's algorithm / TCPNoDelay / TcpAckFrequency", why: 'Only affect TCP. Many competitive games (CS2, Valorant, Fortnite, Apex, Overwatch) send gameplay over UDP, where these settings don\'t apply. Might matter for some TCP-based games.' },
  { name: 'NetworkThrottlingIndex', why: 'Only limits packet processing while Windows multimedia playback is active, which can cap throughput on fast links. GridLock knows of no controlled evidence that it changes game ping.' },
  { name: 'SystemResponsiveness', why: 'A CPU reserve for the Windows multimedia scheduler, not a network setting. Microsoft documents that values below 10 are treated as 20.' },
  { name: 'Interrupt moderation off', why: 'Microsoft describes it as a workload-dependent trade-off: fewer interrupts and less CPU versus lower per-packet delay. The difference is small next to internet round-trip times on most systems and doesn\'t touch bufferbloat. GridLock doesn\'t measure it; if you try it, compare frame times and CPU load too.' },
  { name: 'Energy-Efficient / Green Ethernet off', why: 'The link wakes in microseconds. Turning it off can help if the link drops or renegotiates; it isn\'t a bufferbloat fix.' },
  { name: 'Bigger NIC buffers, flow control, LSO off', why: 'Adapter-level trade-offs, not bufferbloat fixes. Larger receive buffers mainly matter when the adapter reports discarded packets. GridLock doesn\'t measure their effect.' },
  { name: '"Fastest" DNS server', why: 'DNS affects how quickly a name is looked up when a connection opens, not the round trip of an established game connection.' },
  { name: 'DSCP / "QoS priority" for games', why: 'ISPs usually reset these markings. They only help if your own router runs a DSCP-aware shaper (for example CAKE diffserv).' },
];

function MythsCard() {
  return (
    <div className="card mb8">
      <details className="lat-details">
        <summary className="card-title"><Info aria-hidden strokeWidth={1.75} />Common "lower your ping" tweaks<span className="meta">{MYTHS.length} not applied here</span></summary>
        <div className="opt-card-sub lat-myth-sub">
          These appear in many guides. GridLock doesn't apply them as latency fixes: none of them addresses bufferbloat, and this test can't show their effect, if any, on your games.
        </div>
        {MYTHS.map((m) => (
          <div className="sec-item" key={m.name}>
            <span className="sec-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">{m.name}</div>
              <div className="sec-desc">{m.why}</div>
            </div>
            <span className="sec-badge badge-neutral">not a bufferbloat fix</span>
          </div>
        ))}
      </details>
    </div>
  );
}
