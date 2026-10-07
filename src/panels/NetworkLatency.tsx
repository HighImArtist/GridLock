// Network & Latency. A bufferbloat test (idle → download under load → upload
// under load, latency probed every 100 ms) against Cloudflare's public
// speed-test endpoints, graded like Waveform's test on the latency ADDED under
// load. A gateway ping alongside tells Wi-Fi/LAN delay apart from router/ISP
// queueing. Suggestions are ranked by real impact; the only switches are
// reversible, evidence-based changes. Placebo "latency tweaks" are listed as
// myths, not offered.
import { useEffect, useState } from 'react';
import {
  Activity, ArrowDown, ArrowUp, Cable, CircleCheck, Download, Gauge, History, Info, Play, RefreshCw, Router,
  Square, TriangleAlert, Upload, Wifi, Zap, type LucideIcon,
} from 'lucide-react';
import { invoke, listen } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { restartAsAdmin } from '../ui/elevation';
import { createStore, useStore } from '../ui/jobs';
import { Switch } from '../components/Controls';
import type {
  LatencyApplyResult, LatencyBottleneck, LatencyDetect, LatencyPhaseStats, LatencyProgress, LatencyResult,
} from '../types';

// ── Persistence (per-viewer convenience; never required) ──────────────
const HISTORY_KEY = 'gridlock.latency.history';
const LAST_KEY = 'gridlock.latency.last';
const HISTORY_MAX = 10;

interface HistoryEntry {
  t: number;
  grade: string | null;
  down_added: number | null;
  up_added: number | null;
  idle: number | null;
  down_mbps: number | null;
  up_mbps: number | null;
  bottleneck: LatencyBottleneck;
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
  const entry: HistoryEntry = {
    t: res.finished_at * 1000 || Date.now(),
    grade: res.grade,
    down_added: res.down_added_ms,
    up_added: res.up_added_ms,
    idle: res.idle.p50,
    down_mbps: res.down_mbps,
    up_mbps: res.up_mbps,
    bottleneck: res.bottleneck,
  };
  const next = [entry, ...history.get()].slice(0, HISTORY_MAX);
  history.set(next);
  saveJson(HISTORY_KEY, next);
  addAudit('LATENCY', `Bufferbloat grade ${res.grade ?? '?'} (+${fmtMs(res.down_added_ms)} ms down, +${fmtMs(res.up_added_ms)} ms up)`, 'ok');
}

