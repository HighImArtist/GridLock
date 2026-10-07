// Diagnose tab: one-click, read-only health report (diagnose.rs). Findings are
// worst-first; each may carry one safe fix — an allowlisted repair, a Windows
// page, the Drivers tab, or Windows Memory Diagnostic (after a confirm).
import { Activity, CircleCheck, FileWarning, OctagonAlert, Stethoscope, TriangleAlert, type LucideIcon } from 'lucide-react';
import { invoke } from '../../ipc';
import { showNotif } from '../../ui/notify';
import { addAudit } from '../../ui/audit';
import { showConfirm } from '../../ui/confirm';
import { createStore, useStore } from '../../ui/jobs';
import { Stat } from '../../components/Controls';
import { repairJob, requestRepair, REPAIRS } from './repairs';
import type { ActionResult, DiagFix, DiagReport, Severity } from '../../types';

const diagJob = createStore<{ running: boolean; report: DiagReport | null }>({ running: false, report: null });

const SEV_ICON: Record<Severity, LucideIcon> = { ok: CircleCheck, warn: TriangleAlert, danger: OctagonAlert };
const SEV_BADGE: Record<Severity, string> = { ok: 'badge-ok', warn: 'badge-warn', danger: 'badge-danger' };
const SEV_TEXT: Record<Severity, string> = { ok: 'ok', warn: 'check', danger: 'problem' };

export async function openWindowsPage(page: string) {
  const r = await invoke<ActionResult>('open_windows_page', { page });
  if (!r?.ok) showNotif(r?.error || 'Could not open that Windows page', '✕');
}

async function runDiagnose() {
  if (diagJob.get().running) return;
  diagJob.set((s) => ({ ...s, running: true }));
  const report = await invoke<DiagReport>('diag_report');
  const r = report ?? { ok: false, error: 'The health check did not return a result.' };
  diagJob.set({ running: false, report: r });
  if (r.ok) {
    const bad = (r.findings ?? []).filter((f) => f.severity !== 'ok').length;
    addAudit('TROUBLESHOOT', bad ? `Health check: ${bad} item(s) need attention` : 'Health check: no problems found', bad ? 'warn' : 'ok');
  }
}

function memoryTest() {
  showConfirm(
    'Test memory?',
    'Windows Memory Diagnostic will open and ask whether to restart now or test at the next restart. The test runs before Windows starts and takes 10-20 minutes; results appear here after the next health check. Save your work first if you choose to restart now.',
    () => {
      void invoke<ActionResult>('diag_memory_test').then((r) => {
        if (r?.ok) { showNotif('Windows Memory Diagnostic opened', '✓'); addAudit('TROUBLESHOOT', 'Windows Memory Diagnostic opened', 'info'); }
        else showNotif(r?.error || 'Could not open Windows Memory Diagnostic', r?.needs_admin ? '⚠' : '✕');
      });
    },
    undefined,
    { confirmLabel: 'Open memory test' },
  );
}

function fmtUptime(s: number): string {
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  return d > 0 ? `${d}d ${h}h` : `${h}h ${Math.floor((s % 3600) / 60)}m`;
}

