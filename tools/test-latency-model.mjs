// Regression tests for the Network & Latency evidence rules in the UI
// (src/panels/latencyModel.ts). No test framework: plain node:assert.
//
//   node --experimental-strip-types tools/test-latency-model.mjs   (exit 1 on failure)
//
// Each case is a fixture that challenges an assumption the panel used to make:
// old saved grades, adapter-wide speeds, missing path context, multihomed PCs,
// and charts that hide spikes or gaps.
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const m = await import(pathToFileURL(path.join(repo, 'src/panels/latencyModel.ts')).href);

const phase = (o = {}) => ({ samples: 100, answered: 100, lost: 0, errors: 0, skipped: 0, scheduled: 100, coverage: 1, loss_pct: 0, p50: 12, p90: 14, max: 20, min: 10, mean: 12, jitter: 1, spikes: 0, at_least: { p50: false, p90: false, max: false }, ...o });
const dir = (o = {}) => ({ ran: true, valid: true, reasons: [], doubts: [], notes: [], stop: 'done', measured_ms: 10000, mbps: 100, mbps_source: 'app', iface_mbps: 101, window_bytes: 125e6, app_bytes: 150e6, errors: 0, last_error: null, http_status: null, still_climbing: false, ...o });
const path0 = { if_index: 7, adapter: 'Ethernet', adapter_desc: 'Intel(R) Ethernet Controller I225-V', medium: 'ethernet', band: null, vpn: false };
const result = (o = {}) => ({
  schema: 2, ok: true, finished_at: 1_800_000_000, duration_ms: 32000, server: 'speed.cloudflare.com', server_ip: '104.16.1.1',
  colo: 'FRA', gateway: '192.168.1.1', path: path0,
  idle: phase({ samples: 50, answered: 50, scheduled: 50, p50: 10 }), download: phase(), upload: phase(),
  gw_idle: null, gw_download: null, gw_upload: null,
  down_mbps: 100, up_mbps: 20, down_load: dir(), up_load: dir({ mbps: 20 }),
  down_added_ms: 2, up_added_ms: 2, down_added_p90_ms: 4, up_added_p90_ms: 4, gw_added_ms: null,
  grade: 'A+', grade_p90: 'A+', grade_capped_by_loss: false, verdict: 'low_at_load', load_doubts: [], incomplete: false, incomplete_reasons: [],
  bottleneck: 'none', bytes_down: 150e6, bytes_up: 30e6,
  timeline: [], phases: [{ name: 'idle', start_ms: 0, measure_ms: 0, end_ms: 5000 }], warnings: [],
  ...o,
});

const cases = [];
const test = (name, fn) => cases.push([name, fn]);

// ── Finding 7: legacy persisted results ──
test('a legacy { grade: "A+" } result is legacy, not complete', () => {
  const old = { grade: 'A+', ok: true, idle: phase(), download: phase(), upload: phase(), timeline: [], phases: [], warnings: [], down_mbps: 900, up_mbps: 900, bottleneck: 'none' };
  assert.equal(m.verdictOf(old), 'legacy');
  assert.equal(m.gradedResult(old), null, 'no grade-based advice from it');
  assert.equal(m.sizingMbps(old, 'down'), null, 'never sizes a cap');
  const e = m.historyEntry(old);
  assert.equal(e.incomplete, true);
  assert.equal(m.historyVerdict(e), 'legacy');
  // An entry saved by the previous build (no schema) with a grade stays legacy.
  assert.equal(m.historyVerdict({ t: 1, grade: 'A+', incomplete: false, bottleneck: 'none' }), 'legacy');
  // Even a legacy result that claims valid directions is refused for sizing.
  assert.equal(m.sizingMbps({ ...old, down_load: dir() }, 'down'), null);
});

test('current results keep their verdict; a missing verdict is not a pass', () => {
  assert.equal(m.verdictOf(result()), 'low_at_load');
  assert.equal(m.verdictOf(result({ verdict: undefined })), 'incomplete');
  assert.equal(m.verdictOf(result({ grade: null, verdict: 'incomplete', incomplete: true })), 'incomplete');
  assert.equal(m.verdictOf(result({ grade: 'D', verdict: 'delay' })), 'delay');
});

// ── Finding 9: speeds that reach cap sizing / router guidance ──
test('incomplete or invalid directions never size a limit', () => {
  const r = result({ grade: null, verdict: 'incomplete', incomplete: true, up_load: dir({ valid: false, reasons: ['x'] }) });
  assert.equal(m.sizingMbps(r, 'up'), null);
  assert.deepEqual(m.sizingMbps(r, 'down'), { mbps: 100, doubted: false }, 'a valid direction of an incomplete run is still a measurement');
  assert.equal(m.sizingMbps(result({ down_mbps: 0 }), 'down'), null);
  assert.equal(m.sizingMbps(result({ down_mbps: Number.NaN }), 'down'), null);
  assert.equal(m.sizingMbps(null, 'down'), null);
  assert.deepEqual(m.sizingMbps(result({ up_load: dir({ mbps: 20, doubts: ['429'] }) }), 'up'), { mbps: 20, doubted: true });
});

