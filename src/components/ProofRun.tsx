// Before/After FPS Proof (P3 trust feature). Drives the PresentMon backend to
// MEASURE a lever instead of asserting it: capture a baseline, apply the lever,
// capture again — GridLock derives an HONEST verdict from real frame data and
// saves it. Reusable: drop <ProofRun lever="fps-boost" label="FPS Boost" /> into
// any lever panel. Hides itself when PresentMon isn't bundled (no proof = no card).
import { useEffect, useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';

interface Stats { avg_fps: number; p1_low_fps: number; p01_low_fps: number; gpu_busy_pct: number; frames: number; bound: string }
interface Run { id: string; captured_at: number; label: string; process: string; stats: Stats }
interface Delta { avg_fps: number; p1_low: number; p01_low: number; avg_fps_pct: number; p1_low_pct: number }
interface Report { id: string; created_at: number; lever: string; label: string; process: string; baseline: Stats; after: Stats; delta: Delta; verdict: string; summary: string }

// Verdict → badge style. Mirrors the backend's classify_delta() strings exactly.
const VERDICT: Record<string, { badge: string; cls: string; label: string }> = {
  improved:     { badge: '✓', cls: 'badge-ok',      label: 'Proven gain' },
  regressed:    { badge: '✕', cls: 'badge-danger',  label: 'Regression' },
  mixed:        { badge: '≈', cls: 'badge-warn',    label: 'Mixed' },
  neutral:      { badge: '–', cls: 'badge-neutral', label: 'No change' },
  inconclusive: { badge: '?', cls: 'badge-neutral', label: 'Inconclusive' },
};

type Phase = 'idle' | 'baseline' | 'ready-after' | 'after';

export function ProofRun({ lever, label }: { lever: string; label: string }) {
  const [available, setAvailable] = useState<boolean | null>(null);
  const [proc, setProc] = useState('');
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
      durationSecs: secs, process: proc.trim() || null, label: kind,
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
    showNotif(`Baseline: ${run.stats.avg_fps.toFixed(0)} fps avg — now apply ${label}, then Capture After`, '⏱');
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
      showNotif(`${label}: ${VERDICT[res.report.verdict]?.label ?? res.report.verdict}`, '📊');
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
      <div className="card-title">📊 Before / After FPS Proof</div>
      <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6, marginBottom: 10 }}>
        Don’t take the claim on faith — <b>measure it</b>. Capture a baseline with your game running, apply the lever, then capture
        again. GridLock reads avg FPS and 1% lows from real frame data (Intel PresentMon) and reports an honest verdict drawn only
        from the numbers. BCD / global timer changes are excluded from any FPS claim.
      </div>

      <div className="sec-item">
        <div className="sec-text" style={{ display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap' }}>
          <label style={{ fontSize: 11, color: 'var(--text2)' }}>
            Game exe&nbsp;
            <input value={proc} onChange={(e) => setProc(e.target.value)} placeholder="all processes" disabled={locked} style={{ width: 130 }} />
          </label>
          <label style={{ fontSize: 11, color: 'var(--text2)' }}>
            Seconds&nbsp;
            <input type="number" inputMode="numeric" min={5} max={600} value={secsRaw} disabled={locked}
              onChange={(e) => setSecsRaw(e.target.value)}
              onBlur={() => setSecsRaw(String(clampSecs(secsRaw)))} style={{ width: 64 }} />
          </label>
        </div>
        <div className="btn-row" style={{ margin: 0 }}>
          {phase === 'ready-after' || phase === 'after' ? (
            <>
              <button className="btn btn-primary" disabled={busy} onClick={() => void runAfter()}>
                {phase === 'after' ? `Capturing ${secs}s…` : '② Capture After'}
              </button>
              <button className="btn btn-ghost" disabled={busy} onClick={() => { setPhase('idle'); setBaseline(null); }}>Cancel</button>
            </>
          ) : (
            <button className="btn btn-primary" disabled={busy} onClick={() => void runBaseline()}>
              {phase === 'baseline' ? `Capturing ${secs}s…` : '① Capture Baseline'}
            </button>
          )}
        </div>
      </div>

      {phase === 'ready-after' && baseline && (
        <div style={{ fontSize: 11, color: 'var(--accent)', marginTop: 6, lineHeight: 1.5 }}>
          Baseline captured: {baseline.stats.avg_fps.toFixed(0)} fps avg · {baseline.stats.p1_low_fps.toFixed(0)} fps 1% low —
          apply <b>{label}</b> now, then click <b>Capture After</b>.
        </div>
      )}

      {reports.length > 0 && (
        <div style={{ marginTop: 12 }}>
          <div style={{ fontSize: 11, color: 'var(--text3)', marginBottom: 6 }}>Saved measurements for this lever</div>
          {reports.map((r) => {
            const v = VERDICT[r.verdict] ?? VERDICT.neutral;
            return (
              <div className="sec-item" key={r.id}>
                <div className="sec-text">
                  <div className="sec-name">
                    <span className={`sec-badge ${v.cls}`} style={{ fontSize: 9, marginRight: 6 }}>{v.badge} {v.label}</span>
                    {r.process || 'all processes'}
                  </div>
                  <div className="sec-desc" style={{ fontSize: 11 }}>{r.summary}</div>
                </div>
                <div className="btn-row" style={{ margin: 0 }}>
                  <button className="btn btn-ghost" style={{ fontSize: 11 }} title="Delete this measurement" aria-label={`Delete measurement for ${r.process || 'all processes'}`} onClick={() => void del(r.id)}>✕</button>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
