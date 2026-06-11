// System Monitor — Phase 1 overhaul. An at-a-glance cybernetic dashboard: an
// accurate hardware specs strip, four live SVG sparklines (CPU / RAM / GPU load
// / GPU temp) and the collapsible Task-Manager process tree. The metric values
// arrive on the shared push bus (~250ms while focused); a single rAF loop eases
// each sparkline toward its samples so the lines render buttery-smooth at 60fps
// without any chart library. Nothing here polls.
import type { PanelComponent, MetricsPayload, ProcRow, HardwareInfo } from '../types';
import { invoke } from '../ipc';
import { onMetrics } from '../metrics';
import { showConfirm } from '../ui/confirm';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';

const SAMPLES = 60; // points per sparkline (~15s of history at 250ms)

// One hand-rolled SVG sparkline: a scrolling ring buffer of samples plus a
// per-frame eased "render" buffer that chases it, redrawn as a polyline (line)
// and polygon (area). O(SAMPLES) per frame — trivially cheap for four of them.
class Spark {
  private vals = new Array(SAMPLES).fill(0);
  private render = new Array(SAMPLES).fill(0);
  constructor(private line: SVGPolylineElement, private area: SVGPolygonElement, private max = 100) {}
  push(v: number) {
    this.vals.shift();
    this.vals.push(Math.max(0, Math.min(this.max, v)));
  }
  frame() {
    let pts = '';
    for (let i = 0; i < SAMPLES; i++) {
      this.render[i] += (this.vals[i] - this.render[i]) * 0.2; // ease toward sample
      const x = (i / (SAMPLES - 1)) * 100;
      const y = 39 - (this.render[i] / this.max) * 37; // 0→bottom(39), max→top(2)
      pts += `${x.toFixed(1)},${y.toFixed(2)} `;
    }
    pts = pts.trim();
    this.line.setAttribute('points', pts);
    this.area.setAttribute('points', `0,40 ${pts} 100,40`);
  }
}

const esc = (s: string) =>
  (s || '').replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

const fmtCpu = (v: number | string) => (typeof v === 'number' ? `${v.toFixed(1)}%` : v);
const fmtRam = (v: number | string) => (typeof v === 'number' ? `${v.toFixed(1)} MB` : v);

const endBtn = (pid: number, name: string) =>
  `<button data-kill="${pid}" data-name="${esc(name)}" style="background:var(--red)22;color:var(--red);border:0.5px solid var(--red)44;border-radius:4px;padding:2px 8px;font-size:11px;cursor:pointer">End</button>`;

// Colour a value by load: hot = red accent, warm = orange, else default text.
const heat = (v: number, warm: number, hot: number) =>
  v >= hot ? 'var(--accent)' : v >= warm ? 'var(--orange)' : 'var(--text)';

function statCard(id: string, label: string, unit: string): string {
  return `
    <div class="sm-stat">
      <div class="sm-stat-k">${label}</div>
      <div class="sm-stat-v"><span id="${id}-v">—</span><span class="sm-stat-u">${unit}</span></div>
      <svg class="sm-spark" viewBox="0 0 100 40" preserveAspectRatio="none">
        <polygon id="${id}-a" points=""></polygon>
        <polyline id="${id}-l" points=""></polyline>
      </svg>
    </div>`;
}

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">System Monitor</div>
    <div class="page-sub">Real-time telemetry &amp; task manager</div>
  </div>

  <div class="sm-specs" id="sm-specs">
    <div class="sm-spec"><div class="sm-spec-k">Processor</div><div class="sm-spec-v" id="sm-cpu-name">Detecting…</div></div>
    <div class="sm-spec-sep"></div>
    <div class="sm-spec"><div class="sm-spec-k">Graphics</div><div class="sm-spec-v" id="sm-gpu-name">Detecting…</div></div>
    <div class="sm-spec-sep"></div>
    <div class="sm-spec"><div class="sm-spec-k">Memory</div><div class="sm-spec-v" id="sm-ram-name">—</div></div>
    <div class="sm-spec-sep"></div>
    <div class="sm-spec"><div class="sm-spec-k">Disk C:</div><div class="sm-spec-v" id="sm-disk">—</div></div>
    <div class="sm-spec-sep"></div>
    <div class="sm-spec"><div class="sm-spec-k">Uptime</div><div class="sm-spec-v" id="sm-uptime">—</div></div>
    <div class="sm-spec-sep"></div>
    <div class="sm-spec"><div class="sm-spec-k">OS</div><div class="sm-spec-v" id="sm-os">—</div></div>
  </div>

  <div class="sm-grid">
    ${statCard('sm-cpu', 'CPU Load', '%')}
    ${statCard('sm-ram', 'Memory', '%')}
    ${statCard('sm-gpu', 'GPU Load', '%')}
    ${statCard('sm-gtemp', 'GPU Temp', '°C')}
  </div>

  <div class="card">
    <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:12px">
      <div class="card-title" style="margin:0">Task Manager — Top Processes</div>
      <div style="display:flex;gap:8px">
        <input id="proc-filter" placeholder="Filter…" style="background:var(--bg3);border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:5px 10px;color:var(--text);font-size:12px;outline:none;width:140px" />
        <button class="btn btn-ghost" id="proc-refresh">↻ Refresh</button>
        <button class="btn btn-ghost" id="proc-pause">⏸ Pause</button>
      </div>
    </div>
    <table style="width:100%;border-collapse:collapse;font-size:12px">
      <thead>
        <tr style="text-align:left;color:var(--text3);font-size:11px;border-bottom:0.5px solid var(--border)">
          <th style="padding:6px 4px;cursor:pointer" data-sort="name">Name</th>
          <th style="padding:6px 4px;cursor:pointer" data-sort="pid">PID</th>
          <th style="padding:6px 4px;cursor:pointer" data-sort="cpu">CPU</th>
          <th style="padding:6px 4px;cursor:pointer" data-sort="ram">RAM</th>
          <th style="padding:6px 4px">Status</th>
          <th style="padding:6px 4px"></th>
        </tr>
      </thead>
      <tbody id="proc-tbody"></tbody>
    </table>
  </div>