// ── Finding 8: path comparison ──
const entry = (o = {}) => ({ ...m.historyEntry(result()), ...o });
test('different server IP and gateway are differences, not silence', () => {
  const a = entry();
  const b = entry({ t: 2, server_ip: '104.16.2.2', gateway: '10.0.0.1' });
  const c = m.comparePaths(b, a);
  assert.equal(c.status, 'different');
  assert.ok(c.differences.some((d) => d.includes('test address')));
  assert.ok(c.differences.some((d) => d.includes('gateway')));
});
test('adapter identity uses alias AND description', () => {
  const c = m.comparePaths(entry({ adapter: 'Ethernet 2' }), entry());
  assert.equal(c.status, 'different');
  assert.ok(c.differences.includes('different adapter'));
});
test('missing metadata is unknown, never "same"', () => {
  const c = m.comparePaths(entry({ gateway: null, colo: null }), entry());
  assert.equal(c.status, 'unknown');
  assert.ok(c.unknown.includes('gateway') && c.unknown.includes('Cloudflare edge'));
  const legacy = { t: 1, grade: 'A', bottleneck: 'none', down_added: 1, up_added: 1, idle: 10, down_mbps: 1, up_mbps: 1 };
  assert.equal(m.comparePaths(legacy, entry()).status, 'unknown');
});
test('two runs over a VPN are not confirmed to share a route', () => {
  const c = m.comparePaths(entry({ vpn: true }), entry({ vpn: true }));
  assert.equal(c.status, 'unknown');
  assert.ok(c.unknown.includes('route behind the VPN'));
  assert.equal(m.comparePaths(entry({ vpn: true }), entry()).status, 'different');
});
test('identical recorded paths compare as same', () => {
  assert.deepEqual(m.comparePaths(entry({ t: 5 }), entry()), { status: 'same', differences: [], unknown: [] });
});

// ── Finding 2 (UI side): history can show the load fell short ──
test('an earlier faster run over the same path makes a low result provisional', () => {
  const now = result({ down_mbps: 1.6, down_load: dir({ mbps: 1.6 }) });
  const earlier = entry({ t: 1, down_mbps: 900, down_valid: true });
  const s = m.shownVerdict(now, [m.historyEntry(now), earlier]);
  assert.equal(s.verdict, 'provisional');
  assert.ok(s.doubts.some((d) => d.includes('900')));
  // Over a different path, it's no evidence either way.
  const other = entry({ t: 1, down_mbps: 900, down_valid: true, adapter: 'Wi-Fi', adapter_desc: 'AX211', medium: 'wifi' });
  assert.equal(m.shownVerdict(now, [other]).verdict, 'low_at_load');
  // A legacy (adapter-wide) figure is not evidence.
  const old = { ...earlier, schema: undefined };
  assert.equal(m.shownVerdict(now, [old]).verdict, 'low_at_load');
  // A measured delay stays a delay.
  assert.equal(m.shownVerdict(result({ grade: 'D', verdict: 'delay', down_mbps: 1.6 }), [earlier]).verdict, 'delay');
});

// ── Finding 11: multihomed identity ──
const detect = (o = {}) => ({ ok: true, elevated: false, adapter: null, gateway: null, rx_bps: null, tx_bps: null, autotuning: null, ecn: null, do_active: null, qos: null, wifi: null, wifi_blocked_by_location: false, wifi_power: { ac: null, dc: null }, do_caps: { background_kbps: null, foreground_kbps: null }, bulk_apps: [], ...o });
test('Ethernet route with Wi-Fi also connected is Ethernet', () => {
  const id = m.connectionIdentity(detect({ route: path0, wifi: null, other_wifi_connected: true }), null);
  assert.equal(id.medium, 'ethernet');
  assert.equal(id.wifi, null);
  assert.equal(id.otherWifi, true);
  // Even if a Wi-Fi link is reported, an Ethernet route never borrows its details.
  const ax = { name: 'Wi-Fi', description: 'AX211', connected: true, band: '2.4 GHz', signal_pct: 30 };
  const id2 = m.connectionIdentity(detect({ route: path0, wifi: ax, other_wifi_connected: true }), null);
  assert.equal(id2.medium, 'ethernet');
  assert.equal(id2.wifi, null);
});
test('unknown route stays unknown (no Wi-Fi guess from a connected radio)', () => {
  const id = m.connectionIdentity(detect({ route: null, other_wifi_connected: true, adapter: { name: 'Wi-Fi', desc: 'AX211', media: '802.11', physical: 'Native 802.11', ndis: 9, link: '1.2 Gbps', driver: '', driver_date: '' } }), null);
  assert.equal(id.medium, null);
  assert.equal(id.wifi, null);
});
test('falls back to the last test route, and flags a test over another adapter', () => {
  const r = result();
  assert.equal(m.connectionIdentity(detect({ route: null }), r).medium, 'ethernet');
  assert.equal(m.connectionIdentity(detect({ route: null }), r).source, 'test');
  const wifiRoute = { ...path0, adapter: 'Wi-Fi', adapter_desc: 'AX211', medium: 'wifi' };
  const id = m.connectionIdentity(detect({ route: wifiRoute, wifi: { name: 'Wi-Fi', description: 'AX211', connected: true } }), r);
  assert.equal(id.medium, 'wifi');
  assert.equal(id.testedElsewhere, path0.adapter_desc);
  // A legacy result's path is not used.
  assert.equal(m.connectionIdentity(detect({ route: null }), { ...r, schema: undefined }).medium, null);
});

