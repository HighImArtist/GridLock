// Game-path A/B test (Network & Latency). Pings the user's game server in
// rounds, alternating two setups in an ABBA order, and compares them under the
// rules in gamePathModel.ts. GridLock never switches anything itself between
// rounds: the user makes the change (a switch on this page, a router setting,
// a cable) and GridLock records what it can see changed.
import { useId, useState } from 'react';
import { Check, Gamepad2, Play, Radar, RotateCcw, Square, TriangleAlert, Undo2 } from 'lucide-react';
import { invoke, listen } from '../ipc';
import { addAudit } from '../ui/audit';
import { showConfirm } from '../ui/confirm';
import { restartAsAdmin } from '../ui/elevation';
import { createStore, useStore } from '../ui/jobs';
import {
  compare, condAt, headline, MAX_PAIRS, MIN_PAIRS, SOLID_PAIRS, switchBefore, totalRounds,
  type BgLoad, type Comparison, type Cond, type GameRound, type MetricRow, type ProbeMethod, type Session,
} from './gamePathModel';

const SESSION_KEY = 'gridlock.gamepath.session';

interface Progress { stage: 'ramp' | 'measure' | 'done'; ms: number; total_ms: number; rtt_ms: number | null; mbps: number | null }
interface RoundReply extends Omit<Partial<GameRound>, 'ok'> { ok: boolean; error?: string; cancelled?: boolean; busy?: boolean }
interface GpJob { session: Session | null; running: boolean; progress: Progress | null; error: string | null; rejected: string[] }

function loadSession(): Session | null {
  try {
    const raw = localStorage.getItem(SESSION_KEY);
    const s = raw ? (JSON.parse(raw) as Session) : null;
    return s && Array.isArray(s.rounds) && s.labels && typeof s.pairs === 'number' ? s : null;
  } catch {
    return null;
  }
}
function saveSession(s: Session | null): void {
  try {
    if (s) localStorage.setItem(SESSION_KEY, JSON.stringify(s));
    else localStorage.removeItem(SESSION_KEY);
  } catch { /* per-viewer convenience only */ }
}

// Module level: a round keeps running (and its result lands) if the user navigates away.
const gp = createStore<GpJob>({ session: loadSession(), running: false, progress: null, error: null, rejected: [] });
/** A round is running (the bufferbloat test must wait: they share one lock). */
export const useGamePathBusy = (): boolean => useStore(gp).running;
const setSession = (s: Session | null) => { gp.set((j) => ({ ...j, session: s })); saveSession(s); };

async function runRound(s: Session) {
  if (gp.get().running) return;
  const i = s.rounds.length;
  const cond = condAt(i);
  gp.set((j) => ({ ...j, running: true, progress: null, error: null, rejected: [] }));
  const unlisten = await listen<Progress>('gamepath_progress', (e) => {
    if (e.payload.stage !== 'done') gp.set((j) => ({ ...j, progress: e.payload }));
  });
  // Round 1 resolves what the user typed; later rounds reuse that address.
  const res = await invoke<RoundReply>('gamepath_round', {
    target: s.ip ?? s.target, method: s.method, port: s.port, load: s.load,
  });
  try { unlisten(); } catch { /* the result matters more than the channel */ }
  if (!res || !res.ok) {
    const msg = res?.cancelled ? 'Round cancelled. Nothing was kept.' : res?.error || 'The round could not run.';
    gp.set((j) => ({ ...j, running: false, progress: null, error: msg }));
    return;
  }
  const round = res as GameRound;
  if (round.problems.length) {
    gp.set((j) => ({ ...j, running: false, progress: null, error: `Round ${i + 1} (${cond}) wasn't kept.`, rejected: round.problems }));
    return;
  }
  const next: Session = {
    ...s,
    ip: s.ip ?? round.ip,
    port: s.port ?? round.port,
    rounds: [...s.rounds, { ...round, cond }],
  };
  gp.set((j) => ({ ...j, running: false, progress: null }));
  setSession(next);
  if (next.rounds.length === totalRounds(next)) {
    const c = compare(next);
    addAudit('LATENCY', `Game-path A/B (${next.target}, ${next.pairs} pairs): ${headline(c, next.labels)}`, c.status === 'blocked' || c.cautions.length ? 'warn' : 'ok');
  }
}

// ── Formatting ────────────────────────────────────────────────────────
const fmtMs = (v: number | null | undefined): string =>
  v == null || !Number.isFinite(v) ? '—' : Math.abs(v) < 10 ? v.toFixed(1) : String(Math.round(v));