// ── Formatting ────────────────────────────────────────────────────────
const fmtMs = (v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : v < 10 ? v.toFixed(1) : String(Math.round(v));
const fmtMbps = (v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : v < 10 ? v.toFixed(1) : String(Math.round(v));
const fmtPct = (v: number): string => (v === 0 ? '0' : v < 1 ? v.toFixed(1) : String(Math.round(v)));

const GRADE_TONE: Record<string, string> = { 'A+': 'ok', A: 'ok', B: 'warn', C: 'warn', D: 'danger', F: 'danger' };
const gradeBad = (g: string | null | undefined) => !!g && !['A+', 'A'].includes(g);

const PHASE_LABEL: Record<string, string> = { idle: 'Idle', download: 'Download', cooldown: 'Cooldown', upload: 'Upload' };
const PHASE_PLAN: { id: string; secs: number }[] = [
  { id: 'idle', secs: 5 }, { id: 'download', secs: 12 }, { id: 'cooldown', secs: 2 }, { id: 'upload', secs: 12 },
];
const TOTAL_SECS = PHASE_PLAN.reduce((a, p) => a + p.secs, 0);

const WHERE: Record<LatencyBottleneck, { text: string; tone: 'ok' | 'warn' | 'neutral' }> = {
  none: { text: 'No significant bloat. Your connection stays responsive when busy.', tone: 'ok' },
  router: { text: 'Your router/modem or ISP queue. Your Wi-Fi/LAN stayed fast, so the fix is on the router (SQM).', tone: 'warn' },
  lan: { text: 'Your Wi-Fi/LAN link. Your router itself got slower to answer under load.', tone: 'warn' },
  both: { text: 'Both your Wi-Fi/LAN link and the router/ISP queue add delay.', tone: 'warn' },
  unknown: { text: "Can't tell: your router didn't answer ping, so Wi-Fi/LAN delay can't be separated from router delay.", tone: 'neutral' },
};

const isWifi = (d: LatencyDetect | null) =>
  !!d && (!!d.wifi?.connected || d.adapter?.ndis === 9 || /802\.11|wireless|wi-?fi/i.test(`${d.adapter?.media ?? ''} ${d.adapter?.physical ?? ''}`));

// ── Panel ─────────────────────────────────────────────────────────────
export function NetworkLatency() {
  const { running, progress, result, error } = useStore(job);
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
    if (running) return;
    showConfirm('Run the latency test?',
      `About ${TOTAL_SECS} seconds. GridLock loads your connection through Cloudflare's public speed-test servers (speed.cloudflare.com), first downloading, then uploading, while measuring latency. On a fast line this can use up to about 1.5 GB down and 0.75 GB up; on a 100 Mbps line roughly 150 MB. Pause games, calls and big downloads first for a clean result.`,
      () => { void startTest(); }, undefined, { confirmLabel: 'Start test' });
  };
  const cancel = () => { void invoke('latency_cancel'); };

  const suggestions = buildSuggestions(detect, result);
  const showRouter = !!result && gradeBad(result.grade) && result.bottleneck !== 'lan';

  return (
    <>
      <div className="page-header">
        <div className="page-title">Network &amp; Latency</div>
        <div className="page-sub">
          Measures bufferbloat, the lag your connection adds when it's busy, then shows what actually lowers it. Most of the fix lives in your router, not in Windows.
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
              : <button type="button" className="btn btn-primary" onClick={start}><Play aria-hidden strokeWidth={1.75} /> {result ? 'Run again' : 'Start test'}</button>}
          </div>
        </div>
        <div className="opt-card-sub">
          Idle 5 s, then 6 parallel downloads for 12 s, a 2 s pause, then 4 parallel uploads for 12 s. Latency is probed every 100 ms with a TCP
          handshake to the Cloudflare edge, and your router is pinged at the same time. Grade = latency added under load, worse direction
          (A+ &lt;5 ms, A &lt;30, B &lt;60, C &lt;200, D &lt;400, F ≥400). Nothing is uploaded except filler data; no results are sent anywhere.
        </div>
        {running && <LiveProgress p={progress} />}
        {!running && error && <div className="opt-note opt-warn" role="status"><TriangleAlert size={14} strokeWidth={1.75} aria-hidden /> {error}</div>}
        {!running && result && <ResultView r={result} />}
        {!running && !result && !error && (
          <div className="opt-note">No test yet. Results are kept on this PC so you can compare before and after a router change.</div>
        )}
      </div>

      {hist.length > 0 && <HistoryCard entries={hist} />}

      <div className="card mb8">
        <div className="card-title"><Zap aria-hidden strokeWidth={1.75} />What will actually help<span className="meta">ranked by real impact</span></div>
        <div className="opt-card-sub">
          Detected from your connection and your last test. Switches are reversible: Windows settings are backed up to Restore Points first,
          and the upload throttle lasts only until Windows restarts.
        </div>
        {suggestions.length === 0
          ? <div className="opt-note opt-ok"><CircleCheck size={14} strokeWidth={1.75} aria-hidden /> {detect || result ? 'Nothing to fix from what GridLock can see.' : 'Detecting…'}</div>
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

      <RouterGuide open={showRouter} result={result} />
      <MythsCard />
    </>
  );
}

// ── Connection card ──────────────────────────────────────────────────
function ConnectionCard({ detect, detecting, result, onRefresh }: {
  detect: LatencyDetect | null; detecting: boolean; result: LatencyResult | null; onRefresh: () => void;
}) {
  const wifi = isWifi(detect);
  const w = detect?.wifi;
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
          <Spec k="Adapter" v={detect.adapter?.desc} />
          <Spec k="Type" v={detect.adapter ? (wifi ? 'Wi-Fi' : 'Ethernet') : null} />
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
        {p?.mbps != null && <span>Throughput <span className="num">{fmtMbps(p.mbps)} Mbps</span></span>}
      </div>
    </div>
  );
}

