// Game-path A/B test: the rules that turn rounds into a comparison. Pure, so
// tools/test-gamepath-model.mjs can check them without the UI.
//
// Design: rounds alternate in an ABBA order (A B B A A B …). Each consecutive
// pair holds one A and one B, so slow drift (evening congestion, a download
// finishing) hits both conditions equally, and the user switches only every
// other round. A difference counts as real only when EVERY pair agrees on its
// direction AND it is larger than the spread between rounds of the same
// condition. Otherwise it's "no clear difference", never a guess.
import type { LatencyPath, LatencyPhaseStats } from '../types';
import { samePath } from './latencyModel.ts';

export type Cond = 'A' | 'B';
export type ProbeMethod = 'icmp' | 'tcp';
export type BgLoad = 'none' | 'download' | 'upload';

/** One round from `gamepath_round`. */
export interface GameRound {
  ok: true;
  target: string;
  ip: string;
  method: ProbeMethod;
  port: number | null;
  load: BgLoad;
  started_at: number;
  measure_ms: number;
  stats: LatencyPhaseStats;
  load_mbps: number | null;
  iface_in_mbps: number | null;
  iface_out_mbps: number | null;
  cpu_pct: number | null;
  path: LatencyPath;
  settings: Record<string, string | number | null>;
  problems: string[];
}

export interface SessionRound extends GameRound { cond: Cond }

export interface Session {
  /** What the user typed (shown); `ip` pins every later round to one server. */
  target: string;
  ip: string | null;
  method: ProbeMethod;
  port: number | null;
  load: BgLoad;
  labels: Record<Cond, string>;
  pairs: number;
  rounds: SessionRound[];
}

export const MIN_PAIRS = 2;
export const MAX_PAIRS = 5;
/** Below this many pairs the outcome is labelled tentative. */
export const SOLID_PAIRS = 3;

/** Condition of round `i` (0-based) in the ABBA order. */
export function condAt(i: number): Cond {
  const first: Cond = Math.floor(i / 2) % 2 === 0 ? 'A' : 'B';
  return i % 2 === 0 ? first : first === 'A' ? 'B' : 'A';
}

/** The user has to switch condition before round `i`. */
export const switchBefore = (i: number): boolean => i > 0 && condAt(i) !== condAt(i - 1);

export const totalRounds = (s: Session): number => s.pairs * 2;

const median = (v: number[]): number => {
  const s = [...v].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};
const mean = (v: number[]): number => v.reduce((a, b) => a + b, 0) / v.length;
const range = (v: number[]): number => (v.length < 2 ? 0 : Math.max(...v) - Math.min(...v));

export type MetricKey = 'p50' | 'p90' | 'loss' | 'jitter';
export type MetricVerdict = 'lower' | 'higher' | 'no_clear' | 'unmeasurable';

export interface MetricRow {
  key: MetricKey;
  label: string;
  unit: 'ms' | '%';
  a: number[];
  b: number[];
  /** B − A for each pair, in order. */
  deltas: number[];
  /** Median of the deltas (B − A). */
  effect: number | null;
  /** Pairs whose delta has the effect's sign. */
  agree: number;
  /** Largest spread between rounds of the same condition. */
  noise: number;
  verdict: MetricVerdict;
  note: string | null;
}

const METRICS: { key: MetricKey; label: string; unit: 'ms' | '%'; min: number }[] = [
  { key: 'p50', label: 'Median ping', unit: 'ms', min: 2 },
  { key: 'p90', label: '90th percentile', unit: 'ms', min: 2 },
  { key: 'jitter', label: 'Jitter', unit: 'ms', min: 1 },
  { key: 'loss', label: 'No answer', unit: '%', min: 1 },
];

function value(r: SessionRound, k: MetricKey): number | null {
  const s = r.stats;
  if (k === 'p50') return s.at_least?.p50 ? null : s.p50;
  if (k === 'p90') return s.at_least?.p90 ? null : s.p90;
  if (k === 'jitter') return s.jitter;
  return s.loss_pct;
}

