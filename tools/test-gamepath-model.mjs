// Regression tests for the game-path A/B comparison rules
// (src/panels/gamePathModel.ts). No test framework: plain node:assert.
//
//   node --experimental-strip-types tools/test-gamepath-model.mjs   (exit 1 on failure)
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const m = await import(pathToFileURL(path.join(repo, 'src/panels/gamePathModel.ts')).href);

const path0 = { if_index: 7, adapter: 'Ethernet', adapter_desc: 'Intel(R) Ethernet Controller I225-V', medium: 'ethernet', band: null, vpn: false };
const stats = (p50, o = {}) => ({ scheduled: 200, samples: 200, answered: 199, lost: 1, errors: 0, skipped: 0, coverage: 1, loss_pct: 0.5, p50, p90: p50 + 8, max: p50 + 40, min: p50 - 3, mean: p50 + 1, jitter: 2, spikes: 0, at_least: { p50: false, p90: false, max: false }, ...o });
const settingsA = { autotuning: 'normal', do_background_kbps: null, do_foreground_kbps: null, qos_policies: 0, wifi_power_ac: null, wifi_power_dc: null };
const settingsB = { ...settingsA, autotuning: 'disabled' };
const round = (cond, p50, o = {}) => ({
  ok: true, cond, target: 'eu.example.net', ip: '203.0.113.7', method: 'icmp', port: null, load: 'download', started_at: 1_800_000_000, measure_ms: 20000,
  stats: stats(p50), load_mbps: 300, iface_in_mbps: 310, iface_out_mbps: 8, cpu_pct: 20, path: path0,
  settings: cond === 'A' ? settingsA : settingsB, problems: [], ...o,
});
/** Rounds in ABBA order from a list of [A value, B value] pairs. */
const session = (pairs, o = {}, per = () => ({})) => {
  const rounds = [];
  pairs.forEach(([a, b], p) => {
    const order = p % 2 === 0 ? [['A', a], ['B', b]] : [['B', b], ['A', a]];
    for (const [c, v] of order) rounds.push(round(c, v, per(c, rounds.length)));
  });
  return { target: 'eu.example.net', ip: '203.0.113.7', method: 'icmp', port: null, load: 'download', labels: { A: 'Before', B: 'After' }, pairs: pairs.length, rounds, ...o };
};
const metric = (c, k) => c.metrics.find((x) => x.key === k);

const cases = [];
const test = (name, fn) => cases.push([name, fn]);

test('rounds follow the ABBA order, switching every other round', () => {
  assert.deepEqual([0, 1, 2, 3, 4, 5, 6, 7].map(m.condAt).join(''), 'ABBAABBA');
  assert.deepEqual([1, 2, 3, 4, 5].map(m.switchBefore), [true, false, true, false, true]);
});

test('fewer than two pairs is still collecting, with no verdict', () => {
  const c = m.compare(session([[60, 40]]));
  assert.equal(c.status, 'collecting');
  assert.equal(c.metrics.length, 0);
});

test('a consistent drop larger than the round-to-round spread is "lower"', () => {
  const c = m.compare(session([[60, 40], [62, 41], [59, 42]]));
  assert.equal(c.status, 'solid');
  const p = metric(c, 'p50');
  assert.equal(p.verdict, 'lower');
  assert.deepEqual(p.deltas, [-20, -21, -17]);
  assert.equal(p.effect, -20);
  assert.match(m.headline(c, { A: 'Before', B: 'After' }), /After: median ping 20 ms lower than Before, in all 3 pairs/);
});

test('two pairs give a tentative result', () => {
  assert.equal(m.compare(session([[60, 40], [62, 41]])).status, 'tentative');
});

test('pairs that disagree are no clear difference', () => {
  const p = metric(m.compare(session([[60, 40], [40, 62], [60, 41]])), 'p50');
  assert.equal(p.verdict, 'no_clear');
  assert.match(p.note, /disagree/);
});

test('a consistent shift smaller than the same-setup spread is no clear difference', () => {
  // A ranges 40..70: a 5 ms "improvement" is inside that.
  const p = metric(m.compare(session([[40, 35], [70, 65], [55, 50]])), 'p50');
  assert.equal(p.verdict, 'no_clear');
  assert.match(p.note, /spread/);
});

test('sub-2 ms differences are never called', () => {
  const p = metric(m.compare(session([[20, 19], [20.2, 19.1], [20.1, 19]])), 'p50');
  assert.equal(p.verdict, 'no_clear');
});

test('a p90 that is only a lower bound is unmeasurable, not compared', () => {
  const s = session([[60, 40], [62, 41]], {}, (c, i) => (i === 1 ? { stats: stats(40, { at_least: { p50: false, p90: true, max: true } }) } : {}));
  const p = metric(m.compare(s), 'p90');
  assert.equal(p.verdict, 'unmeasurable');
  assert.match(p.note, /lower bound/);
});