// ── Result ───────────────────────────────────────────────────────────
function ResultView({ r }: { r: LatencyResult }) {
  const tone = GRADE_TONE[r.grade ?? ''] ?? 'neutral';
  const where = WHERE[r.bottleneck] ?? WHERE.unknown;
  const rows: { id: string; label: string; icon: LucideIcon; s: LatencyPhaseStats; gw: LatencyPhaseStats | null; added: number | null; added90: number | null; mbps: number | null }[] = [
    { id: 'idle', label: 'Idle', icon: Activity, s: r.idle, gw: r.gw_idle, added: null, added90: null, mbps: null },
    { id: 'down', label: 'Download', icon: ArrowDown, s: r.download, gw: r.gw_download, added: r.down_added_ms, added90: r.down_added_p90_ms, mbps: r.down_mbps },
    { id: 'up', label: 'Upload', icon: ArrowUp, s: r.upload, gw: r.gw_upload, added: r.up_added_ms, added90: r.up_added_p90_ms, mbps: r.up_mbps },
  ];
  return (
    <>
      <div className="lat-headline">
        <div className={`lat-grade lat-${tone}`} aria-label={`Grade ${r.grade ?? 'unknown'}`}>{r.grade ?? '—'}</div>
        <div className="lat-summary">
          <div className="lat-sentence">
            Under load your latency rises by <b className="num">+{fmtMs(r.down_added_ms)} ms</b> on download and <b className="num">+{fmtMs(r.up_added_ms)} ms</b> on upload.
          </div>
          <div className="lat-big">
            <span><small>idle</small><span className="num">{fmtMs(r.idle.p50)}</span><small>ms</small></span>
            <span><small>down</small><span className="num">{fmtMbps(r.down_mbps)}</span><small>Mbps</small></span>
            <span><small>up</small><span className="num">{fmtMbps(r.up_mbps)}</span><small>Mbps</small></span>
          </div>
          {r.grade_capped_by_loss && <div className="lat-meta">Grade capped at C: more than 2% of probes were lost under load.</div>}
          <div className="lat-meta">
            {new Date(r.finished_at * 1000).toLocaleString()} · Cloudflare {r.colo ?? 'edge'} ({r.server_ip}) · idle latency is to the Cloudflare edge, not to your game server
          </div>
        </div>
      </div>

      <div className="lat-where">
        <span className={`sec-badge badge-${where.tone === 'neutral' ? 'neutral' : where.tone}`}>where the delay is</span>
        <span>{where.text}{r.gw_added_ms != null && <> Router ping rose <span className="num">+{fmtMs(r.gw_added_ms)} ms</span> under load.</>}</span>
      </div>

      <div className="lat-table-wrap">
        <table className="lat-table">
          <thead>
            <tr>
              <th>Phase</th><th className="r">Median</th><th className="r">90th %</th><th className="r">Jitter</th><th className="r">Loss</th>
              <th className="r">Added</th><th className="r">Speed</th><th className="r">Router ping</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.id}>
                <td><span className="lat-phase"><row.icon size={14} strokeWidth={1.75} aria-hidden />{row.label}</span></td>
                <td className="r num">{fmtMs(row.s.p50)} ms</td>
                <td className="r num">{fmtMs(row.s.p90)} ms</td>
                <td className="r num">{fmtMs(row.s.jitter)} ms</td>
                <td className="r num">{fmtPct(row.s.loss_pct)}%</td>
                <td className="r num">{row.added == null ? '—' : `+${fmtMs(row.added)} ms`}{row.added90 != null && <small className="lat-sub"> p90 +{fmtMs(row.added90)}</small>}</td>
                <td className="r num">{row.mbps == null ? '—' : `${fmtMbps(row.mbps)} Mbps`}</td>
                <td className="r num">{row.gw?.p50 != null ? `${fmtMs(row.gw.p50)} ms` : '—'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <Timeline r={r} />

      {r.warnings.map((w, i) => (
        <div key={i} className="opt-note opt-warn"><TriangleAlert size={14} strokeWidth={1.75} aria-hidden /> {w}</div>
      ))}
    </>
  );
}