function metricRow(pairs: [SessionRound, SessionRound][], m: (typeof METRICS)[number]): MetricRow {
  const row: MetricRow = { key: m.key, label: m.label, unit: m.unit, a: [], b: [], deltas: [], effect: null, agree: 0, noise: 0, verdict: 'unmeasurable', note: null };
  for (const [x, y] of pairs) {
    const [ra, rb] = x.cond === 'A' ? [x, y] : [y, x];
    const va = value(ra, m.key);
    const vb = value(rb, m.key);
    if (va == null || vb == null || !Number.isFinite(va) || !Number.isFinite(vb)) {
      row.note = m.key === 'p90'
        ? 'Some rounds lost over 10% of probes, so their 90th percentile is only a lower bound.'
        : 'Not every round has this figure.';
      return row;
    }
    row.a.push(va);
    row.b.push(vb);
    row.deltas.push(vb - va);
  }
  if (!row.deltas.length) return row;
  const effect = median(row.deltas);
  row.effect = effect;
  row.agree = row.deltas.filter((d) => (effect < 0 ? d < 0 : effect > 0 ? d > 0 : false)).length;
  row.noise = Math.max(range(row.a), range(row.b));
  const clear = effect !== 0 && row.agree === row.deltas.length && Math.abs(effect) >= m.min && Math.abs(effect) > row.noise;
  row.verdict = clear ? (effect < 0 ? 'lower' : 'higher') : 'no_clear';
  if (!clear) {
    row.note = effect === 0 && row.deltas.every((d) => d === 0)
      ? 'The same in A and B.'
      : row.agree < row.deltas.length
      ? `The pairs disagree: B was ${effect < 0 ? 'lower' : 'higher'} in ${row.agree} of ${row.deltas.length}.`
      : Math.abs(effect) < m.min
        ? `Under ${m.min}${m.unit === '%' ? ' percentage point' : ' ms'}: too small to tell apart from timing noise.`
        : `Smaller than the spread between rounds of the same setup (${fmt(row.noise)}${m.unit === '%' ? ' points' : ' ms'}).`;
  }
  return row;
}

const fmt = (v: number): string => (Math.abs(v) < 10 ? v.toFixed(1) : String(Math.round(v)));

export const SETTING_LABEL: Record<string, string> = {
  autotuning: 'TCP auto-tuning',
  do_background_kbps: 'Delivery Optimization background cap (KB/s)',
  do_foreground_kbps: 'Delivery Optimization foreground cap (KB/s)',
  qos_policies: 'GridLock upload throttles',
  wifi_power_ac: 'Wi-Fi power saving, plugged in',
  wifi_power_dc: 'Wi-Fi power saving, on battery',
};

export interface SettingDiff { key: string; label: string; a: string; b: string }

const shownSetting = (v: unknown): string => (v == null ? 'unknown' : String(v));

export interface Comparison {
  pairsDone: number;
  /** collecting: < MIN_PAIRS; tentative: fewer than SOLID_PAIRS; solid: enough; blocked: not comparable. */
  status: 'collecting' | 'tentative' | 'solid' | 'blocked';
  blockers: string[];
  metrics: MetricRow[];
  cautions: string[];
  settingsDiff: SettingDiff[];
  settingsNote: string | null;
  /** GridLock's own background load per condition (mean Mbps), when one ran. */
  throughput: { a: number; b: number } | null;
  /** Everything on the adapter per condition (mean in+out Mbps). */
  traffic: { a: number; b: number } | null;
}

