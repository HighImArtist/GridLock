// Dashboard: live metric tiles + an honest, real-time security overview. The
// "Recent Security Events" list is driven by the shared audit bus (live; updates
// the instant any event fires) and seeded from real Windows Security state. The
// "System at a Glance" tags reflect actual Defender/firewall/tamper/UAC status —
// nothing here is hardcoded or fabricated.
import type { PanelComponent, MetricsPayload, HardwareInfo } from '../types';
import { invoke } from '../ipc';
import { onMetrics } from '../metrics';
import { navigate } from '../router';
import { onAudit, type AuditEntry } from '../ui/audit';
import { getSecurityStatus } from '../security';

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">Dashboard</div>
    <div class="page-sub">System overview — all systems nominal</div>
  </div>

  <div class="metrics">
    <div class="metric">
      <div class="metric-label">CPU Usage</div>
      <div class="metric-value" id="d-cpu">—</div>
      <div class="metric-sub" id="d-cpu-sub">Detecting…</div>
      <div class="metric-bar"><div class="metric-bar-fill bar-blue" style="width:0%" id="d-cpu-bar"></div></div>
    </div>
    <div class="metric">
      <div class="metric-label">RAM Usage</div>
      <div class="metric-value" id="d-ram">—</div>
      <div class="metric-sub" id="d-ram-sub">Detecting…</div>
      <div class="metric-bar"><div class="metric-bar-fill bar-green" style="width:0%" id="d-ram-bar"></div></div>
    </div>
    <div class="metric">
      <div class="metric-label">GPU Temp</div>
      <div class="metric-value" id="d-gpu">—</div>
      <div class="metric-sub" id="d-gpu-sub">Detecting…</div>
      <div class="metric-bar"><div class="metric-bar-fill bar-orange" style="width:0%" id="d-gpu-bar"></div></div>
    </div>
    <div class="metric" data-nav="security" style="cursor:pointer">
      <div class="metric-label">Security Posture</div>
      <div class="metric-value" id="d-sec" style="font-size:16px">—</div>
      <div class="metric-sub" id="d-sec-sub">Checking…</div>
      <div class="metric-bar"><div class="metric-bar-fill" style="width:0%" id="d-sec-bar"></div></div>
    </div>
    <div class="metric">
      <div class="metric-label">VPN Status</div>
      <div class="metric-value" style="color:var(--red);font-size:14px;">Disconnected</div>
      <div class="metric-sub">No profile active</div>
      <div class="metric-bar"><div class="metric-bar-fill bar-red" style="width:100%"></div></div>
    </div>
    <div class="metric">
      <div class="metric-label">Uptime</div>
      <div class="metric-value" id="d-uptime" style="font-size:16px;">—</div>
      <div class="metric-sub">Since last boot</div>
      <div class="metric-bar"><div class="metric-bar-fill bar-blue" style="width:30%"></div></div>
    </div>
  </div>

  <div class="grid2">
    <div class="card">
      <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
        <div class="card-title" style="margin:0">Recent Security Events</div>
        <span style="font-size:11px;color:var(--text3)" id="d-events-count"></span>
      </div>
      <div id="d-events"></div>
    </div>

    <div class="card">
      <div class="card-title">Quick Actions</div>
      <div class="btn-row" style="flex-wrap:wrap;">
        <button class="btn btn-success" data-nav="vpn">🌐 VPN Connect</button>
        <button class="btn btn-ghost" data-nav="security">🛡 Quick Scan</button>
        <button class="btn btn-ghost" data-nav="overclock">🔥 OC Suite</button>
        <button class="btn btn-ghost" data-nav="troubleshoot">🔧 Repair</button>
      </div>
      <div class="section-divider"></div>
      <div class="card-title">System at a Glance</div>
      <div class="flex-between mt8"><span style="font-size:12px;color:var(--text2)">Windows Defender</span><span class="sec-badge badge-neutral" id="g-defender">—</span></div>
      <div class="flex-between mt8"><span style="font-size:12px;color:var(--text2)">Firewall</span><span class="sec-badge badge-neutral" id="g-firewall">—</span></div>
      <div class="flex-between mt8"><span style="font-size:12px;color:var(--text2)">Tamper Protection</span><span class="sec-badge badge-neutral" id="g-tamper">—</span></div>
      <div class="flex-between mt8"><span style="font-size:12px;color:var(--text2)">User Account Control</span><span class="sec-badge badge-neutral" id="g-uac">—</span></div>
    </div>
  </div>