const signed = (v: number): string => `${v > 0 ? '+' : v < 0 ? '−' : '±'}${fmtMs(Math.abs(v))}`;
const LOAD_LABEL: Record<BgLoad, string> = { none: 'your own traffic', download: 'GridLock download', upload: 'GridLock upload' };
const LOAD_HINT: Record<BgLoad, string> = {
  none: "GridLock adds nothing. To test while a download runs, start it (Steam, a game update) before each round and keep it running. Use this for Delivery Optimization caps and upload throttles: they limit other apps, not GridLock's own traffic.",
  download: '6 downloads from Cloudflare during each round, up to 1.5 GB per round on a fast line. Use this for changes to this PC\'s own downloads, like TCP auto-tuning.',
  upload: '4 uploads to Cloudflare during each round, up to 0.75 GB per round. Use this to see what a busy upload does to your ping.',
};
const VERDICT: Record<MetricRow['verdict'], { text: () => string; tone: string }> = {
  lower: { text: () => 'lower in B', tone: 'ok' },
  higher: { text: () => 'higher in B', tone: 'danger' },
  no_clear: { text: () => 'no clear difference', tone: 'neutral' },
  unmeasurable: { text: () => "can't compare", tone: 'neutral' },
};

// ── Card ──────────────────────────────────────────────────────────────
export function GamePathTest({ otherRunning }: { otherRunning: boolean }) {
  const { session, running, progress, error, rejected } = useStore(gp);
  const reset = () => {
    const go = () => { setSession(null); gp.set((j) => ({ ...j, error: null, rejected: [] })); };
    if (session?.rounds.length) showConfirm('Start a new comparison?', 'The rounds recorded so far will be discarded.', go, undefined, { confirmLabel: 'Discard rounds' });
    else go();
  };
  return (
    <div className="card mb8">
      <div className="card-title">
        <Gamepad2 aria-hidden strokeWidth={1.75} />
        Game server A/B test
        <div className="card-actions">
          <span className="meta">does a change lower your ping?</span>
          {session && !running && (
            <button type="button" className="btn btn-ghost" onClick={reset}><RotateCcw aria-hidden strokeWidth={1.75} /> New comparison</button>
          )}
        </div>
      </div>
      <div className="opt-card-sub">
        Pings the server your game plays on while you compare two setups, A and B, in the order A B B A … so slow changes in your
        connection hit both equally. Each round is 20 seconds. A difference only counts when every pair agrees on it and it's bigger than
        the spread between rounds of the same setup. The server's operating system answers the probes, not the game, so this measures the
        network path to it: not tick rate, in-game packet loss or input lag.
      </div>
      {session
        ? <SessionView s={session} running={running} otherRunning={otherRunning} progress={progress} error={error} rejected={rejected} />
        : <Setup otherRunning={otherRunning} />}
    </div>
  );
}