`;

export function create(): PanelComponent {
  let procData: ProcRow[] = [];
  let paused = false;
  let unsub: (() => void) | null = null;
  let refreshTimer: number | undefined;
  let uptimeTimer: number | undefined;
  let rafId = 0;
  let uptimeBase = 0;
  let uptimeStart = Date.now();
  const sparks: Spark[] = [];

  // ── Process tree (unchanged grouping logic from the backend) ──────────────
  function rows(data: ProcRow[]): string {
    return data.map((p, idx) => {
      const kids = p.children || [];
      const toggle = kids.length
        ? `<span class="proc-toggle" data-toggle="${idx}" style="cursor:pointer;margin-right:4px">▶</span>`
        : `<span style="display:inline-block;width:14px"></span>`;
      const count = p.count > 1 ? ` <span style="color:var(--text3);font-weight:400">(${p.count})</span>` : '';
      const parent = `
        <tr style="border-bottom:0.5px solid var(--border)">
          <td style="padding:6px 4px;font-weight:500">${toggle}${esc(p.name)}${count}</td>
          <td style="padding:6px 4px;color:var(--text3)">${p.pid}</td>
          <td style="padding:6px 4px">${fmtCpu(p.cpu)}</td>
          <td style="padding:6px 4px">${fmtRam(p.ram)}</td>
          <td style="padding:6px 4px"><span class="sec-badge badge-ok" style="font-size:10px">${p.status}</span></td>
          <td style="padding:6px 4px;text-align:right">${endBtn(p.pid, p.name)}</td>
        </tr>`;
      const children = kids
        .map(
          (c) => `
        <tr class="proc-child proc-child-${idx}" style="display:none;border-bottom:0.5px solid var(--border);background:var(--bg3)">
          <td style="padding:6px 4px;padding-left:24px">├─ ${esc(c.name)}</td>
          <td style="padding:6px 4px;color:var(--text3)">${c.pid}</td>
          <td style="padding:6px 4px">${fmtCpu(c.cpu)}</td>
          <td style="padding:6px 4px">${fmtRam(c.ram)}</td>
          <td style="padding:6px 4px"><span class="sec-badge badge-ok" style="font-size:10px">${c.status}</span></td>
          <td style="padding:6px 4px;text-align:right">${endBtn(c.pid, c.name)}</td>
        </tr>`,
        )
        .join('');
      return parent + children;
    }).join('');
  }

  function render(data: ProcRow[]) {
    const tb = document.getElementById('proc-tbody');
    if (tb) tb.innerHTML = rows(data);
  }

  async function load() {
    procData = (await invoke<ProcRow[]>('get_processes')) || [];
    render(procData);
  }

  function toggleChildren(idx: string, toggleEl: HTMLElement) {
    const kids = document.querySelectorAll<HTMLElement>(`.proc-child-${idx}`);
    const hidden = kids[0]?.style.display === 'none';
    kids.forEach((c) => {
      if (hidden) {
        c.style.display = '';
        c.classList.remove('proc-reveal');
        void c.offsetWidth;
        c.classList.add('proc-reveal');
      } else {
        c.style.display = 'none';
      }
    });
    toggleEl.classList.toggle('open', hidden);
  }

  function killProcess(pid: number, name: string) {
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
  }

  // ── Live metrics → sparklines + headline numbers ──────────────────────────
  function setVal(id: string, text: string, color?: string) {
    const el = document.getElementById(id);
    if (!el) return;
    el.textContent = text;
    if (color) (el.parentElement as HTMLElement).style.color = color;
  }

  function renderMetrics(mtr: MetricsPayload) {
    const cpu = Number(mtr.cpu) || 0;
    const ram = Number(mtr.ram) || 0;
    const gpu = Number(mtr.gpu_usage) || 0;
    const temp = Number(mtr.gpu_temp) || 0;
    sparks[0]?.push(cpu); sparks[1]?.push(ram); sparks[2]?.push(gpu); sparks[3]?.push(temp);
    setVal('sm-cpu-v', String(Math.round(cpu)), heat(cpu, 60, 85));
    setVal('sm-ram-v', String(Math.round(ram)), heat(ram, 70, 88));
    setVal('sm-gpu-v', String(Math.round(gpu)), heat(gpu, 60, 90));
    setVal('sm-gtemp-v', String(Math.round(temp)), heat(temp, 70, 83));

    const disk = document.getElementById('sm-disk');
    if (disk) disk.textContent = `${Math.round(Number(mtr.disk) || 0)}%`;
    if (mtr.uptime) {
      const p = String(mtr.uptime).split(':').map((x) => parseInt(x));
      uptimeBase = (p[0] || 0) * 3600 + (p[1] || 0) * 60 + (p[2] || 0);
      uptimeStart = Date.now();
      updateUptime();
    }
    // Titlebar readout in the persistent shell.
    const disp = document.getElementById('cpu-display');
    if (disp) disp.textContent = `CPU ${Math.round(cpu)}% · RAM ${Math.round(ram)}%`;
  }

  function updateUptime() {
    const total = uptimeBase + Math.floor((Date.now() - uptimeStart) / 1000);
    const h = Math.floor(total / 3600), m = Math.floor((total % 3600) / 60), s = total % 60;
    const pad = (n: number) => String(n).padStart(2, '0');
    const el = document.getElementById('sm-uptime');
    if (el) el.textContent = `${pad(h)}:${pad(m)}:${pad(s)}`;
  }

  async function applyHardware() {
    const hw = await invoke<HardwareInfo>('get_hardware_info');
    if (!hw) return;
    const set = (id: string, v: string) => { const el = document.getElementById(id); if (el) el.textContent = v; };
    set('sm-cpu-name', hw.cores ? `${hw.cpu} · ${hw.cores}C` : hw.cpu);
    set('sm-gpu-name', hw.gpu_vram ? `${hw.gpu} · ${hw.gpu_vram}GB` : hw.gpu);
    set('sm-ram-name', hw.ram);
    set('sm-os', hw.os);
  }

  function frame() {
    for (const s of sparks) s.frame();
    rafId = requestAnimationFrame(frame);
  }

  return {
    async init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;

      // Wire one Spark per stat card (CPU/RAM/GPU on 0–100, temp on 0–110°C).
      const mk = (id: string, max = 100) =>
        new Spark(
          vp.querySelector(`#${id}-l`) as unknown as SVGPolylineElement,
          vp.querySelector(`#${id}-a`) as unknown as SVGPolygonElement,
          max,
        );
      sparks.push(mk('sm-cpu'), mk('sm-ram'), mk('sm-gpu'), mk('sm-gtemp', 110));

      (vp.querySelector('#proc-filter') as HTMLInputElement | null)?.addEventListener('input', (e) => {
        const v = (e.target as HTMLInputElement).value.toLowerCase();
        render(procData.filter((p) => p.name.toLowerCase().includes(v)));
      });
      vp.querySelector('#proc-refresh')?.addEventListener('click', () => void load());
      const pauseBtn = vp.querySelector('#proc-pause') as HTMLButtonElement | null;
      pauseBtn?.addEventListener('click', () => {
        paused = !paused;
        pauseBtn.textContent = paused ? '▶ Resume' : '⏸ Pause';
      });
      vp.querySelectorAll<HTMLElement>('th[data-sort]').forEach((th) =>
        th.addEventListener('click', () => {
          const by = th.dataset.sort!;
          procData.sort((a, b) =>
            by === 'name' ? a.name.localeCompare(b.name) : by === 'pid' ? a.pid - b.pid : by === 'ram' ? b.ram - a.ram : b.cpu - a.cpu,
          );
          render(procData);
        }),
      );
      vp.querySelector('#proc-tbody')?.addEventListener('click', (e) => {
        const target = e.target as HTMLElement;
        const tog = target.closest<HTMLElement>('.proc-toggle');
        if (tog) { toggleChildren(tog.dataset.toggle!, tog); return; }
        const kill = target.closest<HTMLElement>('[data-kill]');
        if (kill) killProcess(Number(kill.dataset.kill), kill.dataset.name || '');
      });

      void applyHardware();
      await load();
      unsub = onMetrics(renderMetrics); // fires immediately with the cached frame
      uptimeTimer = window.setInterval(updateUptime, 1000);
      refreshTimer = window.setInterval(() => { if (!paused) void load(); }, 5000);
      rafId = requestAnimationFrame(frame);
    },
    dispose() {
      unsub?.();
      unsub = null;
      clearInterval(refreshTimer);
      clearInterval(uptimeTimer);
      cancelAnimationFrame(rafId);
    },
  };
}
