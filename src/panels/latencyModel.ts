// Network & Latency: the evidence rules the panel applies to results, kept free
// of React so they can be tested on their own (tools/test-latency-model.mjs).
//
// Three questions are kept apart on purpose:
//   • Is this result current evidence? (schema; older saves are legacy)
//   • What does it support? (verdict; a good grade is only "low at the speed
//     reached", never proof the line was full)
//   • Is a figure fit to SIZE a change? (only a valid direction's own goodput)
import type {
  LatencyBottleneck, LatencyDetect, LatencyDirLoad, LatencyPath, LatencyResult, LatencyVerdict, WlanIface,
} from '../types';

/** Measurement-rules version this UI understands (latency.rs SCHEMA). */
export const SCHEMA = 2;

export const isCurrent = (r: { schema?: number } | null | undefined): boolean => (r?.schema ?? 0) >= SCHEMA;

export type ShownVerdict = LatencyVerdict | 'legacy';

/** What a saved result supports. Anything without the current schema is legacy. */
export function verdictOf(r: LatencyResult | null | undefined): ShownVerdict | null {
  if (!r) return null;
  if (!isCurrent(r)) return 'legacy';
  if (!r.grade || r.incomplete) return 'incomplete';
  return r.verdict ?? 'incomplete';
}

/** A current-schema result with a grade, or null. Grade-based advice only uses this. */
export function gradedResult(r: LatencyResult | null | undefined): LatencyResult | null {
  const v = verdictOf(r);
  return v === 'delay' || v === 'low_at_load' || v === 'provisional' ? (r as LatencyResult) : null;
}

const dirLoad = (r: LatencyResult, dir: 'down' | 'up'): LatencyDirLoad | undefined => (dir === 'down' ? r.down_load : r.up_load);

/**
 * A speed fit to size an applied limit (DO cap, QoS throttle, router SQM
 * suggestion): current schema (GridLock's own goodput, not adapter-wide
 * traffic), from a VALID direction. `doubted` = the load may have fallen short,
 * so the figure may underestimate the line. One run is still one run.
 */
export function sizingMbps(
  r: LatencyResult | null | undefined,
  dir: 'down' | 'up',
  ctx?: SizingContext,
): { mbps: number; doubted: boolean } | null {
  if (!r || !isCurrent(r)) return null;
  if (ctx && sizingBlock(r, ctx)) return null;
  const d = dirLoad(r, dir);
  if (!d?.valid) return null;
  const m = dir === 'down' ? r.down_mbps : r.up_mbps;
  if (m == null || !Number.isFinite(m) || m <= 0) return null;
  return { mbps: m, doubted: (d.doubts?.length ?? 0) > 0 };
}

/** What a speed is about to size: the live route now, and the clock. */
export interface SizingContext {
  /** The adapter the route to the internet uses right now (detection). */
  live: LatencyPath | null | undefined;
  nowMs: number;
}

/** A measurement older than this doesn't size a limit: connections change. */
export const SIZING_MAX_AGE_MS = 60 * 60 * 1000;

/** Same connection, as far as GridLock can tell: adapter alias + hardware,
 *  medium, Wi-Fi band and VPN state all match. */
export function samePath(a: LatencyPath | null | undefined, b: LatencyPath | null | undefined): boolean {
  if (!a || !b) return false;
  return a.adapter === b.adapter
    && a.adapter_desc === b.adapter_desc
    && a.medium === b.medium
    && !!a.vpn === !!b.vpn
    && (a.medium !== 'wifi' || a.band === b.band);
}

/** Why a result may NOT size a limit right now (null = it may): too old, or
 *  measured on a different connection than the one in use. */
export function sizingBlock(r: LatencyResult | null | undefined, ctx: SizingContext): string | null {
  if (!r || !isCurrent(r)) return null; // sizingMbps already refuses these
  const age = ctx.nowMs - (r.finished_at ?? 0) * 1000;
  if (!(r.finished_at > 0) || age > SIZING_MAX_AGE_MS || age < -60_000) {
    return 'The last complete test is over an hour old. Run it again so the limit matches your connection now.';
  }
  if (!ctx.live) return "GridLock can't see which connection is in use right now, so it can't confirm the last test was on it. Refresh, or run the test again.";
  if (!samePath(r.path ?? null, ctx.live)) {
    return 'The last test ran on a different connection (adapter, Wi-Fi band or VPN changed). Run the test again on this one.';
  }
  return null;
}

/** Only "disabled" pins the receive window; the restricted levels still let it grow. */
export function tcpLevelIsFixedWindow(level: string | null | undefined): boolean {
  return (level ?? '').toLowerCase() === 'disabled';
}

// ── History ───────────────────────────────────────────────────────────