function Seg<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: { v: T; label: string }[]; onChange: (v: T) => void }) {
  return (
    <div className="seg gp-seg" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button key={o.v} type="button" role="radio" aria-checked={value === o.v} className={value === o.v ? 'active' : undefined} onClick={() => onChange(o.v)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function Setup({ otherRunning }: { otherRunning: boolean }) {
  const id = useId();
  const [target, setTarget] = useState('');
  const [method, setMethod] = useState<ProbeMethod>('icmp');
  const [port, setPort] = useState('');
  const [load, setLoad] = useState<BgLoad>('none');
  const [labelA, setLabelA] = useState('Before');
  const [labelB, setLabelB] = useState('After');
  const [pairs, setPairs] = useState(SOLID_PAIRS);
  const typedPort = /:\d+$/.test(target.trim()) && !target.trim().endsWith(']');
  const portNum = port.trim() ? Number(port) : null;
  const portBad = portNum != null && !(Number.isInteger(portNum) && portNum >= 1 && portNum <= 65535);
  const needPort = method === 'tcp' && !typedPort && portNum == null;
  const canStart = target.trim() !== '' && !portBad && !needPort && labelA.trim() !== '' && labelB.trim() !== '' && labelA.trim() !== labelB.trim();

  const start = () => {
    if (!canStart) return;
    const s: Session = {
      target: target.trim(), ip: null, method, port: method === 'tcp' ? portNum : null, load,
      labels: { A: labelA.trim().slice(0, 40), B: labelB.trim().slice(0, 40) }, pairs, rounds: [],
    };
    const mins = Math.ceil((pairs * 2 * (load === 'none' ? 20 : 23)) / 60);
    showConfirm('Start the A/B comparison?',
      `${pairs * 2} rounds of about ${load === 'none' ? 20 : 23} seconds (${mins} min of measuring, plus the time you take to switch). `
      + `Set up ${s.labels.A} (A) now: round 1 measures it. ${load === 'none' ? '' : `Each round also ${load === 'download' ? 'downloads up to 1.5 GB from' : 'uploads up to 0.75 GB to'} Cloudflare's speed-test servers. `}`
      + 'GridLock sends about 10 probes a second to this one server and nowhere else.',
      () => { setSession(s); void runRound(s); }, undefined, { confirmLabel: 'Run round 1' });
  };

  return (
    <div className="gp-setup">
      <div className="gp-field gp-wide">
        <label htmlFor={`${id}-t`}>Game server</label>
        <input id={`${id}-t`} type="text" value={target} onChange={(e) => setTarget(e.target.value)} placeholder="203.0.113.7, eu1.example.net or host:port" spellCheck={false} autoComplete="off" />
        <Detect onPick={(ip) => setTarget(ip)} />
      </div>
      <div className="gp-field gp-wide">
        <span>Probe</span>
        <Seg label="Probe" value={method} onChange={setMethod} options={[{ v: 'icmp', label: 'Ping' }, { v: 'tcp', label: 'TCP connect' }]} />
        <span className="gp-help">{method === 'icmp' ? 'ICMP echo. Many game servers ignore ping; if yours does, use TCP connect.' : 'Times a TCP handshake to a port the server accepts (a TCP port, not the game\'s UDP port).'}</span>
      </div>
      {method === 'tcp' && (
        <div className="gp-field gp-port">
          <label htmlFor={`${id}-p`}>Port</label>
          <input id={`${id}-p`} type="number" inputMode="numeric" min={1} max={65535} value={port} onChange={(e) => setPort(e.target.value)} placeholder={typedPort ? 'from address' : '443'} aria-invalid={portBad || needPort} />
          {(portBad || needPort) && <span className="gp-help gp-bad">{portBad ? 'Port must be 1–65535.' : 'TCP needs a port.'}</span>}
        </div>
      )}
      <div className="gp-field gp-wide">
        <span>Background during each round</span>
        <Seg label="Background during each round" value={load} onChange={setLoad} options={[{ v: 'none', label: 'Your own traffic' }, { v: 'download', label: 'GridLock download' }, { v: 'upload', label: 'GridLock upload' }]} />
        <span className="gp-help">{LOAD_HINT[load]}</span>
      </div>
      <div className="gp-field">
        <label htmlFor={`${id}-a`}>Setup A</label>
        <input id={`${id}-a`} type="text" value={labelA} maxLength={40} onChange={(e) => setLabelA(e.target.value)} />
      </div>
      <div className="gp-field">
        <label htmlFor={`${id}-b`}>Setup B</label>
        <input id={`${id}-b`} type="text" value={labelB} maxLength={40} onChange={(e) => setLabelB(e.target.value)} placeholder="e.g. TCP auto-tuning disabled" />
      </div>
      <div className="gp-field gp-pairs">
        <label htmlFor={`${id}-n`}>Pairs</label>
        <select id={`${id}-n`} value={pairs} onChange={(e) => setPairs(Number(e.target.value))}>
          {Array.from({ length: MAX_PAIRS - MIN_PAIRS + 1 }, (_, k) => MIN_PAIRS + k).map((n) => (
            <option key={n} value={n}>{n} pairs · {n * 2} rounds{n < SOLID_PAIRS ? ' (tentative)' : ''}</option>
          ))}
        </select>
      </div>
      <div className="gp-actions">
        <button type="button" className="btn btn-primary" disabled={!canStart || otherRunning} onClick={start}><Play aria-hidden strokeWidth={1.75} /> Start with A</button>
        {otherRunning && <span className="lat-meta">Waiting for the latency test to finish.</span>}
        {labelA.trim() !== '' && labelA.trim() === labelB.trim() && <span className="lat-meta">Give A and B different names.</span>}
      </div>
    </div>
  );
}

// ── Finding the server ────────────────────────────────────────────────
interface Candidate { pid: number; process: string | null; ip: string; port: number; packets_per_s: number; kbps: number; private: boolean }
interface DetectReply { ok: boolean; error?: string; needs_admin?: boolean; seconds?: number; events?: number; candidates?: Candidate[] }

function Detect({ onPick }: { onPick: (ip: string) => void }) {
  const [busy, setBusy] = useState(false);
  const [reply, setReply] = useState<DetectReply | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setReply(null);
    setPicked(null);
    const r = await invoke<DetectReply>('gamepath_detect');
    setBusy(false);
    if (r?.needs_admin) {
      showConfirm('Administrator needed', `${r.error ?? 'This needs administrator rights.'} Restart GridLock as administrator now?`,
        () => { void restartAsAdmin(); }, undefined, { confirmLabel: 'Restart as admin' });
      return;
    }
    setReply(r ?? { ok: false, error: 'Detection is only available in the GridLock app.' });
  };
  const list = reply?.ok ? reply.candidates ?? [] : [];
  return (
    <div className="gp-detect">
      <div className="gp-detect-row">
        <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void run()}>
          <Radar aria-hidden strokeWidth={1.75} /> {busy ? 'Listening for 8 seconds…' : 'Find it from a running game'}
        </button>
        <span className="gp-help">
          Alt-Tab out during a match (not a lobby) and click: GridLock watches which servers each app sends game traffic to. It reads
          Windows' network events, so it needs administrator rights, and it only counts packets: nothing is recorded or sent.
        </span>
      </div>
      {busy && <div className="lat-bar gp-detect-bar" aria-hidden><span /></div>}
      {reply && !reply.ok && (
        <div className="opt-note opt-warn" role="status"><TriangleAlert size={14} strokeWidth={1.75} aria-hidden /> {reply.error}</div>
      )}
      {reply?.ok && list.length === 0 && (
        <div className="opt-note" role="status">
          {reply.events
            ? 'No app was sending a steady stream of game traffic. Make sure a match is running, then try again.'
            : 'Windows reported no outgoing UDP at all while GridLock listened. Make sure a match is running; if it was, detection may not work on this PC: use Resource Monitor → Network instead.'}
        </div>
      )}
      {list.length > 0 && (
        <div className="lat-table-wrap">
          <table className="lat-table gp-cands">
            <caption className="sr-only">Steady outgoing traffic, busiest first</caption>
            <thead>
              <tr><th>App</th><th>Server</th><th className="r" title="Datagrams this PC sent per second">Packets/s</th><th className="r">Sent</th><th /></tr>
            </thead>
            <tbody>
              {list.map((c, i) => {
                const key = `${c.pid}-${c.ip}-${c.port}`;
                return (
                  <tr key={key}>
                    <td>{c.process ?? `PID ${c.pid}`}{i === 0 && <span className="sec-badge badge-ok gp-top">busiest</span>}</td>
                    <td className="num">{c.ip.includes(':') ? `[${c.ip}]` : c.ip}:{c.port}{c.private && <span className="lat-sub"> local network</span>}</td>
                    <td className="r num">{Math.round(c.packets_per_s)}</td>
                    <td className="r num">{c.kbps < 1000 ? `${Math.round(c.kbps)} kbps` : `${(c.kbps / 1000).toFixed(1)} Mbps`}</td>
                    <td className="r">
                      <button type="button" className="btn btn-ghost" aria-pressed={picked === key} onClick={() => { setPicked(key); onPick(c.ip); }}>
                        {picked === key ? <><Check aria-hidden strokeWidth={1.75} /> Using</> : 'Use'}
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      {list.length > 0 && (
        <span className="gp-help">
          The game's own process with the most packets is usually the match server; voice chat is often a second, smaller stream.
          The port shown is the game's UDP port: it's not a TCP port, so use Ping (or TCP with a port the server accepts).
        </span>
      )}
    </div>
  );
}

function SessionView({ s, running, otherRunning, progress, error, rejected }: {
  s: Session; running: boolean; otherRunning: boolean; progress: Progress | null; error: string | null; rejected: string[];
}) {
  const done = s.rounds.length;
  const total = totalRounds(s);
  const finished = done >= total;
  const nextCond = condAt(done);
  const c = compare(s);
  const name = (k: Cond) => `${k} · ${s.labels[k]}`;
  const discard = () => setSession({ ...s, rounds: s.rounds.slice(0, -1), ...(done === 1 ? { ip: null } : {}) });

  return (
    <>
      <div className="gp-summary lat-meta">
        <span>Server <b className="num">{s.target}{s.ip && s.ip !== s.target ? ` (${s.ip})` : ''}</b></span>
        <span>{s.method === 'icmp' ? 'Ping' : `TCP connect :${s.port ?? '?'}`}</span>
        <span>Background: {LOAD_LABEL[s.load]}</span>
      </div>

      <ol className="gp-plan" aria-label="Rounds">
        {Array.from({ length: total }, (_, i) => {
          const k = condAt(i);
          const state = i < done ? 'done' : i === done ? (running ? 'running' : 'next') : 'todo';
          return (
            <li key={i} className={`gp-step gp-${state} gp-cond-${k}`} aria-current={state === 'next' || state === 'running' ? 'step' : undefined}>
              <span className="num">{i + 1}</span> {k}{state === 'done' && <Check size={12} strokeWidth={2} aria-label="done" />}
            </li>
          );
        })}
      </ol>

      {!finished && !running && (
        <div className="gp-next" role="status">
          <span className={`gp-badge gp-cond-${nextCond}`}>{nextCond}</span>
          <span>
            {done === 0
              ? <>Set up <b>{s.labels.A}</b>, then run round 1.</>
              : switchBefore(done)
                ? <>Switch to <b>{s.labels[nextCond]}</b> now{nextCond === 'A' ? ' (undo the change)' : ''}, then run round {done + 1}.</>
                : <>Keep <b>{s.labels[nextCond]}</b> as it is and run round {done + 1}.</>}
          </span>
        </div>
      )}

      <div className="gp-actions">
        {running
          ? <button type="button" className="btn btn-ghost" onClick={() => void invoke('latency_cancel')}><Square aria-hidden strokeWidth={1.75} /> Cancel round</button>
          : !finished && (
            <button type="button" className="btn btn-primary" disabled={otherRunning} onClick={() => void runRound(s)}>
              <Play aria-hidden strokeWidth={1.75} /> Run round {done + 1} ({name(nextCond)})
            </button>
          )}
        {!running && done > 0 && (
          <button type="button" className="btn btn-ghost" onClick={discard} title="For a round run with the wrong setup">
            <Undo2 aria-hidden strokeWidth={1.75} /> Discard round {done}
          </button>
        )}
        {otherRunning && !running && <span className="lat-meta">Waiting for the latency test to finish.</span>}
      </div>

      {running && <Live p={progress} round={done + 1} cond={name(nextCond)} />}
      {!running && error && (
        <div className="opt-note opt-warn lat-incomplete" role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div>
            <b>{error}</b>
            {rejected.length > 0 && <ul>{rejected.map((x, i) => <li key={i}>{x}</li>)}</ul>}
            {rejected.length > 0 && <span className="lat-meta">Run it again with the same setup.</span>}
          </div>
        </div>
      )}

      {done > 0 && <RoundsTable s={s} />}
      {c.pairsDone >= MIN_PAIRS || c.status === 'blocked' ? <ComparisonView c={c} s={s} finished={finished} /> : null}
    </>
  );
}

function Live({ p, round, cond }: { p: Progress | null; round: number; cond: string }) {
  const pct = p ? Math.min(100, (p.ms / Math.max(1, p.total_ms)) * 100) : 0;
  return (
    <div className="lat-live" role="status" aria-live="polite">
      <div className="lat-live-nums">
        <span>Round {round} <span className="num">{cond}</span></span>
        <span>{p?.stage === 'ramp' ? 'Starting the load' : 'Measuring'} <span className="num">{p ? `${Math.floor(p.ms / 1000)}/${Math.round(p.total_ms / 1000)} s` : ''}</span></span>
        <span>Ping <span className="num">{fmtMs(p?.rtt_ms)} ms</span></span>
        {p?.mbps != null && <span>GridLock load <span className="num">{fmtMs(p.mbps)} Mbps</span></span>}
      </div>
      <div className="lat-bar" aria-hidden><span style={{ width: `${pct}%` }} /></div>
    </div>
  );
}

function RoundsTable({ s }: { s: Session }) {
  return (
    <div className="lat-table-wrap gp-table">
      <table className="lat-table">
        <caption className="sr-only">Rounds so far</caption>
        <thead>
          <tr>
            <th>Round</th>
            <th className="r">Median</th>
            <th className="r">90th %</th>
            <th className="r" title="Answered probes only">Jitter</th>
            <th className="r" title="No answer within 1 s. May be the server rate-limiting probes, not network loss.">No answer</th>
            <th className="r" title="Everything crossing the adapter during the round, in + out">Adapter traffic</th>
            {s.load !== 'none' && <th className="r" title="GridLock's own background load">GridLock load</th>}
          </tr>
        </thead>
        <tbody>
          {s.rounds.map((r, i) => (
            <tr key={i}>
              <td><span className="lat-phase"><span className="num">{i + 1}</span><span className={`gp-badge gp-cond-${r.cond}`}>{r.cond}</span>{s.labels[r.cond]}</span></td>
              <td className="r num">{fmtMs(r.stats.p50)} ms</td>
              <td className="r num">{r.stats.at_least?.p90 ? '≥' : ''}{fmtMs(r.stats.p90)} ms</td>
              <td className="r num">{fmtMs(r.stats.jitter)} ms</td>
              <td className="r num">{fmtMs(r.stats.loss_pct)}%</td>
              <td className="r num">{r.iface_in_mbps == null ? '—' : `${fmtMs((r.iface_in_mbps ?? 0) + (r.iface_out_mbps ?? 0))} Mbps`}</td>
              {s.load !== 'none' && <td className="r num">{r.load_mbps == null ? '—' : `${fmtMs(r.load_mbps)} Mbps`}</td>}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ComparisonView({ c, s, finished }: { c: Comparison; s: Session; finished: boolean }) {
  const median = (v: number[]) => { const x = [...v].sort((a, b) => a - b); const m = x.length >> 1; return x.length % 2 ? x[m] : (x[m - 1] + x[m]) / 2; };
  return (
    <div className="gp-result">
      <div className="lat-sentence gp-headline">
        <b>{headline(c, s.labels)}</b>
        {c.status === 'tentative' && <span className="lat-meta"> Tentative: {c.pairsDone} pairs. {SOLID_PAIRS}+ pairs make a firmer result.</span>}
        {!finished && c.status !== 'blocked' && <span className="lat-meta"> So far; {s.pairs - c.pairsDone} more pair{s.pairs - c.pairsDone === 1 ? '' : 's'} planned.</span>}
      </div>

      {c.blockers.length > 0 && (
        <div className="opt-note opt-warn lat-incomplete" role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div><b>Why these rounds can't be compared</b><ul>{c.blockers.map((x, i) => <li key={i}>{x}</li>)}</ul></div>
        </div>
      )}

      {c.metrics.length > 0 && (
        <div className="lat-table-wrap">
          <table className="lat-table">
            <caption className="sr-only">A versus B</caption>
            <thead>
              <tr>
                <th />
                <th className="r">{s.labels.A} (A)</th>
                <th className="r">{s.labels.B} (B)</th>
                <th className="r" title="B minus A in each pair, in order">B − A per pair</th>
                <th>Result</th>
              </tr>
            </thead>
            <tbody>
              {c.metrics.map((m) => {
                const v = VERDICT[m.verdict];
                const u = m.unit === '%' ? '%' : ' ms';
                return (
                  <tr key={m.key}>
                    <td>{m.label}</td>
                    <td className="r num">{m.a.length ? `${fmtMs(median(m.a))}${u}` : '—'}</td>
                    <td className="r num">{m.b.length ? `${fmtMs(median(m.b))}${u}` : '—'}</td>
                    <td className="r num">{m.deltas.length ? m.deltas.map(signed).join(' · ') : '—'}</td>
                    <td className="gp-verdict">
                      <span className={`sec-badge badge-${v.tone}`}>{v.text()}{m.effect != null && (m.verdict === 'lower' || m.verdict === 'higher') ? ` ${fmtMs(Math.abs(m.effect))}${m.unit === '%' ? ' pts' : ' ms'}` : ''}</span>
                      {m.note && <span className="lat-meta">{m.note}</span>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {c.cautions.length > 0 && (
        <div className="opt-note lat-incomplete gp-cautions" role="status">
          <TriangleAlert size={14} strokeWidth={1.75} aria-hidden />
          <div><b>Read the result with these in mind</b><ul>{c.cautions.map((x, i) => <li key={i}>{x}</li>)}</ul></div>
        </div>
      )}

      {c.status !== 'blocked' && c.metrics.length > 0 && (
        <div className="gp-diff">
          <b>What GridLock saw change between A and B</b>
          {c.settingsDiff.length
            ? <ul>{c.settingsDiff.map((d) => <li key={d.key}>{d.label}: <span className="num">{d.a}</span> → <span className="num">{d.b}</span></li>)}</ul>
            : <p className="lat-meta">{c.settingsNote}</p>}
        </div>
      )}
      <div className="lat-meta lat-scope">
        Look at the 90th percentile as well as the median: the occasional spike is what you feel in a match. "No answer" can be the
        server limiting probes rather than real loss; it's the same for A and B, so the comparison still holds.
      </div>
    </div>
  );
}
