// Network & Latency. A bufferbloat test (idle → download under load → upload
// under load, latency probed every 100 ms) against Cloudflare's public
// speed-test endpoints, graded like Waveform's test on the latency ADDED under
// load (median, with a p90 grade, max and spike count beside it). A direction
// is graded only when its load was really established; otherwise the result is
// shown as incomplete with the reasons, never as a grade. A gateway ping
// alongside gives a likely (not certain) split between Wi-Fi/LAN delay and
// router/ISP queueing. Suggestions are ranked by real impact; the only switches
// are reversible changes, and each says to re-run the test to see if it helped.
// Placebo "latency tweaks" are listed as myths, not offered.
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
  LatencyApplyResult, LatencyBottleneck, LatencyDetect, LatencyDirLoad, LatencyPhaseStats, LatencyProgress, LatencyResult,
} from '../types';

// ── Persistence (per-viewer convenience; never required) ──────────────
const HISTORY_KEY = 'gridlock.latency.history';
const LAST_KEY = 'gridlock.latency.last';
const HISTORY_MAX = 10;

// Fields after `bottleneck` were added later: entries saved by an older build
// don't have them and must still load.
interface HistoryEntry {
  t: number;
  /** Median grade; null when the run was incomplete. */
  grade: string | null;
  down_added: number | null;
  up_added: number | null;
  idle: number | null;
  down_mbps: number | null;
  up_mbps: number | null;
  bottleneck: LatencyBottleneck;
  grade_p90?: string | null;
  incomplete?: boolean;
  loss?: number | null;
  errors?: number | null;
  warnings?: number;
  colo?: string | null;
  server_ip?: string | null;
  gateway?: string | null;
  adapter?: string | null;
  adapter_desc?: string | null;
  medium?: string | null;
  band?: string | null;
  vpn?: boolean;
}

/** One-line path label: "Ethernet · Intel I225-V" / "Wi-Fi 5 GHz · … · VPN". */
function pathLabel(h: HistoryEntry): string {
  const kind = h.medium === 'wifi' ? `Wi-Fi${h.band ? ` ${h.band}` : ''}` : h.medium === 'ethernet' ? 'Ethernet' : h.medium === 'tunnel' ? 'Tunnel' : null;
  return [kind, h.adapter_desc || h.adapter, h.vpn ? 'VPN' : null].filter(Boolean).join(' · ') || 'unknown';
}

/**
 * Why `h` isn't directly comparable with `ref` (the newest run): a different
 * Cloudflare edge, adapter, Wi-Fi band or VPN state. Unknown (old entries
 * without context) is not treated as different. Empty = comparable.
 */
function pathDifferences(h: HistoryEntry, ref: HistoryEntry): string[] {
  const out: string[] = [];
  const differs = (a: string | null | undefined, b: string | null | undefined) => !!a && !!b && a !== b;
  if (differs(h.colo, ref.colo)) out.push(`edge ${h.colo} vs ${ref.colo}`);
  if (differs(h.adapter_desc || h.adapter, ref.adapter_desc || ref.adapter)) out.push('different adapter');
  else if (differs(h.medium, ref.medium)) out.push('different connection type');
  else if (differs(h.band, ref.band)) out.push(`${h.band} vs ${ref.band}`);
  if (h.vpn != null && ref.vpn != null && h.vpn !== ref.vpn) out.push(h.vpn ? 'over a VPN' : 'without the VPN');
  return out;
}