function Timeline({ r }: { r: LatencyResult }) {
  if (!r.timeline.length) return null;
  const W = 600;
  const H = 72;
  const end = Math.max(1, ...r.phases.map((p) => p.end_ms), r.timeline[r.timeline.length - 1][0]);
  const vals = r.timeline.map(([, v]) => v).filter((v): v is number => v != null).sort((a, b) => a - b);
  const p98 = vals.length ? vals[Math.min(vals.length - 1, Math.floor(vals.length * 0.98))] : 1;
  const top = Math.max(10, p98 * 1.1);
  const x = (t: number) => (t / end) * W;
  const y = (v: number) => H - Math.min(1, v / top) * (H - 4) - 2;
  const pts = r.timeline.filter(([, v]) => v != null).map(([t, v]) => `${x(t).toFixed(1)},${y(v as number).toFixed(1)}`).join(' ');
  const lost = r.timeline.filter(([, v]) => v == null);
  return (
    <figure className="lat-chart" aria-label={`Latency over the test, scale 0 to ${Math.round(top)} ms`}>
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-hidden>
        {r.phases.filter((p) => p.name === 'download' || p.name === 'upload').map((p) => (
          <rect key={p.name} className={`lat-band lat-band-${p.name}`} x={x(p.start_ms)} y={0} width={Math.max(0, x(p.end_ms) - x(p.start_ms))} height={H} />
        ))}
        <polyline points={pts} />
        {lost.map(([t], i) => <line key={i} className="lat-lost" x1={x(t)} x2={x(t)} y1={0} y2={4} />)}
      </svg>
      <figcaption className="lat-chart-cap">
        {r.phases.filter((p) => p.name !== 'cooldown').map((p) => (
          <span key={p.name} style={{ left: `${(p.start_ms / end) * 100}%` }}>{PHASE_LABEL[p.name]}</span>
        ))}
        <span className="lat-chart-scale num">{Math.round(top)} ms</span>
      </figcaption>
    </figure>
  );
}

