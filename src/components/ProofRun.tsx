// Before/After FPS Proof (P3 trust feature). Drives the PresentMon backend to
// MEASURE a lever instead of asserting it: capture a baseline, apply the lever,
// capture again — GridLock derives an HONEST verdict from real frame data and
// saves it. Reusable: drop <ProofRun lever="fps-boost" label="FPS Boost" /> into
// any lever panel. Hides itself when PresentMon isn't bundled (no proof = no card).
import { useEffect, useState } from 'react';
import { Activity, Info, X } from 'lucide-react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';

interface Stats { avg_fps: number; p1_low_fps: number; p01_low_fps: number; gpu_busy_pct: number; frames: number; bound: string; window_fps?: number[]; sync_interval?: number | null }
interface Run { id: string; captured_at: number; label: string; process: string; stats: Stats }
interface Delta { avg_fps: number; p1_low: number; p01_low: number; avg_fps_pct: number; p1_low_pct: number }
interface Report { id: string; created_at: number; lever: string; label: string; process: string; baseline: Stats; after: Stats; delta: Delta; verdict: string; summary: string }

// Verdict → badge style. Mirrors the backend's classify_delta() strings exactly.
const VERDICT: Record<string, { cls: string; label: string }> = {
  improved:     { cls: 'badge-ok',      label: 'Measured gain' },
  regressed:    { cls: 'badge-danger',  label: 'Regression' },
  mixed:        { cls: 'badge-warn',    label: 'Mixed' },
  neutral:      { cls: 'badge-neutral', label: 'No change' },
  inconclusive: { cls: 'badge-neutral', label: 'Inconclusive' },
};

// What the GPU-busy reading can and can't tell us.
const BOUND: Record<string, string> = {
  gpu: 'GPU-bound (GPU busy ≥95%)',
  capped: 'frame-capped by VSync — gains won\'t show',
  cpu_or_limit: 'GPU not saturated: CPU, a frame limiter or another wait',
  unknown: 'GPU load not reported',
  cpu: 'GPU not saturated',
};

type Phase = 'idle' | 'baseline' | 'ready-after' | 'after';