function historyEntry(res: LatencyResult): HistoryEntry {
  const p = res.path;
  const loss = [res.down_load?.valid ? res.download.loss_pct : null, res.up_load?.valid ? res.upload.loss_pct : null]
    .filter((x): x is number => x != null);
  return {
    t: res.finished_at * 1000 || Date.now(),
    grade: res.incomplete ? null : res.grade,
    grade_p90: res.incomplete ? null : res.grade_p90 ?? null,
    incomplete: !!res.incomplete || !res.grade,
    down_added: res.down_added_ms,
    up_added: res.up_added_ms,
    idle: res.idle.p50,
    down_mbps: res.down_mbps,
    up_mbps: res.up_mbps,
    bottleneck: res.bottleneck,
    loss: loss.length ? Math.max(...loss) : null,
    errors: (res.idle.errors ?? 0) + (res.download.errors ?? 0) + (res.upload.errors ?? 0)
      + (res.down_load?.errors ?? 0) + (res.up_load?.errors ?? 0),
    warnings: res.warnings.length,
    colo: res.colo,
    server_ip: res.server_ip,
    gateway: res.gateway,
    adapter: p?.adapter ?? null,
    adapter_desc: p?.adapter_desc ?? null,
    medium: p?.medium ?? null,
    band: p?.band ?? null,
    vpn: p ? p.vpn : undefined,
  };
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
  const entry = historyEntry(res);
  const next = [entry, ...history.get()].slice(0, HISTORY_MAX);
  history.set(next);
  saveJson(HISTORY_KEY, next);
  if (entry.incomplete) {
    addAudit('LATENCY', `Bufferbloat test incomplete, no grade: ${(res.incomplete_reasons ?? []).join(' ') || 'load not established in both directions'}`, 'warn');
  } else {
    addAudit('LATENCY',
      `Bufferbloat grade ${res.grade} median / ${res.grade_p90 ?? '?'} p90 (+${fmtMs(res.down_added_ms)} ms down, +${fmtMs(res.up_added_ms)} ms up)${res.warnings.length ? `, ${res.warnings.length} warning(s)` : ''}`,
      res.warnings.length ? 'warn' : 'ok');
  }
}

/** Measured speed usable for sizing a cap: only from a direction whose load was established. */
const validMbps = (r: LatencyResult | null, dir: 'down' | 'up'): number | null => {
  if (!r) return null;
  const d = dir === 'down' ? r.down_load : r.up_load;
  // Results from older builds have no validity info: don't size from them.
  if (!d?.valid) return null;
  return dir === 'down' ? r.down_mbps : r.up_mbps;
};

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
  none: { text: 'No significant bloat at the median. Your connection stays responsive when busy.', tone: 'ok' },
  router: { text: 'Most likely your router/modem or ISP queue: the router answered ping about as fast as at idle, so the delay builds up past it. Router SQM is the usual fix.', tone: 'warn' },
  lan: { text: 'Most likely your Wi-Fi/LAN link: the router itself got clearly slower to answer under load.', tone: 'warn' },
  both: { text: 'Likely both: the router got slower to answer under load, and the internet path added clearly more on top.', tone: 'warn' },
  unknown: { text: "Can't tell where the delay builds up from this run.", tone: 'neutral' },
};
const WHERE_CAVEAT = 'Routers answer ping at low priority, so the router timing is an indication, not proof.';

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
  const showRouter = !!result && !result.incomplete && gradeBad(result.grade) && result.bottleneck !== 'lan';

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
          Idle 5 s, then 6 parallel downloads for 12 s, a 2 s pause, then 4 parallel uploads for 12 s. Every 100 ms GridLock times a TCP
          connect to the Cloudflare edge (not your game server) and pings your router. The timing is taken in Windows user space, so a
          busy PC can add delay of its own. Grade = median latency added under load, worse direction (A+ &lt;5 ms, A &lt;30, B &lt;60,
          C &lt;200, D &lt;400, F ≥400), with the same scale on the 90th percentile beside it. Both directions must load the line
          properly or there's no grade. Nothing is uploaded except filler data; no results are sent anywhere.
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
          and the upload throttle lasts only until Windows restarts. None of them removes bufferbloat on the internet link; re-run the test after a change to see if it helped.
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
        {p?.mbps != null && <span>Throughput (GridLock's streams) <span className="num">{fmtMbps(p.mbps)} Mbps</span></span>}
      </div>
    </div>
  );
}