// ── History ──────────────────────────────────────────────────────────
function HistoryCard({ entries }: { entries: HistoryEntry[] }) {
  const clear = () => {
    history.set([]);
    try { localStorage.removeItem(HISTORY_KEY); } catch { /* ignore */ }
  };
  return (
    <div className="card mb8">
      <div className="card-title">
        <History aria-hidden strokeWidth={1.75} />
        Recent tests
        <div className="card-actions">
          <span className="meta">last {entries.length} on this PC · a single run varies by ±5–10 ms</span>
          <button type="button" className="btn btn-quiet" onClick={clear}>Clear</button>
        </div>
      </div>
      <div className="lat-table-wrap">
        <table className="lat-table">
          <thead>
            <tr><th>When</th><th>Grade</th><th className="r">Idle</th><th className="r">+Down</th><th className="r">+Up</th><th className="r">Speed down / up</th><th>Delay at</th></tr>
          </thead>
          <tbody>
            {entries.map((h) => (
              <tr key={h.t}>
                <td className="num">{new Date(h.t).toLocaleString()}</td>
                <td><span className={`lat-grade-sm lat-${GRADE_TONE[h.grade ?? ''] ?? 'neutral'}`}>{h.grade ?? '—'}</span></td>
                <td className="r num">{fmtMs(h.idle)} ms</td>
                <td className="r num">+{fmtMs(h.down_added)} ms</td>
                <td className="r num">+{fmtMs(h.up_added)} ms</td>
                <td className="r num">{fmtMbps(h.down_mbps)} / {fmtMbps(h.up_mbps)} Mbps</td>
                <td>{{ none: 'no bloat', router: 'router/ISP', lan: 'Wi-Fi/LAN', both: 'both', unknown: 'unknown' }[h.bottleneck] ?? 'unknown'}</td>
              </tr>
            ))}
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

function buildSuggestions(d: LatencyDetect | null, r: LatencyResult | null): Suggestion[] {
  const out: Suggestion[] = [];
  const wifi = isWifi(d);
  const worst = r ? Math.max(r.down_added_ms ?? 0, r.up_added_ms ?? 0) : 0;

  if (r && gradeBad(r.grade) && (r.bottleneck === 'router' || r.bottleneck === 'both' || r.bottleneck === 'unknown')) {
    out.push({
      id: 'sqm', impact: 'high', icon: Router,
      title: 'Turn on Smart Queue Management (SQM) on your router',
      desc: `Your latency rises by up to +${fmtMs(worst)} ms when the line is busy. That queue is in the router, modem or ISP, which Windows can't reach. SQM with CAKE or FQ-CoDel usually takes a D/F grade to A/A+. See the router steps below.`,
    });
  }
  if (r && (r.bottleneck === 'lan' || r.bottleneck === 'both')) {
    out.push({
      id: 'lan', impact: 'high', icon: Wifi,
      title: 'The delay builds up on your Wi-Fi/LAN link',
      desc: `Your router itself answered +${fmtMs(r.gw_added_ms)} ms slower under load. Use Ethernet, switch to 5/6 GHz, move closer to the router, or use a router with airtime fairness.`,
    });
  }
  if (d && wifi) {
    const w = d.wifi;
    const bits = [w?.band, w?.signal_pct != null ? `signal ${w.signal_pct}%` : null].filter(Boolean).join(', ');
    const tips = ['Ethernet removes Wi-Fi contention, retries and their spikes'];
    if (w?.band === '2.4 GHz') tips.push('if you must stay on Wi-Fi, use 5 or 6 GHz instead of 2.4 GHz');
    if (w?.signal_pct != null && w.signal_pct < 60) tips.push('a weak signal means retries and spikes; move closer or add an access point');
    out.push({
      id: 'ethernet', impact: 'high', icon: Cable,
      title: `You're on Wi-Fi${bits ? ` (${bits})` : ''}. Use Ethernet for games`,
      desc: `${tips.join('; ')}. Wi-Fi typically adds a few ms of median latency and much larger jitter.`,
    });
  }

  if (d) {
    const bgMbps = d.rx_bps != null ? (d.rx_bps + (d.tx_bps ?? 0)) / 1e6 : null;
    const busy = d.bulk_apps.length > 0 || (d.do_active ?? 0) > 0 || (bgMbps ?? 0) > 2;
    if (busy) {
      const parts: string[] = [];
      if (d.bulk_apps.length) parts.push(`running now: ${d.bulk_apps.join(', ')}`);
      if ((d.do_active ?? 0) > 0) parts.push(`${d.do_active} Windows Update / Store download(s) in progress`);
      if (bgMbps != null && bgMbps > 2) parts.push(`${fmtMbps(bgMbps)} Mbps of traffic while idle`);
      out.push({
        id: 'bulk', impact: 'high', icon: Download,
        title: 'Background transfers are using your connection',
        desc: `${parts.join('; ')}. Any app that fills the line fills the router queue too. Pause it while gaming, or set its own download/upload limit to about 80–90% of your speed (Steam: Settings → Downloads → Limit bandwidth).`,
      });
    }
    const doOn = d.do_caps.background_kbps != null || d.do_caps.foreground_kbps != null;
    const downMbps = r?.down_mbps ?? null;
    out.push({
      id: 'do_cap', impact: (d.do_active ?? 0) > 0 ? 'high' : 'medium', icon: Download,
      title: 'Cap Windows Update and Store downloads',
      desc: doOn
        ? `Delivery Optimization is capped at ${d.do_caps.background_kbps ?? '—'} KB/s background / ${d.do_caps.foreground_kbps ?? '—'} KB/s foreground. Turn off to restore the previous setting.`
        : `Limits Delivery Optimization to 80% of your measured download speed${downMbps ? ` (${fmtMbps(downMbps * 0.8)} Mbps)` : ''}, so updates can't fill the ISP queue mid-game. Updates still download, just not at full line rate.`,
      toggle: {
        id: 'do_cap', on: doOn, mbps: downMbps,
        disabledReason: !doOn && !downMbps ? 'Run the latency test first so the cap can be sized from your speed.' : undefined,
      },
    });
  }

  if (d && (r || (d.qos?.count ?? 0) > 0)) {
    const qosOn = (d.qos?.count ?? 0) > 0;
    const upMbps = r?.up_mbps ?? null;
    out.push({
      id: 'qos_upload', impact: r && (r.up_added_ms ?? 0) >= 30 ? 'medium' : 'low', icon: Upload,
      title: "Throttle this PC's bulk uploaders",
      desc: qosOn
        ? `Windows QoS is pacing OBS, OneDrive, Dropbox, Google Drive, torrent clients and Backblaze to ${d.qos?.bps ? fmtMbps(d.qos.bps / 1e6) : '—'} Mbps. Removed automatically when Windows restarts.`
        : `Uses Windows policy-based QoS to pace uploads from OBS, OneDrive, Dropbox, Google Drive, torrent clients and Backblaze to 85% of your upload speed${upMbps ? ` (${fmtMbps(upMbps * 0.85)} Mbps)` : ''}. It only helps with uploads from this PC, and it lasts until Windows restarts.`,
      toggle: {
        id: 'qos_upload', on: qosOn, mbps: upMbps,
        disabledReason: !d.elevated ? 'Needs administrator: restart GridLock as administrator.'
          : !qosOn && !upMbps ? 'Run the latency test first so the throttle can be sized from your upload speed.' : undefined,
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
          : `Power saving is set to level ${ac} when plugged in and ${dc} on battery (0 = Maximum Performance). Power-save naps add wake-up delay and ping spikes. The switch sets Maximum Performance for both.`,
        toggle: { id: 'wifi_power', on, mbps: null },
      });
    }
    out.push({
      id: 'scan', impact: 'medium', icon: Wifi,
      title: 'Regular ping spikes every few seconds or minutes on Wi-Fi?',
      desc: 'That pattern is Windows scanning for other networks in the background (common on Intel adapters). Close the Wi-Fi network list, turn off Location if unused, and set the adapter\'s "Roaming Aggressiveness" to Lowest on a single-router home (Device Manager → adapter → Advanced).',
    });
  }

  if (d?.autotuning && d.autotuning.toLowerCase() !== 'normal') {
    out.push({
      id: 'autotune', impact: 'low', icon: Info,
      title: `TCP receive auto-tuning is "${d.autotuning}"`,
      desc: 'Usually left over from an old "latency tweak". It lowers download speed and does nothing for ping. Restore the Windows default from an admin terminal: netsh int tcp set global autotuninglevel=normal',
    });
  }

  const rank = { high: 0, medium: 1, low: 2 };
  return out.map((s, i) => ({ s, i })).sort((a, b) => rank[a.s.impact] - rank[b.s.impact] || a.i - b.i).map((x) => x.s);
}

// ── Router guidance ──────────────────────────────────────────────────
function RouterGuide({ open, result }: { open: boolean; result: LatencyResult | null }) {
  const down = result?.down_mbps ?? null;
  const up = result?.up_mbps ?? null;
  return (
    <div className="card mb8">
      <details className="lat-details" open={open}>
        <summary className="card-title"><Router aria-hidden strokeWidth={1.75} />Fixing bufferbloat on your router<span className="meta">{open ? 'recommended for your result' : 'SQM, CAKE, FQ-CoDel'}</span></summary>
        <div className="lat-guide opt-body">
          <p>
            <b>Your connection gets slower to respond when it's busy.</b> Windows can't fix this. The delay builds up in your router or modem
            when uploads or downloads fill the line. The fix is a router feature called <b>Smart Queue Management (SQM)</b>, using <b>CAKE</b> or{' '}
            <b>FQ-CoDel</b>. It keeps the queue short by sending small, latency-sensitive packets (game traffic, calls) ahead of bulk downloads.
          </p>
          <ol>
            <li>Run this test and note your download and upload speeds.</li>
            <li>
              In your router, turn on SQM / Smart Queues and set the download and upload limits to <b>about 90%</b> of those speeds
              {down && up ? <> (here: about <b className="num">{fmtMbps(down * 0.9)}</b> down / <b className="num">{fmtMbps(up * 0.9)}</b> Mbps up)</> : null}.
              Try anywhere from 85% to 95%: lower means less lag, higher means more speed. The limit has to sit below your real line speed, or the modem's queue fills first and SQM never kicks in.
            </li>
            <li>Run this test again. Aim for <b>A or A+</b>.</li>
          </ol>
          <div className="lat-brands">
            <div><b>OpenWrt</b>: Network → SQM QoS, queue <code>cake</code> with <code>piece_of_cake.qos</code>.</div>
            <div><b>ASUS with Merlin firmware</b>: QoS → type <b>Cake</b>. On stock ASUS firmware try Traditional QoS or Bandwidth Limiter. Adaptive QoS alone usually doesn't fix bloat, and QoS turns off hardware acceleration.</div>
            <div><b>UniFi</b>: Settings → Internet → Smart Queues. Works best under about 300 Mbps on older gateways.</div>
            <div><b>eero</b>: eero Labs → "Optimize for Conferencing and Gaming". Test with it on and off, as results vary.</div>
            <div><b>Netgear</b>: Anti-Bufferbloat / QoS. Often best on <b>upload only</b>, and it may cut speeds above about 150 Mbps.</div>
            <div><b>ISP-supplied router without SQM</b>: put it in <b>bridge / passthrough mode</b> and use your own SQM-capable router behind it.</div>
            <div><b>Gigabit and faster</b>: shaping at that speed needs a strong CPU. You may need a better router or a small dedicated box (OpenWrt on x86/ARM, OPNsense with FQ-CoDel limiters).</div>
          </div>
          <p className="lat-meta">
            Can't change the router? The switches above throttle this PC's own big uploaders and cap Windows Update downloads. That only helps with traffic from this PC.
          </p>
        </div>
      </details>
    </div>
  );
}

// ── Myths ────────────────────────────────────────────────────────────
const MYTHS: { name: string; why: string }[] = [
  { name: "Nagle's algorithm / TCPNoDelay / TcpAckFrequency", why: 'Only affect TCP. Most competitive games (CS2, Valorant, Fortnite, Apex, Overwatch) use UDP, so their ping is unchanged. Might matter for a few older TCP-based MMOs.' },
  { name: 'NetworkThrottlingIndex', why: 'Only limits packet processing while Windows multimedia playback is active, which can cap throughput on fast links. It does not change ping.' },
  { name: 'SystemResponsiveness', why: 'A CPU scheduling reserve for multimedia tasks, not a network setting. Values below 10 are ignored anyway.' },
  { name: 'Interrupt moderation off', why: 'Saves microseconds per packet at the cost of more CPU and DPC load. That is invisible next to millisecond ping, and it does not touch bufferbloat.' },
  { name: 'Energy-Efficient / Green Ethernet off', why: 'Waking the link takes microseconds. Turning it off can help if your connection drops, but it is not a ping fix.' },
  { name: 'Bigger NIC buffers, flow control, LSO off', why: 'No latency benefit. Larger receive buffers only help if the adapter reports dropped packets.' },
  { name: '"Fastest" DNS server', why: 'DNS only affects how quickly a name is looked up when a connection opens. It has no effect on in-game ping.' },
  { name: 'DSCP / "QoS priority" for games', why: 'ISPs usually reset these markings. They only help if your own router runs a DSCP-aware shaper (for example CAKE diffserv).' },
  { name: 'Disabling TCP auto-tuning', why: 'Lowers download speed and does nothing for latency. Keep it at "normal".' },
];

function MythsCard() {
  return (
    <div className="card mb8">
      <details className="lat-details">
        <summary className="card-title"><Info aria-hidden strokeWidth={1.75} />Myths: little or no effect on game ping<span className="meta">{MYTHS.length} common tweaks</span></summary>
        <div className="opt-card-sub lat-myth-sub">
          These show up in every "lower your ping" guide. GridLock doesn't apply them as latency fixes, because they don't change the millisecond ping or bufferbloat grade you see.
        </div>
        {MYTHS.map((m) => (
          <div className="sec-item" key={m.name}>
            <span className="sec-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">{m.name}</div>
              <div className="sec-desc">{m.why}</div>
            </div>
            <span className="sec-badge badge-neutral">little or no effect</span>
          </div>
        ))}
      </details>
    </div>
  );
}
