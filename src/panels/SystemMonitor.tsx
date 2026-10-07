// System Monitor. Hardware spec line, a stat strip with live SVG sparklines
// (CPU / RAM / GPU load / GPU temp / disk) and the collapsible Task-Manager
// process table — metrics are pushed, nothing here polls them.
import { AppWindow, ChevronDown, ChevronRight, ChevronUp, Pause, Play, RefreshCw, X } from 'lucide-react';
import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '../ipc';
import { useMetrics } from '../hooks/useMetrics';
import { useSwr } from '../hooks/useSwr';
import { showConfirm } from '../ui/confirm';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { Sparkline } from '../components/Sparkline';
import { Stat } from '../components/Controls';
import type { HardwareInfo, ProcRow } from '../types';

type SortKey = 'name' | 'pid' | 'cpu' | 'ram';
// Fixed direction per column (name/PID A→Z, CPU/RAM heaviest first).
const SORT_COLS: { key: SortKey; label: string; dir: 'ascending' | 'descending' }[] = [
  { key: 'name', label: 'Name', dir: 'ascending' },
  { key: 'pid', label: 'PID', dir: 'ascending' },
  { key: 'cpu', label: 'CPU', dir: 'descending' },
  { key: 'ram', label: 'RAM', dir: 'descending' },
];