// ── Finding 10: timeline overflow and missing observations ──
test('timeline keeps spikes visible and breaks at every gap', () => {
  const tl = [];
  for (let i = 0; i < 100; i++) tl.push([i * 100, 20, 'ok']);
  tl[50] = [5000, 900, 'ok'];   // one extreme spike
  tl[51] = [5100, 300, 'ok'];   // a smaller one: the p98-based scale lands on it
  tl[60] = [6000, null, 'lost'];
  tl[70] = [7000, null, 'error'];
  tl[80] = [8000, null, 'skipped'];
  const t = m.timelineModel(result({ timeline: tl, phases: [{ name: 'idle', start_ms: 0, measure_ms: 0, end_ms: 10000 }] }));
  assert.ok(t.top >= 300 && t.top < 900);
  // Every answer above the scale is listed (and nothing below it).
  const answers = tl.filter((p) => p[2] === 'ok').map((p) => p[1]);
  assert.deepEqual(t.overflow.map((p) => p[1]), answers.filter((v) => v > t.top));
  assert.deepEqual(t.overflow.map((p) => p[1]), [900], 'the extreme spike is flagged, not silently flattened');
  assert.equal(t.maxAnswered, 900);
  assert.equal(t.segments.length, 4, 'line breaks at lost, error and skipped slots');
  assert.ok(t.segments.every((s) => s.every(([, v]) => v != null)));
  assert.deepEqual([t.lost, t.errors, t.skipped], [[6000], [7000], [8000]]);
  assert.equal(t.partialRecord, false);
});
test('legacy timelines read as partial records', () => {
  const t = m.timelineModel({ ...result(), schema: undefined, timeline: [[0, 10], [100, null], [200, 12]] });
  assert.equal(t.partialRecord, true);
  assert.deepEqual(t.lost, [100]);
  assert.equal(t.segments.length, 2);
});

// ── TCP download cap (auto-tuning disabled) ──
test('the 64 KB-window cap scales with round-trip time', () => {
  assert.ok(Math.abs(m.tcpCapMbps(25) - 20.97) < 0.05);
  assert.ok(Math.abs(m.tcpCapMbps(10) - 52.43) < 0.05);
  assert.equal(m.tcpCapMbps(0), null);
  assert.equal(m.tcpCapMbps(null), null);
  assert.equal(m.tcpCapMbps(Number.NaN), null);
});

// ── Sizing is bound to a recent test on the connection in use ──
test('an old valid-looking result no longer sizes a limit', () => {
  const r = result({ finished_at: 1_800_000_000, up_mbps: 100 });
  const live = path0;
  const fresh = { live, nowMs: 1_800_000_000 * 1000 + 5 * 60_000 };
  assert.equal(m.sizingMbps(r, 'up', fresh)?.mbps, 100, 'same connection, 5 min old: sizes');
  const stale = { live, nowMs: 1_800_000_000 * 1000 + 3 * 3600_000 };
  assert.equal(m.sizingMbps(r, 'up', stale), null, '3 h old: refused');
  assert.match(m.sizingBlock(r, stale), /over an hour old/);
});
test('a result from another connection no longer sizes a limit', () => {
  const r = result({ finished_at: 1_800_000_000 });
  const now = 1_800_000_000 * 1000 + 60_000;
  const hotspot = { ...path0, adapter: 'Wi-Fi', adapter_desc: 'Intel(R) Wi-Fi 6E AX211', medium: 'wifi', band: '5 GHz' };
  assert.equal(m.sizingMbps(r, 'down', { live: hotspot, nowMs: now }), null);
  assert.match(m.sizingBlock(r, { live: hotspot, nowMs: now }), /different connection/);
  assert.equal(m.sizingMbps(r, 'down', { live: { ...path0, vpn: true }, nowMs: now }), null, 'VPN toggled');
  assert.equal(m.sizingMbps(r, 'down', { live: null, nowMs: now }), null, 'live route unknown');
  assert.equal(m.sizingMbps(r, 'down', { live: path0, nowMs: now })?.mbps, 100);
});
test('only "disabled" is a fixed receive window', () => {
  assert.equal(m.tcpLevelIsFixedWindow('Disabled'), true);
  assert.equal(m.tcpLevelIsFixedWindow('HighlyRestricted'), false);
  assert.equal(m.tcpLevelIsFixedWindow('restricted'), false);
});

let failed = 0;
for (const [name, fn] of cases) {
  try { fn(); console.log(`ok   ${name}`); } catch (e) { failed++; console.log(`FAIL ${name}\n     ${e.message}`); }
}
console.log(`\n${cases.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