export interface HistoryEntry {
  t: number;
  /** Measurement-rules version; missing = saved by an older build (legacy). */
  schema?: number;
  verdict?: LatencyVerdict;
  /** Median grade; null when the run was incomplete. */
  grade: string | null;
  grade_p90?: string | null;
  grade_is_bound?: boolean;
  down_added: number | null;
  up_added: number | null;
  idle: number | null;
  down_mbps: number | null;
  up_mbps: number | null;
  down_valid?: boolean;
  up_valid?: boolean;
  doubts?: number;
  bottleneck: LatencyBottleneck;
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

export function historyEntry(res: LatencyResult): HistoryEntry {
  const p = res.path;
  const v = verdictOf(res);
  const graded = v === 'delay' || v === 'low_at_load' || v === 'provisional';
  const loss = [res.down_load?.valid ? res.download.loss_pct : null, res.up_load?.valid ? res.upload.loss_pct : null]
    .filter((x): x is number => x != null);
  return {
    t: res.finished_at * 1000 || Date.now(),
    schema: res.schema,
    verdict: v === 'legacy' || v == null ? undefined : v,
    grade: graded ? res.grade : null,
    grade_p90: graded ? res.grade_p90 ?? null : null,
    grade_is_bound: graded ? !!res.grade_is_bound : undefined,
    incomplete: !graded,
    down_added: res.down_added_ms,
    up_added: res.up_added_ms,
    idle: res.idle.p50,
    down_mbps: res.down_mbps,
    up_mbps: res.up_mbps,
    down_valid: !!res.down_load?.valid,
    up_valid: !!res.up_load?.valid,
    doubts: res.load_doubts?.length ?? 0,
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

/** How a saved entry should be shown: legacy entries keep their grade only as history. */
export function historyVerdict(h: HistoryEntry): ShownVerdict {
  if (!isCurrent(h)) return 'legacy';
  return h.incomplete || !h.grade ? 'incomplete' : h.verdict ?? 'incomplete';
}

export interface PathComparison {
  /** same = every compared field known and equal; different = at least one known difference; unknown = can't tell. */
  status: 'same' | 'different' | 'unknown';
  differences: string[];
  unknown: string[];
}

/**
 * Whether two runs went over the same path, from what was recorded. A known
 * difference wins; a missing field is "unknown", never "same"; two runs over a
 * VPN can't be shown to share the route behind it.
 */
export function comparePaths(h: HistoryEntry, ref: HistoryEntry): PathComparison {
  const differences: string[] = [];
  const unknown: string[] = [];
  const known = (v: string | null | undefined): v is string => v != null && v !== '';
  const field = (label: string, a: string | null | undefined, b: string | null | undefined, diff: string) => {
    if (!known(a) || !known(b)) unknown.push(label);
    else if (a !== b) differences.push(diff);
  };
  field('Cloudflare edge', h.colo, ref.colo, `edge ${h.colo} vs ${ref.colo}`);
  field('test address', h.server_ip, ref.server_ip, `test address ${h.server_ip} vs ${ref.server_ip}`);
  // Adapter identity: Windows alias AND hardware description (two identical
  // NICs share a description; an alias can be renamed).
  const ida = [h.adapter, h.adapter_desc];
  const idb = [ref.adapter, ref.adapter_desc];
  if (ida.every(known) && idb.every(known)) {
    if (ida[0] !== idb[0] || ida[1] !== idb[1]) differences.push('different adapter');
  } else if (known(h.adapter_desc) && known(ref.adapter_desc) && h.adapter_desc !== ref.adapter_desc) {
    differences.push('different adapter');
  } else {
    unknown.push('adapter');
  }
  field('connection type', h.medium, ref.medium, 'different connection type');
  if (h.medium === 'wifi' && ref.medium === 'wifi') field('Wi-Fi band', h.band, ref.band, `${h.band} vs ${ref.band}`);
  field('gateway', h.gateway, ref.gateway, `gateway ${h.gateway} vs ${ref.gateway}`);
  if (h.vpn == null || ref.vpn == null) unknown.push('VPN state');
  else if (h.vpn !== ref.vpn) differences.push(h.vpn ? 'over a VPN' : 'without the VPN');
  else if (h.vpn && ref.vpn) unknown.push('route behind the VPN');
  return { status: differences.length ? 'different' : unknown.length ? 'unknown' : 'same', differences, unknown };
}

/**
 * Evidence that THIS run's load fell short: an earlier current-schema run over
 * the same path moved clearly more in a direction where both were valid. (A
 * higher earlier figure proves the line can do more; a matching one proves
 * nothing either way.)
 */
export function capacityDoubts(r: LatencyResult, hist: HistoryEntry[]): string[] {
  if (!isCurrent(r)) return [];
  const me = historyEntry(r);
  const out: string[] = [];
  for (const dir of ['down', 'up'] as const) {
    const mine = sizingMbps(r, dir)?.mbps;
    if (mine == null) continue;
    const best = hist
      .filter((h) => h.t !== me.t && isCurrent(h) && comparePaths(h, me).status === 'same')
      .map((h) => (dir === 'down' ? (h.down_valid ? h.down_mbps : null) : (h.up_valid ? h.up_mbps : null)))
      .filter((m): m is number => m != null && Number.isFinite(m))
      .reduce((a, b) => Math.max(a, b), 0);
    if (best > mine * 1.5) {
      out.push(`An earlier run over the same path reached ${fmt(best)} Mbps ${dir === 'down' ? 'download' : 'upload'}; this one reached ${fmt(mine)} Mbps, so the line probably wasn't full this time.`);
    }
  }
  return out;
}

const fmt = (v: number) => (v < 10 ? v.toFixed(1) : String(Math.round(v)));

/** The verdict to display: a "low at load" result that history contradicts is provisional. */
export function shownVerdict(r: LatencyResult | null, hist: HistoryEntry[]): { verdict: ShownVerdict | null; doubts: string[] } {
  const v = verdictOf(r);
  if (!r || !v || v === 'legacy' || v === 'incomplete') return { verdict: v, doubts: [] };
  const doubts = [...(r.load_doubts ?? []), ...capacityDoubts(r, hist)];
  if (v === 'low_at_load' && doubts.length) return { verdict: 'provisional', doubts };
  return { verdict: v, doubts };
}

// ── Connection identity ──────────────────────────────────────────────

export interface ConnectionIdentity {
  medium: 'wifi' | 'ethernet' | 'tunnel' | 'other' | null;
  /** Where the medium came from: the live route lookup, or the last test's route. */
  source: 'route' | 'test' | null;
  adapter: string | null;
  /** Only when the Wi-Fi interface IS the routed adapter. */
  wifi: WlanIface | null;
  /** Wi-Fi is connected on another interface that doesn't carry the route. */
  otherWifi: boolean;
  /** The last test ran over a different adapter than the live route. */
  testedElsewhere: string | null;
}

const pathName = (p: LatencyPath | null | undefined) => p?.adapter_desc || p?.adapter || null;

/**
 * Connection type from the ROUTE (the adapter internet traffic actually takes),
 * never from "some Wi-Fi interface is connected". Unknown stays unknown.
 */
export function connectionIdentity(d: LatencyDetect | null, r: LatencyResult | null): ConnectionIdentity {
  const tested = r && isCurrent(r) ? r.path ?? null : null;
  const route = d?.route ?? null;
  const live = route?.medium ? route : null;
  const base = live ?? (tested?.medium ? tested : null);
  const testedElsewhere = live && tested && pathName(tested) && pathName(live) && pathName(tested) !== pathName(live)
    ? pathName(tested) : null;
  return {
    medium: base?.medium ?? null,
    source: live ? 'route' : base ? 'test' : null,
    adapter: pathName(base) ?? d?.adapter?.desc ?? null,
    wifi: base?.medium === 'wifi' ? d?.wifi ?? null : null,
    otherWifi: !!d?.other_wifi_connected && base?.medium !== 'wifi',
    testedElsewhere,
  };
}

// ── Timeline ─────────────────────────────────────────────────────────

export type SlotKind = 'ok' | 'lost' | 'error' | 'skipped';

export interface TimelineModel {
  end: number;
  /** Upper edge of the scale (ms); answers above it are drawn at the edge AND listed in `overflow`. */
  top: number;
  /** Runs of consecutive answered probes; any non-answer breaks the line. */
  segments: [number, number][][];
  overflow: [number, number][];
  lost: number[];
  errors: number[];
  skipped: number[];
  maxAnswered: number | null;
  /** Legacy results recorded neither errors nor skipped slots. */
  partialRecord: boolean;
}

export function timelineModel(r: LatencyResult): TimelineModel {
  const pts = r.timeline.map((p) => [p[0], p[1], (p.length > 2 ? p[2] : p[1] == null ? 'lost' : 'ok')] as [number, number | null, SlotKind]);
  const end = Math.max(1, ...r.phases.map((p) => p.end_ms), pts.length ? pts[pts.length - 1][0] : 0);
  const vals = pts.filter((p) => p[2] === 'ok' && p[1] != null).map((p) => p[1] as number).sort((a, b) => a - b);
  const p98 = vals.length ? vals[Math.min(vals.length - 1, Math.floor(vals.length * 0.98))] : 1;
  const top = Math.max(10, p98 * 1.1);
  const segments: [number, number][][] = [];
  let cur: [number, number][] = [];
  const out: TimelineModel = {
    end, top, segments, overflow: [], lost: [], errors: [], skipped: [],
    maxAnswered: vals.length ? vals[vals.length - 1] : null,
    partialRecord: !isCurrent(r),
  };
  for (const [t, v, kind] of pts) {
    if (kind === 'ok' && v != null) {
      cur.push([t, v]);
      if (v > top) out.overflow.push([t, v]);
      continue;
    }
    if (cur.length) segments.push(cur);
    cur = [];
    if (kind === 'lost') out.lost.push(t);
    else if (kind === 'error') out.errors.push(t);
    else out.skipped.push(t);
  }
  if (cur.length) segments.push(cur);
  return out;
}

/** Per-connection TCP download ceiling (Mbit/s) with auto-tuning disabled: the
 *  receive window stays at 64 KB, so one connection carries ≤ 64 KB per round
 *  trip. Downloaders that open many connections, or set their own socket
 *  buffers, can still go faster. Null without a usable round-trip time. */
export function tcpCapMbps(rttMs: number | null | undefined): number | null {
  return rttMs != null && Number.isFinite(rttMs) && rttMs > 0 ? (65_535 * 8) / (rttMs / 1000) / 1e6 : null;
}