const heat = (v: number, warm: number, hot: number) =>
  v >= hot ? 'var(--red)' : v >= warm ? 'var(--orange)' : 'var(--text)';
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
  // Expanded groups keyed by PID — the list re-sorts every second, so a row
  // index would point at a different process after the next refresh.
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

  // get_processes can take longer than the 1s tick on a loaded box; skip a tick
  // while one is in flight so calls never overlap or land out of order.
  const loading = useRef(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const load = useCallback(async () => {
    if (loading.current) return;
    loading.current = true;
    try {
      const rows = await invoke<ProcRow[]>('get_processes');
      if (alive.current) setProcs(rows || []);
    } finally {
      loading.current = false;
    }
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

  const toggle = useCallback((pid: number) =>
    setExpanded((s) => {
      const n = new Set(s);
      n.has(pid) ? n.delete(pid) : n.add(pid);
      return n;
    }), []);

  const SPECS: { k: string; v: string }[] = [
    { k: 'CPU', v: hw ? (hw.cores ? `${hw.cpu} · ${hw.cores}C` : hw.cpu) : 'Detecting…' },
    { k: 'GPU', v: hw ? (hw.gpu_vram ? `${hw.gpu} · ${hw.gpu_vram}GB` : hw.gpu) : 'Detecting…' },
    { k: 'RAM', v: hw?.ram ?? '—' },
    { k: 'OS', v: hw?.os ?? '—' },
  ];
  const live = !!m;
  const gpuKnown = gpu > 0 || temp > 0;

  return (
    <>
      <div className="page-header">
        <div className="page-title">System Monitor</div>
        <div className="page-sub">Live processor, memory, GPU and disk load, plus every running program.</div>
      </div>

      <div className="sm-specs dash-specs">
        {SPECS.map((s) => (
          <div className="sm-spec" key={s.k}><span className="sm-spec-k">{s.k}</span><span className="sm-spec-v">{s.v}</span></div>
        ))}
      </div>

      <div className="stat-strip">
        <StatCard label="CPU" unit="%" value={live ? Math.round(cpu) : null} color={heat(cpu, 60, 85)} spark={cpu} />
        <StatCard label="Memory" unit="%" value={live ? Math.round(ram) : null} color={heat(ram, 70, 88)} spark={ram} />
        <StatCard label="GPU load" unit="%" value={gpuKnown ? Math.round(gpu) : null} color={heat(gpu, 60, 90)} spark={gpu} />
        <StatCard label="GPU temp" unit="°C" value={temp > 0 ? Math.round(temp) : null} color={heat(temp, 70, 83)} spark={temp} sparkMax={110} />
        <Stat label="Disk C:" value={live ? <span className="num">{disk}<small>%</small></span> : '—'} sub={`uptime ${uptime}`} />
      </div>

      <div className="card sm-procs">
        <div className="card-title"><AppWindow aria-hidden strokeWidth={1.75} />
          Processes
          <div className="card-actions">
            <span className="meta">{visible.length}{filter ? ` of ${procs.length}` : ''}{paused ? ' · paused' : ''}</span>
            <input
              type="search"
              aria-label="Filter processes by name"
              placeholder="Filter…"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              className="sm-filter"
            />
            <button type="button" className="btn btn-quiet" onClick={() => void load()}>
              <RefreshCw size={14} strokeWidth={1.75} aria-hidden /> Refresh
            </button>
            <button type="button" className="btn btn-quiet" aria-pressed={paused} onClick={() => setPaused((p) => !p)}>
              {paused
                ? <><Play size={14} strokeWidth={1.75} aria-hidden /> Resume</>
                : <><Pause size={14} strokeWidth={1.75} aria-hidden /> Pause</>}
            </button>
          </div>
        </div>
        <div className="sm-table-wrap">
          <table className="sm-table">
            <thead>
              <tr>
                {SORT_COLS.map((c) => (
                  <th key={c.key} className={c.key === 'name' ? undefined : 'r'} aria-sort={sortBy === c.key ? c.dir : 'none'}>
                    <button type="button" className="btn-reset" onClick={() => setSortBy(c.key)}>
                      {c.label}
                      {sortBy === c.key && (c.dir === 'ascending'
                        ? <ChevronUp size={12} strokeWidth={2} aria-hidden />
                        : <ChevronDown size={12} strokeWidth={2} aria-hidden />)}
                    </button>
                  </th>
                ))}
                <th>Status</th>
                <th className="r"><span className="sr-only">Actions</span></th>
              </tr>
            </thead>
            <tbody>
              {visible.map((p) => (
                <ProcessRow
                  key={p.pid}
                  p={p}
                  open={expanded.has(p.pid)}
                  onToggle={toggle}
                  onKill={kill}
                />
              ))}
            </tbody>
          </table>
          {visible.length === 0 && <div className="empty">{procs.length ? 'No process matches the filter.' : 'Reading processes…'}</div>}
        </div>
      </div>
    </>
  );
}

const endBtn = (pid: number, name: string, onKill: (pid: number, name: string) => void) => (
  <button
    type="button"
    className="sm-kill"
    title={`End ${name}`}
    aria-label={`End ${name} (PID ${pid})`}
    onClick={(e) => { e.stopPropagation(); onKill(pid, name); }}
  ><X size={14} strokeWidth={1.75} aria-hidden /></button>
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

const statusTag = (s: string) => {
  const v = s.toLowerCase();
  const cls = v.includes('suspend') || v.includes('not responding') ? 'badge-warn' : 'badge-neutral';
  return <span className={`sec-badge ${cls}`}>{s}</span>;
};

// One Task-Manager group row (+ its expanded children). Memoized: a 1s refresh
// re-renders ONLY the rows whose values actually changed — idle processes stay
// put. Handlers are stable (useCallback in the parent) so they don't bust memo.
const ProcessRow = memo(
  function ProcessRow({ p, open, onToggle, onKill }: {
    p: ProcRow; open: boolean;
    onToggle: (pid: number) => void; onKill: (pid: number, name: string) => void;
  }) {
    const kids = p.children || [];
    return (
      <Fragment>
        <tr>
          <td className="sm-name">
            {kids.length ? (
              <button
                type="button"
                className="btn-reset sm-twisty"
                aria-expanded={open}
                aria-label={`${open ? 'Collapse' : 'Expand'} ${p.name} (${kids.length} processes)`}
                onClick={() => onToggle(p.pid)}
              ><ChevronRight size={12} strokeWidth={2} aria-hidden /></button>
            ) : (
              <span className="sm-twisty" />
            )}
            {p.name}
            {p.count > 1 && <span className="sm-count"> {p.count}</span>}
          </td>
          <td className="num r dim">{p.pid}</td>
          <td className="num r">{fmtCpu(p.cpu)}</td>
          <td className="num r">{fmtRam(p.ram)}</td>
          <td>{statusTag(p.status)}</td>
          <td className="r">{endBtn(p.pid, p.name, onKill)}</td>
        </tr>
        {open && kids.map((c) => (
          <tr key={`c-${c.pid}`} className="sm-child">
            <td className="sm-name">{c.name}</td>
            <td className="num r dim">{c.pid}</td>
            <td className="num r">{fmtCpu(c.cpu)}</td>
            <td className="num r">{fmtRam(c.ram)}</td>
            <td>{statusTag(c.status)}</td>
            <td className="r">{endBtn(c.pid, c.name, onKill)}</td>
          </tr>
        ))}
      </Fragment>
    );
  },
  (a, b) => a.open === b.open && a.onToggle === b.onToggle && a.onKill === b.onKill && sameRow(a.p, b.p),
);

function StatCard({ label, unit, value, color, spark, sparkMax = 100 }: { label: string; unit: string; value: number | null; color: string; spark: number; sparkMax?: number }) {
  return (
    <Stat label={label} value={value === null ? '—' : <span className="num" style={{ color }}>{value}<small>{unit}</small></span>}>
      {value !== null && <Sparkline value={spark} max={sparkMax} />}
    </Stat>
  );
}