export function compare(s: Session): Comparison {
  const rounds = s.rounds;
  const out: Comparison = { pairsDone: 0, status: 'collecting', blockers: [], metrics: [], cautions: [], settingsDiff: [], settingsNote: null, throughput: null, traffic: null };
  if (!rounds.length) return out;

  // Rounds must follow the ABBA order and measure the same thing.
  rounds.forEach((r, i) => {
    if (r.cond !== condAt(i)) out.blockers.push(`Round ${i + 1} ran as ${r.cond} but the order needed ${condAt(i)}.`);
  });
  const first = rounds[0];
  if (rounds.some((r) => r.ip !== first.ip || r.method !== first.method || r.port !== first.port || r.load !== first.load)) {
    out.blockers.push('Not every round measured the same server the same way. Start a new comparison.');
  }
  const pathOff = rounds.findIndex((r) => !samePath(r.path, first.path));
  if (pathOff > 0) {
    out.blockers.push(`Round ${pathOff + 1} ran over a different connection (adapter, Wi-Fi band or VPN changed), so it can't be compared with round 1.`);
  }
  if (!first.path?.adapter && !first.path?.adapter_desc) {
    out.cautions.push("GridLock couldn't see which adapter carried the rounds, so it can't confirm they all used the same connection.");
  }

  const pairs: [SessionRound, SessionRound][] = [];
  for (let i = 0; i + 1 < rounds.length; i += 2) pairs.push([rounds[i], rounds[i + 1]]);
  out.pairsDone = pairs.length;
  if (out.blockers.length) {
    out.status = 'blocked';
    return out;
  }
  if (pairs.length < MIN_PAIRS) return out;
  out.status = pairs.length < SOLID_PAIRS ? 'tentative' : 'solid';
  const used = pairs.flat();
  const byCond = (c: Cond) => used.filter((r) => r.cond === c);
  const [ra, rb] = [byCond('A'), byCond('B')];

  out.metrics = METRICS.map((m) => metricRow(pairs, m));

  // Unequal background: a lower ping with less traffic isn't the change's doing.
  // GridLock's own load is compared separately below, so it's taken out here.
  const traffic = (r: SessionRound) => Math.max(0, (r.iface_in_mbps ?? NaN) + (r.iface_out_mbps ?? NaN) - (r.load_mbps ?? 0));
  if (used.every((r) => Number.isFinite(traffic(r)))) {
    const t = { a: mean(ra.map(traffic)), b: mean(rb.map(traffic)) };
    out.traffic = t;
    const hi = Math.max(t.a, t.b);
    if (hi >= 1 && Math.min(t.a, t.b) / hi < 0.7) {
      out.cautions.push(`The connection was busier during ${t.a > t.b ? 'A' : 'B'} (${fmt(t.a)} Mbps on average in A, ${fmt(t.b)} in B, traffic on the adapter${s.load === 'none' ? '' : ' besides GridLock\'s load'}). A ping difference may come from that, not from the change.`);
    }
    if (s.load === 'none' && hi < 0.5) {
      out.cautions.push('Almost nothing else was using the connection, so this compares an idle line. To test while downloading, start the download before each round, or pick a GridLock background load.');
    }
  }
  if (s.load !== 'none' && used.every((r) => r.load_mbps != null)) {
    const t = { a: mean(ra.map((r) => r.load_mbps as number)), b: mean(rb.map((r) => r.load_mbps as number)) };
    out.throughput = t;
    const hi = Math.max(t.a, t.b);
    if (hi > 0 && Math.min(t.a, t.b) / hi < 0.8) {
      const slow = t.a < t.b ? 'A' : 'B';
      out.cautions.push(`GridLock's background ${s.load} ran ${Math.round((1 - Math.min(t.a, t.b) / hi) * 100)}% slower in ${slow} (${fmt(t.a)} Mbps in A, ${fmt(t.b)} in B). Lower ping at a lower speed is a trade-off, not a free win: less data queued because less was sent.`);
    }
  }
  const busy = used.filter((r) => (r.cpu_pct ?? 0) > 85).length;
  if (busy) {
    out.cautions.push(`CPU averaged over 85% in ${busy} round${busy > 1 ? 's' : ''}. A busy PC delays the probes themselves, which can look like network delay.`);
  }

  // What GridLock can see changed between A and B.
  const keys = [...new Set(used.flatMap((r) => Object.keys(r.settings ?? {})))].filter((k) => k in SETTING_LABEL);
  for (const k of keys) {
    const va = [...new Set(ra.map((r) => shownSetting(r.settings?.[k])))];
    const vb = [...new Set(rb.map((r) => shownSetting(r.settings?.[k])))];
    if (va.length > 1 || vb.length > 1) {
      out.cautions.push(`${SETTING_LABEL[k]} changed between rounds of the same setup (${va.length > 1 ? `A: ${va.join(', ')}` : `B: ${vb.join(', ')}`}). Those rounds didn't all test the same thing.`);
    } else if (va[0] !== vb[0]) {
      out.settingsDiff.push({ key: k, label: SETTING_LABEL[k], a: va[0], b: vb[0] });
    }
  }
  if (!out.settingsDiff.length) {
    out.settingsNote = "GridLock saw no difference between A and B in the Windows settings it tracks. That's expected if you changed something else (router, cable, game settings). If you didn't, A and B were the same, and any difference is noise.";
  }
  return out;
}

/** One-line outcome for the headline and the audit log. */
export function headline(c: Comparison, labels: Record<Cond, string>): string {
  if (c.status === 'blocked') return 'These rounds can\'t be compared.';
  if (c.status === 'collecting') return `Run at least ${MIN_PAIRS} pairs to compare.`;
  const p50 = c.metrics.find((m) => m.key === 'p50');
  const p90 = c.metrics.find((m) => m.key === 'p90');
  const clear = [p50, p90].filter((m): m is MetricRow => !!m && (m.verdict === 'lower' || m.verdict === 'higher'));
  if (!clear.length) return `No clear difference in ping between ${labels.A} and ${labels.B}.`;
  if (clear.length === 2 && clear[0].verdict !== clear[1].verdict) {
    return `Mixed: ${labels.B}'s median ping was ${clear[0].verdict} but its 90th percentile ${clear[1].verdict} than ${labels.A}.`;
  }
  const m = clear[0];
  const word = m.verdict === 'lower' ? 'lower' : 'higher';
  return `${labels.B}: ${m.label.toLowerCase()} ${fmt(Math.abs(m.effect ?? 0))} ms ${word} than ${labels.A}, in all ${m.deltas.length} pairs.`;
}