export function ProofRun({ lever, label }: { lever: string; label: string }) {
  const [available, setAvailable] = useState<boolean | null>(null);
  const [proc, setProc] = useState('');
  const procOk = /^[\w .+()-]{1,60}\.exe$/i.test(proc.trim());
  // Raw text while typing (so "1" on the way to "120" isn't clamped to 5);
  // clamped to 5–600 on blur and whenever a capture starts.
  const [secsRaw, setSecsRaw] = useState('60');
  const clampSecs = (raw: string) => Math.max(5, Math.min(600, Math.round(Number(raw)) || 60));
  const secs = clampSecs(secsRaw);
  const [phase, setPhase] = useState<Phase>('idle');
  const [baseline, setBaseline] = useState<Run | null>(null);
  const [reports, setReports] = useState<Report[]>([]);

  useEffect(() => {
    void invoke<{ ok: boolean; available?: boolean }>('pm_available').then((r) => setAvailable(!!r?.available));
    void refresh();
  }, []);

  async function refresh() {
    const r = await invoke<{ ok: boolean; reports?: Report[] }>('pm_list_reports');
    if (r?.ok) setReports((r.reports ?? []).filter((x) => x.lever === lever));
  }

  async function capture(kind: 'baseline' | 'after'): Promise<Run | null> {
    setSecsRaw(String(secs)); // normalise the field to what is actually sent
    const res = await invoke<{ ok: boolean; run?: Run; error?: string }>('pm_capture', {
      durationSecs: secs, process: proc.trim(), label: kind,
    });
    if (!res?.ok || !res.run) { showNotif(res?.error || 'Capture failed', '✕'); return null; }
    return res.run;
  }

  async function runBaseline() {
    setPhase('baseline');
    const run = await capture('baseline');
    if (!run) { setPhase('idle'); return; }
    setBaseline(run);
    setPhase('ready-after');
    showNotif(`Baseline: ${run.stats.avg_fps.toFixed(0)} fps avg — now apply ${label}, then Capture After`, '✓');
  }

  async function runAfter() {
    if (!baseline) return;
    setPhase('after');
    const after = await capture('after');
    if (!after) { setPhase('ready-after'); return; }
    const res = await invoke<{ ok: boolean; report?: Report; error?: string }>('pm_report_finalize', {
      lever, label, baselineId: baseline.id, afterId: after.id,
    });
    setPhase('idle'); setBaseline(null);
    if (res?.ok && res.report) {
      showNotif(`${label}: ${VERDICT[res.report.verdict]?.label ?? res.report.verdict}`, '✓');
      addAudit('FPS PROOF', `${label}: ${res.report.summary}`, res.report.verdict === 'regressed' ? 'warn' : 'ok');
      await refresh();
    } else {
      showNotif(res?.error || 'Could not save report', '✕');
    }
  }

  async function del(id: string) {
    const res = await invoke<{ ok: boolean; error?: string }>('pm_report_delete', { id });
    if (!res || res.ok === false) showNotif(res?.error || 'Could not delete the measurement', '✕');
    await refresh();
  }

  // No PresentMon bundled ⇒ no proof flow at all (don't show a dead control).
  if (available === false) return null;

  const busy = phase === 'baseline' || phase === 'after';
  const locked = busy || phase === 'ready-after';

  return (
    <div className="card mb8">
      <div className="card-title"><Activity aria-hidden strokeWidth={1.75} />
        Before / after FPS proof
        <span className="meta">PresentMon</span>
      </div>
      <p className="pr-copy">
        Measure it instead of trusting it. Capture a baseline with your game running, apply the lever, then capture again in the
        same spot. GridLock reads only that game's frames, splits each capture into 5-second windows, and calls it a gain only when
        the change is larger than the run's own ups and downs. One before/after pair is still one sample: repeat it to be sure.
        FPS and frame pacing are not input lag, and a VSync or frame-rate cap hides any gain.
      </p>

      <div className="sec-item">
        <div className="sec-text pr-fields">
          <label>
            Game exe
            <input value={proc} onChange={(e) => setProc(e.target.value)} placeholder="game.exe (required)" disabled={locked} className="pr-proc"
              aria-invalid={proc !== '' && !procOk} title="The game's exe name, as shown in Task Manager → Details" />
          </label>
          <label>
            Seconds
            <input type="number" inputMode="numeric" min={5} max={600} value={secsRaw} disabled={locked}
              onChange={(e) => setSecsRaw(e.target.value)}
              onBlur={() => setSecsRaw(String(clampSecs(secsRaw)))} className="pr-secs num" />
          </label>
        </div>
        <div className="flex-gap8">
          {phase === 'ready-after' || phase === 'after' ? (
            <>
              <button type="button" className="btn btn-quiet" disabled={busy} onClick={() => { setPhase('idle'); setBaseline(null); }}>Cancel</button>
              <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void runAfter()}>
                {phase === 'after' ? `Capturing ${secs}s…` : '2. Capture after'}
              </button>
            </>
          ) : (
            <button type="button" className="btn btn-primary" disabled={busy || !procOk} title={procOk ? undefined : 'Enter the game exe first'} onClick={() => void runBaseline()}>
              {phase === 'baseline' ? `Capturing ${secs}s…` : '1. Capture baseline'}
            </button>
          )}
        </div>
      </div>

      {phase === 'ready-after' && baseline && (
        <div className="alert alert-info pr-next">
          <span className="alert-icon"><Info size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>
            Baseline captured: <span className="num">{baseline.stats.avg_fps.toFixed(0)}</span> fps avg ·{' '}
            <span className="num">{baseline.stats.p1_low_fps.toFixed(0)}</span> fps 1% low · {BOUND[baseline.stats.bound] ?? baseline.stats.bound}.
            Apply <b>{label}</b> now, then click <b>Capture after</b> in the same place in the game.
          </div>
        </div>
      )}

      {reports.length > 0 && (
        <>
          <div className="pr-sub">Saved measurements</div>
          {reports.map((r) => {
            const v = VERDICT[r.verdict] ?? VERDICT.neutral;
            return (
              <div className="sec-item" key={r.id}>
                <div className="sec-text">
                  <div className="sec-name">{r.process || 'all processes (older measurement, other apps mixed in)'}</div>
                  <div className="sec-desc">{r.summary}</div>
                </div>
                <span className={`sec-badge ${v.cls}`}>{v.label}</span>
                <button type="button" className="btn btn-quiet pr-del" title="Delete this measurement" aria-label={`Delete measurement for ${r.process || 'all processes'}`} onClick={() => void del(r.id)}>
                  <X size={14} strokeWidth={1.75} aria-hidden />
                </button>
              </div>
            );
          })}
        </>
      )}
    </div>
  );
}