export function Diagnose({ onTab }: { onTab: (tab: 'drivers' | 'repair') => void }) {
  const { running, report } = useStore(diagJob);
  const repair = useStore(repairJob);

  const doFix = (fix: DiagFix) => {
    switch (fix.kind) {
      case 'repair':
        if (!REPAIRS.some((r) => r.id === fix.target)) return;
        requestRepair(fix.target);
        break;
      case 'page': void openWindowsPage(fix.page); break;
      case 'tab': onTab(fix.tab); break;
      case 'mdsched': memoryTest(); break;
    }
  };

  const findings = report?.findings ?? [];
  const count = (s: Severity) => findings.filter((f) => f.severity === s).length;
  const runningRepair = repair.running ? REPAIRS.find((r) => r.id === repair.id) : undefined;

  return (
    <>
      <div className="card mb8">
        <div className="card-title">
          <Stethoscope aria-hidden strokeWidth={1.75} />
          Health check
          <button type="button" className="btn btn-primary" disabled={running} onClick={() => void runDiagnose()}>
            <Activity aria-hidden strokeWidth={1.75} /> {running ? 'Checking…' : report ? 'Check again' : 'Run health check'}
          </button>
        </div>
        <div className="opt-card-sub">
          Reads, never changes: blue screens and unexpected shutdowns (30 days), crash dumps, app crashes (7 days), drive health and wear,
          free space, failed Windows Updates, pending restarts, devices that failed to start, hardware errors and Reliability Monitor. Takes 10-40 seconds.
        </div>
        {running && <div className="opt-note" role="status">Reading event logs, storage health and Reliability Monitor…</div>}
        {!running && report && !report.ok && <div className="opt-note opt-warn">{report.error ?? 'The health check failed.'}</div>}
        {!running && !report && <div className="opt-note">Run the check to get a plain-English report with a fix for each problem where a safe one exists.</div>}
        {runningRepair && (
          <div className="opt-note flex-between" role="status">
            <span>Running {runningRepair.label} — output appears in the Repair tab.</span>
            <button type="button" className="btn btn-quiet" onClick={() => onTab('repair')}>Show output</button>
          </div>
        )}
      </div>

      {report?.ok && (
        <>
          <div className="stat-strip" aria-label="Health summary">
            <Stat label="Problems" value={<span className={count('danger') ? 'ovt-danger' : undefined}>{count('danger')}</span>} sub="need action now" />
            <Stat label="Worth checking" value={<span className={count('warn') ? 'ovt-warn' : undefined}>{count('warn')}</span>} sub="warnings" />
            <Stat
              label="Stability index"
              value={report.stability ? report.stability.value.toFixed(1) : '—'}
              unit={report.stability ? '/ 10' : undefined}
              sub={report.stability ? `Reliability Monitor, ${report.stability.time}` : 'not available on this PC'}
            />
            <Stat label="Uptime" value={report.uptime_s != null ? fmtUptime(report.uptime_s) : '—'} sub={report.boot ? `since ${report.boot}` : 'unknown'} />
          </div>

          <div className="card mb8">
            <div className="card-title">
              Findings
              <span className="meta">{report.elevated ? 'full detail' : 'some details need administrator'}</span>
            </div>
            {findings.map((f) => {
              const Icon = SEV_ICON[f.severity] ?? CircleCheck;
              return (
                <div className="sec-item" key={f.id}>
                  <span className={`sec-icon ${f.severity}`}><Icon size={16} strokeWidth={1.75} aria-hidden /></span>
                  <div className="sec-text">
                    <div className="sec-name">{f.title}</div>
                    {f.detail && <div className="sec-desc">{f.detail}</div>}
                  </div>
                  <span className={`sec-badge ${SEV_BADGE[f.severity]}`}>{SEV_TEXT[f.severity]}</span>
                  {f.fix && (
                    <button
                      type="button"
                      className="btn btn-ghost"
                      disabled={f.fix.kind === 'repair' && repair.running}
                      onClick={() => doFix(f.fix!)}
                    >
                      {f.fix.label}
                    </button>
                  )}
                </div>
              );
            })}
          </div>

          <div className="card mb8">
            <div className="card-title"><FileWarning aria-hidden strokeWidth={1.75} />Crash history<span className="meta">30 days</span></div>
            {(report.bugchecks?.length ?? 0) === 0
              ? <div className="opt-note">No blue screens recorded.</div>
              : (
                <div className="ts-table-wrap">
                  <table className="ts-table">
                    <thead><tr><th>When</th><th>Stop code</th><th>Name</th></tr></thead>
                    <tbody>
                      {report.bugchecks!.map((b, i) => (
                        <tr key={i}><td className="ts-mono">{b.time}</td><td className="ts-mono">{b.code ?? 'unknown'}</td><td>{b.name ?? 'not in GridLock\'s table'}</td></tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            <div className="opt-note">
              {!report.dumps?.ok
                ? 'Crash dumps in %SystemRoot%\\Minidump: listing needs administrator.'
                : (report.dumps.items.length === 0
                  ? 'No crash dumps in %SystemRoot%\\Minidump.'
                  : `${report.dumps.items.length} crash dump(s) in %SystemRoot%\\Minidump — newest ${report.dumps.items[0].name} (${report.dumps.items[0].time}). Open them with WinDbg (Microsoft Store) to see the faulting driver.`)}
            </div>
          </div>

          <div className="card">
            <div className="card-title">App crashes and hangs<span className="meta">7 days</span></div>
            {(report.crashes?.length ?? 0) === 0
              ? <div className="opt-note">No app crashes or hangs recorded.</div>
              : (
                <div className="ts-table-wrap">
                  <table className="ts-table">
                    <thead><tr><th>App</th><th className="ts-num">Crashes</th><th className="ts-num">Hangs</th><th>Last</th></tr></thead>
                    <tbody>
                      {report.crashes!.map((c) => (
                        <tr key={c.app}><td>{c.app || 'unknown'}</td><td className="ts-num">{c.crashes}</td><td className="ts-num">{c.hangs}</td><td className="ts-mono">{c.last}</td></tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
          </div>
        </>
      )}
    </>
  );
}