// ── Result ───────────────────────────────────────────────────────────
function ResultView({ r }: { r: LatencyResult }) {
  const incomplete = !!r.incomplete || !r.grade;
  const tone = incomplete ? 'neutral' : GRADE_TONE[r.grade ?? ''] ?? 'neutral';
  const tone90 = GRADE_TONE[r.grade_p90 ?? ''] ?? 'neutral';
  const where = WHERE[r.bottleneck] ?? WHERE.unknown;
  const showP99 = (s: LatencyPhaseStats) => s.p99 != null && s.samples >= 200;
  const anyP99 = [r.idle, r.download, r.upload].some(showP99);
  const rows: {
    id: string; label: string; icon: LucideIcon; s: LatencyPhaseStats; gw: LatencyPhaseStats | null;
    added: number | null; added90: number | null; load: LatencyDirLoad | undefined; mbps: number | null;
  }[] = [
    { id: 'idle', label: 'Idle', icon: Activity, s: r.idle, gw: r.gw_idle, added: null, added90: null, load: undefined, mbps: null },
    { id: 'down', label: 'Download', icon: ArrowDown, s: r.download, gw: r.gw_download, added: r.down_added_ms, added90: r.down_added_p90_ms, load: r.down_load, mbps: r.down_mbps },
    { id: 'up', label: 'Upload', icon: ArrowUp, s: r.upload, gw: r.gw_upload, added: r.up_added_ms, added90: r.up_added_p90_ms, load: r.up_load, mbps: r.up_mbps },
  ];
  const ifaceSpeed = r.down_load?.mbps_source === 'interface' || r.up_load?.mbps_source === 'interface';
  const dirNotes = [r.down_load, r.up_load].flatMap((d) => (d && d.valid ? d.notes : []));
  return (
    <>
      <div className="lat-headline">
        {incomplete ? (
          <div className="lat-grade lat-neutral lat-grade-none" aria-label="No grade: incomplete test">—</div>
        ) : (
          <div className="lat-grades">
            <div className={`lat-grade lat-${tone}`} aria-label={`Median grade ${r.grade}`}>{r.grade}<small>median</small></div>
            <div className={`lat-grade lat-grade-p90 lat-${tone90}`} aria-label={`90th percentile grade ${r.grade_p90 ?? 'unknown'}`}>{r.grade_p90 ?? '—'}<small>p90</small></div>
          </div>
        )}
        <div className="lat-summary">
          {incomplete ? (
            <div className="lat-sentence"><b>Incomplete test: no grade.</b> The connection wasn't loaded properly in both directions, so a grade would be misleading.</div>
          ) : (
            <div className="lat-sentence">
              Under load your median latency rises by <b className="num">+{fmtMs(r.down_added_ms)} ms</b> on download and <b className="num">+{fmtMs(r.up_added_ms)} ms</b> on upload
              {(r.down_added_p90_ms != null || r.up_added_p90_ms != null) && <> (90th percentile <b className="num">+{fmtMs(r.down_added_p90_ms)}</b> / <b className="num">+{fmtMs(r.up_added_p90_ms)} ms</b>)</>}.
            </div>
          )}
          <div className="lat-big">
            <span><small>idle</small><span className="num">{fmtMs(r.idle.p50)}</span><small>ms</small></span>
            <span><small>down</small><span className="num">{fmtMbps(r.down_mbps)}</span><small>Mbps</small></span>
            <span><small>up</small><span className="num">{fmtMbps(r.up_mbps)}</span><small>Mbps</small></span>
          </div>
          {r.grade_capped_by_loss && !incomplete && <div className="lat-meta">Median grade capped at C: more than 2% of probes were lost under load.</div>}
          <div className="lat-meta">
            {new Date(r.finished_at * 1000).toLocaleString()} · TCP connect time to Cloudflare {r.colo ?? 'edge'} ({r.server_ip}), not to your game server
            {ifaceSpeed && <> · speed = adapter throughput, includes other traffic</>}
          </div>
        </div>
      </div>

      {incomplete && (
        <div className="opt-note opt-warn lat-incomplete" role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div>
            <b>Why there's no grade</b>
            <ul>{(r.incomplete_reasons?.length ? r.incomplete_reasons : ['This result was saved by an older version without validity checks. Run the test again.']).map((x, i) => <li key={i}>{x}</li>)}</ul>
          </div>
        </div>
      )}

      {!incomplete && (
        <div className="lat-where">
          <span className={`sec-badge badge-${where.tone === 'neutral' ? 'neutral' : where.tone}`}>where the delay likely is</span>
          <span>
            {where.text}
            {r.gw_added_ms != null && r.bottleneck !== 'none' && <> Router ping rose <span className="num">+{fmtMs(r.gw_added_ms)} ms</span>{r.bottleneck_dir ? ` during ${r.bottleneck_dir}` : ''}.</>}
            {r.bottleneck === 'unknown' && r.bottleneck_note && <> {r.bottleneck_note}</>}
            {r.bottleneck !== 'none' && <span className="lat-meta"> {WHERE_CAVEAT}</span>}
          </span>
        </div>
      )}

      <div className="lat-table-wrap">
        <table className="lat-table">
          <thead>
            <tr>
              <th>Phase</th><th className="r">Median</th><th className="r">90th %</th>{anyP99 && <th className="r">99th %</th>}<th className="r">Max</th>
              <th className="r">Jitter</th><th className="r" title="Probes more than 50 ms above the idle median (lost probes count)">Spikes</th>
              <th className="r" title="No answer within 1 s">Lost</th><th className="r" title="Probes that failed straight away (refused/unreachable); not counted as latency or loss">Errors</th>
              <th className="r">Added (median)</th><th className="r">Speed</th><th className="r">Router ping</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const invalid = row.load ? !row.load.valid : false;
              return (
                <tr key={row.id} className={invalid ? 'lat-row-invalid' : undefined}>
                  <td><span className="lat-phase"><row.icon size={14} strokeWidth={1.75} aria-hidden />{row.label}{invalid && <span className="sec-badge badge-warn">not valid</span>}</span></td>
                  <td className="r num">{fmtMs(row.s.p50)} ms</td>
                  <td className="r num">{fmtMs(row.s.p90)} ms</td>
                  {anyP99 && <td className="r num">{showP99(row.s) ? `${fmtMs(row.s.p99)} ms` : '—'}</td>}
                  <td className="r num">{row.s.max != null ? `${fmtMs(row.s.max)} ms` : '—'}</td>
                  <td className="r num">{fmtMs(row.s.jitter)} ms</td>
                  <td className="r num">{row.s.spikes ?? '—'}</td>
                  <td className="r num">{fmtPct(row.s.loss_pct)}%</td>
                  <td className="r num">{row.s.errors ?? '—'}</td>
                  <td className="r num">{row.added == null ? '—' : `+${fmtMs(row.added)} ms`}{row.added90 != null && <small className="lat-sub"> p90 +{fmtMs(row.added90)}</small>}</td>
                  <td className="r num">{row.mbps == null ? '—' : `${fmtMbps(row.mbps)} Mbps`}{row.load?.mbps_source === 'app' && <small className="lat-sub"> app</small>}</td>
                  <td className="r num">{row.gw?.p50 != null ? `${fmtMs(row.gw.p50)} ms` : '—'}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      <Timeline r={r} />

      {[...dirNotes, ...r.warnings].map((w, i) => (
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
  const ref = entries[0];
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
            <tr>
              <th>When</th><th>Grade</th><th className="r">Idle</th><th className="r">+Down</th><th className="r">+Up</th>
              <th className="r">Speed down / up</th><th>Delay likely at</th><th>Path</th>
            </tr>
          </thead>
          <tbody>
            {entries.map((h, i) => {
              const diff = i === 0 ? [] : pathDifferences(h, ref);
              const incomplete = !!h.incomplete;
              return (
                <tr key={`${h.t}-${i}`} className={diff.length ? 'lat-row-diff' : undefined}>
                  <td className="num">{new Date(h.t).toLocaleString()}</td>
                  <td>
                    {incomplete
                      ? <span className="sec-badge badge-neutral">incomplete</span>
                      : <span className="lat-grade-sm-pair">
                          <span className={`lat-grade-sm lat-${GRADE_TONE[h.grade ?? ''] ?? 'neutral'}`} title="median">{h.grade ?? '—'}</span>
                          {h.grade_p90 && <span className={`lat-grade-sm lat-${GRADE_TONE[h.grade_p90] ?? 'neutral'}`} title="90th percentile"> / {h.grade_p90}</span>}
                        </span>}
                  </td>
                  <td className="r num">{fmtMs(h.idle)} ms</td>
                  <td className="r num">{h.down_added == null ? '—' : `+${fmtMs(h.down_added)} ms`}</td>
                  <td className="r num">{h.up_added == null ? '—' : `+${fmtMs(h.up_added)} ms`}</td>
                  <td className="r num">{fmtMbps(h.down_mbps)} / {fmtMbps(h.up_mbps)} Mbps</td>
                  <td>{incomplete ? '—' : ({ none: 'no bloat', router: 'router/ISP', lan: 'Wi-Fi/LAN', both: 'both', unknown: 'unknown' }[h.bottleneck] ?? 'unknown')}</td>
                  <td className="lat-path">
                    <span>{h.colo ? `${h.colo} · ` : ''}{pathLabel(h)}</span>
                    {diff.length > 0 && (
                      <span className="sec-badge badge-warn" title={diff.join(', ')}>different path, not directly comparable</span>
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

const RERUN = 'Re-run the test to see if it helped. It only touches traffic from this PC; bufferbloat on the internet link itself is fixed with SQM on the router.';

function buildSuggestions(d: LatencyDetect | null, r: LatencyResult | null): Suggestion[] {
  const out: Suggestion[] = [];
  const wifi = isWifi(d);
  // Grade-based advice only from a complete run.
  const graded = r && !r.incomplete && r.grade ? r : null;
  const worst = graded ? Math.max(graded.down_added_ms ?? 0, graded.up_added_ms ?? 0) : 0;

  if (graded && gradeBad(graded.grade) && (graded.bottleneck === 'router' || graded.bottleneck === 'both' || graded.bottleneck === 'unknown')) {
    out.push({
      id: 'sqm', impact: 'high', icon: Router,
      title: 'Turn on Smart Queue Management (SQM) on your router',
      desc: `Your median latency rises by up to +${fmtMs(worst)} ms when the line is busy. ${graded.bottleneck === 'router' ? 'The router answered ping normally, so the queue is most likely in the router, modem or ISP' : 'The queue is most likely in the router, modem or ISP'}, which Windows can't reach. SQM with CAKE or FQ-CoDel usually takes a D/F grade to A/A+. See the router steps below.`,
    });
  }
  if (graded && (graded.bottleneck === 'lan' || graded.bottleneck === 'both')) {
    out.push({
      id: 'lan', impact: 'high', icon: Wifi,
      title: 'The delay likely builds up on your Wi-Fi/LAN link',
      desc: `Your router answered +${fmtMs(graded.gw_added_ms)} ms slower under load${graded.bottleneck_dir ? ` (${graded.bottleneck_dir})` : ''}. ${WHERE_CAVEAT} If it repeats, try Ethernet, 5/6 GHz, moving closer to the router, or a router with airtime fairness.`,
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
    const trafficSeen = bgMbps != null && bgMbps > 2;
    const doActive = (d.do_active ?? 0) > 0;
    if (trafficSeen || doActive) {
      const parts: string[] = [];
      if (trafficSeen) parts.push(`${fmtMbps(bgMbps)} Mbps of traffic measured while idle`);
      if (doActive) parts.push(`${d.do_active} Windows Update / Store download(s) in progress`);
      if (d.bulk_apps.length) parts.push(`running now: ${d.bulk_apps.join(', ')}`);
      out.push({
        id: 'bulk', impact: 'high', icon: Download,
        title: 'Background transfers are using your connection',
        desc: `${parts.join('; ')}. Any app that fills the line fills the router queue too. Pause it while gaming, or set its own download/upload limit to about 80–90% of your speed (Steam: Settings → Downloads → Limit bandwidth).`,
      });
    } else if (d.bulk_apps.length) {
      out.push({
        id: 'bulk', impact: 'low', icon: Download,
        title: 'Apps that often transfer in the background are running',
        desc: `Running now: ${d.bulk_apps.join(', ')}. No significant traffic was measured just now${bgMbps == null ? ' (the adapter counters weren\'t readable)' : ''}, but if one starts a download or sync mid-game it fills the router queue. Pause it or set its own bandwidth limit to about 80–90% of your speed.`,
      });
    }
    const doOn = d.do_caps.background_kbps != null || d.do_caps.foreground_kbps != null;
    const downMbps = validMbps(r, 'down');
    out.push({
      id: 'do_cap', impact: doActive ? 'high' : 'medium', icon: Download,
      title: 'Cap Windows Update and Store downloads',
      desc: doOn
        ? `Delivery Optimization is capped at ${d.do_caps.background_kbps ?? '—'} KB/s background / ${d.do_caps.foreground_kbps ?? '—'} KB/s foreground. Turn off to restore the previous setting.`
        : `Limits Delivery Optimization to 80% of your measured download speed${downMbps ? ` (${fmtMbps(downMbps * 0.8)} Mbps)` : ''}, so Windows updates can't fill the line mid-game. Updates still download, just not at full line rate. ${RERUN}`,
      toggle: {
        id: 'do_cap', on: doOn, mbps: downMbps,
        disabledReason: !doOn && !downMbps ? 'Run a complete latency test first so the cap can be sized from a valid download measurement.' : undefined,
      },
    });
  }

  if (d && (r || (d.qos?.count ?? 0) > 0)) {
    const qosOn = (d.qos?.count ?? 0) > 0;
    const upMbps = validMbps(r, 'up');
    const running = d.qos_running ?? [];
    const n = Math.max(1, running.length);
    const covered = qosOn ? (d.qos?.apps ?? []) : running;
    out.push({
      id: 'qos_upload', impact: graded && (graded.up_added_ms ?? 0) >= 30 ? 'medium' : 'low', icon: Upload,
      title: "Throttle this PC's bulk uploaders",
      desc: qosOn
        ? `Windows QoS is pacing uploads from ${covered.length ? covered.join(', ') : `${d.qos?.count} app(s)`} to ${d.qos?.bps ? fmtMbps(d.qos.bps / 1e6) : '—'} Mbps each. Removed automatically when Windows restarts. ${RERUN}`
        : running.length
          ? `Uses Windows policy-based QoS on the bulk uploaders running now (${running.join(', ')}), sharing one budget of 85% of your measured upload${upMbps ? `: about ${fmtMbps((upMbps * 0.85) / n)} Mbps each` : ''}. It doesn't cover other devices or apps started later, and lasts until Windows restarts. ${RERUN}`
          : 'None of the bulk uploaders this covers (OBS, OneDrive, Dropbox, Google Drive, torrent clients, Backblaze) is running right now, so there is nothing to throttle.',
      toggle: {
        id: 'qos_upload', on: qosOn, mbps: upMbps,
        disabledReason: !d.elevated ? 'Needs administrator: restart GridLock as administrator.'
          : !qosOn && !running.length ? 'None of the listed bulk uploaders is running.'
          : !qosOn && !upMbps ? 'Run a complete latency test first so the throttle can be sized from a valid upload measurement.' : undefined,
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
          : `Power saving is set to level ${ac} when plugged in and ${dc} on battery (0 = Maximum Performance). Power-save naps can add wake-up delay and ping spikes. The switch sets Maximum Performance for both. ${RERUN}`,
        toggle: { id: 'wifi_power', on, mbps: null },
      });
    }
    // Only when the last run actually showed repeated, isolated spikes.
    if ((r?.isolated_spikes ?? 0) >= 2) {
      out.push({
        id: 'scan', impact: 'medium', icon: Wifi,
        title: `Your last test showed ${r?.isolated_spikes} short, isolated ping spikes`,
        desc: 'One possible cause on Wi-Fi is Windows scanning for other networks in the background (seen often on Intel adapters). If the spikes keep coming back, try closing the Wi-Fi network list, turning off Location if unused, and setting the adapter\'s "Roaming Aggressiveness" to Lowest on a single-router home (Device Manager → adapter → Advanced), then re-run the test.',
      });
    }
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
            Can't change the router? The switches above throttle this PC's own big uploaders and cap Windows Update downloads. That only
            limits traffic from this PC and doesn't remove the queue in the router, so re-run the test to see if it helped. SQM on the router remains the real fix.
          </p>
        </div>
      </details>
    </div>
  );
}

// ── Myths ────────────────────────────────────────────────────────────
const MYTHS: { name: string; why: string }[] = [
  { name: "Nagle's algorithm / TCPNoDelay / TcpAckFrequency", why: 'Only affect TCP. Most competitive games (CS2, Valorant, Fortnite, Apex, Overwatch) use UDP, so their ping is unchanged. Might matter for a few older TCP-based MMOs.' },
  { name: 'NetworkThrottlingIndex', why: 'Only limits packet processing while Windows multimedia playback is active, which can cap throughput on fast links. There is no controlled evidence that it changes game ping.' },
  { name: 'SystemResponsiveness', why: 'A CPU reserve for the Windows multimedia scheduler, not a network setting. Microsoft documents that values below 10 are treated as 20.' },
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