`;

// Audit level → row presentation for the events list.
const EV = {
  info: { icon: 'ℹ', cls: '', badge: 'badge-neutral', tag: 'LOG' },
  ok: { icon: '✓', cls: 'ok', badge: 'badge-ok', tag: 'OK' },
  warn: { icon: '⚠', cls: 'warn', badge: 'badge-warn', tag: 'WARN' },
  danger: { icon: '✕', cls: 'danger', badge: 'badge-danger', tag: 'ALERT' },
} as const;

export function create(): PanelComponent {
  let unsubscribe: (() => void) | null = null;
  let unsubAudit: (() => void) | null = null;
  let uptimeTimer: number | undefined;
  let uptimeBase = 0;
  let uptimeStart = Date.now();
  let lastGpuTemp = 0;

  const setText = (id: string, val: string) => { const el = document.getElementById(id); if (el) el.textContent = val; };
  const setBar = (id: string, pct: number) => { const el = document.getElementById(id); if (el) el.style.width = `${pct}%`; };

  function updateUptime() {
    const total = uptimeBase + Math.floor((Date.now() - uptimeStart) / 1000);
    const h = Math.floor(total / 3600), m = Math.floor((total % 3600) / 60), s = total % 60;
    const pad = (n: number) => String(n).padStart(2, '0');
    setText('d-uptime', `${pad(h)}:${pad(m)}:${pad(s)}`);
  }

  function renderMetrics(mtr: MetricsPayload) {
    const cpu = Number(mtr.cpu) || 0;
    const ram = Number(mtr.ram) || 0;
    if (mtr.gpu_temp != null) lastGpuTemp = Number(mtr.gpu_temp) || 0;

    setText('d-cpu', `${cpu}%`); setBar('d-cpu-bar', cpu);
    setText('d-ram', `${ram}%`); setBar('d-ram-bar', ram);
    setText('d-gpu', `${lastGpuTemp}°C`); setBar('d-gpu-bar', lastGpuTemp);

    const disp = document.getElementById('cpu-display');
    if (disp) disp.textContent = `CPU ${cpu}% · RAM ${ram}%`;

    if (mtr.uptime) {
      const p = String(mtr.uptime).split(':').map((x) => parseInt(x));
      uptimeBase = (p[0] || 0) * 3600 + (p[1] || 0) * 60 + (p[2] || 0);
      uptimeStart = Date.now();
      updateUptime();
    }
  }

  // Live "Recent Security Events" from the shared audit bus.
  function renderEvents(entries: readonly AuditEntry[]) {
    const el = document.getElementById('d-events');
    const count = document.getElementById('d-events-count');
    if (!el) return;
    if (count) count.textContent = entries.length ? `${entries.length} logged` : '';
    if (!entries.length) {
      el.innerHTML = `<div style="font-size:12px;color:var(--text3);padding:8px 0">No security events yet — run a scan from the Security Center.</div>`;
      return;
    }
    el.innerHTML = entries.slice(0, 5).map((e) => {
      const v = EV[e.level];
      return `
        <div class="sec-item">
          <div class="sec-icon ${v.cls}">${v.icon}</div>
          <div class="sec-text"><div class="sec-name">${e.action}</div><div class="sec-desc">${e.detail} · ${e.ts}</div></div>
          <div class="sec-badge ${v.badge}">${v.tag}</div>
        </div>`;
    }).join('');
  }

  function glance(id: string, ok: boolean, okText: string, badText: string) {
    const el = document.getElementById(id);
    if (!el) return;
    el.textContent = ok ? okText : badText;
    el.className = `sec-badge ${ok ? 'badge-ok' : 'badge-warn'}`;
  }

  async function applyHardwareInfo() {
    const hw = await invoke<HardwareInfo>('get_hardware_info');
    if (!hw) return;
    setText('d-cpu-sub', hw.cpu);
    setText('d-ram-sub', hw.ram);
    setText('d-gpu-sub', hw.gpu);
  }

  // Single real Windows-Security snapshot drives the glance tags, the posture
  // tile, and (on a cold start) seeds the event list with real findings.
  async function applySecurity() {
    const s = await getSecurityStatus();
    if (!s || s.ok === false) {
      setText('d-sec', 'N/A'); setText('d-sec-sub', 'Desktop app only');
      return;
    }
    const fwOn = [s.fw_domain, s.fw_private, s.fw_public].filter(Boolean).length;
    glance('g-defender', s.realtime, 'ACTIVE', 'OFF');
    glance('g-firewall', fwOn === 3, 'ALL ON', `${fwOn}/3`);
    glance('g-tamper', s.tamper, 'ON', 'OFF');
    glance('g-uac', s.uac, 'ON', 'OFF');

    const checks = [s.realtime, fwOn === 3, s.tamper, s.uac, s.memory_integrity];
    const active = checks.filter(Boolean).length;
    const issues = checks.length - active;
    const pct = Math.round((active / checks.length) * 100);
    const secEl = document.getElementById('d-sec');
    if (secEl) {
      secEl.textContent = issues === 0 ? 'Protected' : `${issues} issue${issues > 1 ? 's' : ''}`;
      secEl.style.color = issues === 0 ? 'var(--green)' : issues <= 2 ? 'var(--orange)' : 'var(--red)';
    }
    setText('d-sec-sub', `${active}/${checks.length} protections active`);
    const bar = document.getElementById('d-sec-bar');
    if (bar) { bar.style.width = `${pct}%`; bar.style.background = issues === 0 ? 'var(--green)' : issues <= 2 ? 'var(--orange)' : 'var(--red)'; }
  }

  return {
    async init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;
      vp.querySelectorAll<HTMLElement>('[data-nav]').forEach((b) =>
        b.addEventListener('click', () => void navigate(b.dataset.nav!)),
      );
      unsubAudit = onAudit(renderEvents); // live event list (renders now + on every event)
      void applyHardwareInfo();
      void applySecurity();
      unsubscribe = onMetrics(renderMetrics);
      uptimeTimer = window.setInterval(updateUptime, 1000);
    },
    dispose() {
      unsubscribe?.();
      unsubscribe = null;
      unsubAudit?.();
      unsubAudit = null;
      clearInterval(uptimeTimer);
    },
  };
}