test('a different connection mid-way blocks the comparison', () => {
  const s = session([[60, 40], [62, 41]], {}, (c, i) => (i === 2 ? { path: { ...path0, adapter: 'Wi-Fi', medium: 'wifi', band: '5 GHz' } } : {}));
  const c = m.compare(s);
  assert.equal(c.status, 'blocked');
  assert.match(c.blockers.join(' '), /Round 3 ran over a different connection/);
});

test('rounds out of order or against another server block it', () => {
  const s = session([[60, 40], [62, 41]]);
  s.rounds[2] = { ...s.rounds[2], cond: 'A' };
  assert.equal(m.compare(s).status, 'blocked');
  const t = session([[60, 40], [62, 41]], {}, (c, i) => (i === 3 ? { ip: '198.51.100.9' } : {}));
  assert.match(m.compare(t).blockers.join(' '), /same server/);
});

test('lower ping at a much lower load speed is flagged as a trade-off', () => {
  const s = session([[60, 40], [62, 41], [59, 42]], {}, (c) => (c === 'B' ? { load_mbps: 90, iface_in_mbps: 95 } : {}));
  const c = m.compare(s);
  assert.equal(metric(c, 'p50').verdict, 'lower', 'the ping drop itself is still reported');
  assert.match(c.cautions.join(' '), /70% slower in B/);
  assert.match(c.cautions.join(' '), /trade-off/);
  assert.doesNotMatch(c.cautions.join(' '), /busier/, "GridLock's own load isn't counted as other traffic");
});

test('other traffic that differs between A and B is a caution', () => {
  const s = session([[60, 40], [62, 41]], {}, (c) => (c === 'A' ? { iface_in_mbps: 400 } : {}));
  assert.match(m.compare(s).cautions.join(' '), /busier during A \(108 Mbps on average in A, 18 in B, traffic on the adapter besides GridLock's load\)/);
});

test('identical figures say so, not that pairs disagree', () => {
  const p = metric(m.compare(session([[60, 40], [62, 41]])), 'loss');
  assert.equal(p.verdict, 'no_clear');
  assert.equal(p.note, 'The same in A and B.');
});

test('an idle line without GridLock load is called out', () => {
  const s = session([[20, 18], [21, 18]], { load: 'none' }, () => ({ load: 'none', load_mbps: null, iface_in_mbps: 0.1, iface_out_mbps: 0.05 }));
  assert.match(m.compare(s).cautions.join(' '), /idle line/);
});

test('settings GridLock tracks are diffed; same settings say so', () => {
  const c = m.compare(session([[60, 40], [62, 41]]));
  assert.deepEqual(c.settingsDiff, [{ key: 'autotuning', label: 'TCP auto-tuning', a: 'normal', b: 'disabled' }]);
  assert.equal(c.settingsNote, null);
  const same = m.compare(session([[60, 40], [62, 41]], {}, () => ({ settings: settingsA })));
  assert.equal(same.settingsDiff.length, 0);
  assert.match(same.settingsNote, /no difference/);
});

test('a setting that changed within one condition is a caution', () => {
  const s = session([[60, 40], [62, 41]], {}, (c, i) => (i === 3 ? { settings: { ...settingsA, qos_policies: 2 } } : {}));
  assert.match(m.compare(s).cautions.join(' '), /GridLock upload throttles changed between rounds of the same setup/);
});

test('busy CPU and an unknown adapter are cautions', () => {
  const s = session([[60, 40], [62, 41]], {}, (c, i) => ({ cpu_pct: i === 0 ? 95 : 20, path: { ...path0, adapter: null, adapter_desc: null } }));
  const j = m.compare(s).cautions.join(' ');
  assert.match(j, /CPU averaged over 85% in 1 round\./);
  assert.match(j, /couldn't see which adapter/);
});

test('mixed median and tail verdicts are reported as mixed', () => {
  const s = session([[60, 40], [62, 41], [59, 42]], {}, (c) => (c === 'B' ? {} : {}));
  for (const r of s.rounds) if (r.cond === 'B') r.stats = { ...r.stats, p90: r.stats.p50 + 60 };
  assert.match(m.headline(m.compare(s), { A: 'Before', B: 'After' }), /Mixed/);
});

let failed = 0;
for (const [name, fn] of cases) {
  try { fn(); console.log(`ok   ${name}`); } catch (e) { failed++; console.log(`FAIL ${name}\n     ${e.message}`); }
}
console.log(`\n${cases.length - failed}/${cases.length} passed`);
process.exit(failed ? 1 : 0);
