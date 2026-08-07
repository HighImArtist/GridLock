// System Monitor (v3). Hardware specs strip, four live SVG sparklines
// (CPU / RAM / GPU load / GPU temp) and the collapsible Task-Manager process
// tree — same data sources and 250ms push cadence as v2, nothing polls metrics.
import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '../ipc';
import { useMetrics } from '../hooks/useMetrics';
import { useSwr } from '../hooks/useSwr';
import { showConfirm } from '../ui/confirm';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { Sparkline } from '../components/Sparkline';
import type { HardwareInfo, ProcRow } from '../types';

type SortKey = 'name' | 'pid' | 'cpu' | 'ram';

const heat = (v: number, warm: number, hot: number) =>
  v >= hot ? 'var(--accent)' : v >= warm ? 'var(--orange)' : 'var(--text)';
const fmtCpu = (v: number) => `${v.toFixed(1)}%`;
const fmtRam = (v: number) => `${v.toFixed(1)} MB`;

function useUptimeStr(raw: string | undefined): string {
  const [, tick] = useState(0);
  const base = useRef<{ secs: number; at: number } | null>(null);
  useEffect(() => {
    if (!raw) return;
    const p = String(raw).split(':').map((x) => parseInt(x, 10));
    base.current = { secs: (p[0] || 0) * 3600 + (p[1] || 0) * 60 + (p[2] || 0), at: Date.now() };
  }, [raw]);
  useEffect(() => {
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  if (!base.current) return '—';
  const total = base.current.secs + Math.floor((Date.now() - base.current.at) / 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(Math.floor(total / 3600))}:${pad(Math.floor((total % 3600) / 60))}:${pad(total % 60)}`;
}

export function SystemMonitor() {
  const m = useMetrics();
  const { data: hw } = useSwr<HardwareInfo>('get_hardware_info');
  const [procs, setProcs] = useState<ProcRow[]>([]);
  const [filter, setFilter] = useState('');
  const [sortBy, setSortBy] = useState<SortKey>('cpu');
  const [expanded, setExpanded] = useState<Set<number>>(new Set());
  const [paused, setPaused] = useState(false);
  const pausedRef = useRef(paused);
  pausedRef.current = paused;

  const cpu = Number(m?.cpu) || 0;
  const ram = Number(m?.ram) || 0;
  const gpu = Number(m?.gpu_usage) || 0;
  const temp = Number(m?.gpu_temp) || 0;
  const disk = Math.round(Number(m?.disk) || 0);
  const uptime = useUptimeStr(m?.uptime);

  const load = useCallback(async () => {
    setProcs((await invoke<ProcRow[]>('get_processes')) || []);
  }, []);

  useEffect(() => {
    void load();
    // Process tree refreshes at 1s — decoupled from the 250ms metrics push. Rows
    // are memoized (see ProcessRow) so a refresh only reconciles rows that changed.
    const t = window.setInterval(() => { if (!pausedRef.current) void load(); }, 1000);
    return () => clearInterval(t);
  }, [load]);

  const visible = useMemo(() => {
    const f = filter.toLowerCase();
    const list = f ? procs.filter((p) => p.name.toLowerCase().includes(f)) : [...procs];
    list.sort((a, b) =>
      sortBy === 'name' ? a.name.localeCompare(b.name)
        : sortBy === 'pid' ? a.pid - b.pid
        : sortBy === 'ram' ? b.ram - a.ram
        : b.cpu - a.cpu,
    );
    return list;
  }, [procs, filter, sortBy]);

  // Stable identities so memoized rows don't re-render just because the parent did.
  const kill = useCallback((pid: number, name: string) => {
    showConfirm('End Process', `End "${name}" (PID ${pid})? Unsaved data in this process will be lost.`, async () => {
      const res = await invoke<{ ok: boolean }>('kill_process', { pid });
      if (res?.ok) {
        addAudit('PROCESS KILL', `${name} (${pid})`, 'warn');
        showNotif(`Ended ${name}`, '✓');
        void load();
      } else {
        showNotif('Could not end process (may need admin)', '✕');
      }
    });
  }, [load]);

  const toggle = useCallback((idx: number) =>
    setExpanded((s) => {
      const n = new Set(s);
      n.has(idx) ? n.delete(idx) : n.add(idx);
      return n;
    }), []);

  const SPECS: { k: string; v: string }[] = [
    { k: 'Processor', v: hw ? (hw.cores ? `${hw.cpu} · ${hw.cores}C` : hw.cpu) : 'Detecting…' },
    { k: 'Graphics', v: hw ? (hw.gpu_vram ? `${hw.gpu} · ${hw.gpu_vram}GB` : hw.gpu) : 'Detecting…' },
    { k: 'Memory', v: hw?.ram ?? '—' },
    { k: 'Disk C:', v: `${disk}%` },
    { k: 'Uptime', v: uptime },
    { k: 'OS', v: hw?.os ?? '—' },
  ];

  return (
    <>
      <div className="page-header">
        <div className="page-title">System Monitor</div>
        <div className="page-sub">What your PC is doing right now - processor, memory, disk and network - plus every running program.</div>
      </div>

      <div className="sm-specs">
        {SPECS.map((s, i) => (
          <Fragment key={s.k}>
            {i > 0 && <div className="sm-spec-sep" />}
            <div className="sm-spec"><div className="sm-spec-k">{s.k}</div><div className="sm-spec-v">{s.v}</div></div>
          </Fragment>
        ))}
      </div>

      <div className="sm-grid">
        <StatCard label="CPU Load" unit="%" value={Math.round(cpu)} color={heat(cpu, 60, 85)} spark={cpu} />
        <StatCard label="Memory" unit="%" value={Math.round(ram)} color={heat(ram, 70, 88)} spark={ram} />
        <StatCard label="GPU Load" unit="%" value={Math.round(gpu)} color={heat(gpu, 60, 90)} spark={gpu} />
        <StatCard label="GPU Temp" unit="°C" value={Math.round(temp)} color={heat(temp, 70, 83)} spark={temp} sparkMax={110} />
      </div>

      <div className="card">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
          <div className="card-title" style={{ margin: 0 }}>Task Manager — Top Processes</div>
          <div style={{ display: 'flex', gap: 8 }}>
            <input
              placeholder="Filter…"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              style={{ background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '5px 10px', color: 'var(--text)', fontSize: 12, outline: 'none', width: 140 }}
            />
            <button className="btn btn-ghost" onClick={() => void load()}>↻ Refresh</button>
            <button className="btn btn-ghost" onClick={() => setPaused((p) => !p)}>{paused ? '▶ Resume' : '⏸ Pause'}</button>
          </div>
        </div>
        <table style={{ width: '100%', borderCollapse: 'collapse', fontSize: 12 }}>
          <thead>
            <tr style={{ textAlign: 'left', color: 'var(--text3)', fontSize: 11, borderBottom: '0.5px solid var(--border)' }}>
              <th style={{ padding: '6px 4px', cursor: 'pointer' }} onClick={() => setSortBy('name')}>Name</th>
              <th style={{ padding: '6px 4px', cursor: 'pointer' }} onClick={() => setSortBy('pid')}>PID</th>
              <th style={{ padding: '6px 4px', cursor: 'pointer' }} onClick={() => setSortBy('cpu')}>CPU</th>
              <th style={{ padding: '6px 4px', cursor: 'pointer' }} onClick={() => setSortBy('ram')}>RAM</th>
              <th style={{ padding: '6px 4px' }}>Status</th>
              <th style={{ padding: '6px 4px' }} />
            </tr>
          </thead>
          <tbody>
            {visible.map((p, idx) => (
              <ProcessRow
                key={`${p.pid}-${idx}`}
                p={p}
                idx={idx}
                open={expanded.has(idx)}
                onToggle={toggle}
                onKill={kill}
              />
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

const endBtn = (pid: number, name: string, onKill: (pid: number, name: string) => void) => (
  <button
    onClick={(e) => { e.stopPropagation(); onKill(pid, name); }}
    style={{ background: 'color-mix(in srgb, var(--red) 13%, transparent)', color: 'var(--red)', border: '0.5px solid color-mix(in srgb, var(--red) 27%, transparent)', borderRadius: 4, padding: '2px 8px', fontSize: 11, cursor: 'pointer' }}
  >End</button>
);

// True when two snapshots of the same process group are display-identical, so the
// memoized row can skip reconciliation. Compares the scalar fields the row shows
// plus a cheap per-child (pid/cpu/ram/status) check.
function sameRow(a: ProcRow, b: ProcRow): boolean {
  if (a.pid !== b.pid || a.name !== b.name || a.cpu !== b.cpu || a.ram !== b.ram || a.status !== b.status || a.count !== b.count) return false;
  const ac = a.children || [], bc = b.children || [];
  if (ac.length !== bc.length) return false;
  for (let i = 0; i < ac.length; i++) {
    if (ac[i].pid !== bc[i].pid || ac[i].cpu !== bc[i].cpu || ac[i].ram !== bc[i].ram || ac[i].status !== bc[i].status) return false;
  }
  return true;
}

// One Task-Manager group row (+ its expanded children). Memoized: a 1s refresh
// re-renders ONLY the rows whose values actually changed — idle processes stay
// put. Handlers are stable (useCallback in the parent) so they don't bust memo.
const ProcessRow = memo(
  function ProcessRow({ p, idx, open, onToggle, onKill }: {
    p: ProcRow; idx: number; open: boolean;
    onToggle: (idx: number) => void; onKill: (pid: number, name: string) => void;
  }) {
    const kids = p.children || [];
    return (
      <Fragment>
        <tr style={{ borderBottom: '0.5px solid var(--border)' }}>
          <td style={{ padding: '6px 4px', fontWeight: 500 }}>
            {kids.length ? (
              <span onClick={() => onToggle(idx)} style={{ cursor: 'pointer', marginRight: 4, display: 'inline-block', transform: open ? 'rotate(90deg)' : 'none', transition: 'transform 0.15s' }}>▶</span>
            ) : (
              <span style={{ display: 'inline-block', width: 14 }} />
            )}
            {p.name}
            {p.count > 1 && <span style={{ color: 'var(--text3)', fontWeight: 400 }}> ({p.count})</span>}
          </td>
          <td style={{ padding: '6px 4px', color: 'var(--text3)' }}>{p.pid}</td>
          <td style={{ padding: '6px 4px' }}>{fmtCpu(p.cpu)}</td>
          <td style={{ padding: '6px 4px' }}>{fmtRam(p.ram)}</td>
          <td style={{ padding: '6px 4px' }}><span className="sec-badge badge-ok" style={{ fontSize: 10 }}>{p.status}</span></td>
          <td style={{ padding: '6px 4px', textAlign: 'right' }}>{endBtn(p.pid, p.name, onKill)}</td>
        </tr>
        {open && kids.map((c) => (
          <tr key={`c-${c.pid}`} style={{ borderBottom: '0.5px solid var(--border)', background: 'var(--bg3)' }}>
            <td style={{ padding: '6px 4px', paddingLeft: 24 }}>├─ {c.name}</td>
            <td style={{ padding: '6px 4px', color: 'var(--text3)' }}>{c.pid}</td>
            <td style={{ padding: '6px 4px' }}>{fmtCpu(c.cpu)}</td>
            <td style={{ padding: '6px 4px' }}>{fmtRam(c.ram)}</td>
            <td style={{ padding: '6px 4px' }}><span className="sec-badge badge-ok" style={{ fontSize: 10 }}>{c.status}</span></td>
            <td style={{ padding: '6px 4px', textAlign: 'right' }}>{endBtn(c.pid, c.name, onKill)}</td>
          </tr>
        ))}
      </Fragment>
    );
  },
  (a, b) => a.open === b.open && a.idx === b.idx && a.onToggle === b.onToggle && a.onKill === b.onKill && sameRow(a.p, b.p),
);

function StatCard({ label, unit, value, color, spark, sparkMax = 100 }: { label: string; unit: string; value: number; color: string; spark: number; sparkMax?: number }) {
  return (
    <div className="sm-stat">
      <div className="sm-stat-k">{label}</div>
      <div className="sm-stat-v" style={{ color }}><span>{value}</span><span className="sm-stat-u">{unit}</span></div>
      <Sparkline value={spark} max={sparkMax} color={color} />
    </div>
  );
}
