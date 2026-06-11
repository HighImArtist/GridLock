// EXE Interceptor: arms/disarms the in-process Rust watcher (notify +
// WinVerifyTrust + deny-write TOCTOU lock on Downloads/Desktop) and offers a
// manual deep scan (SHA256 + Authenticode + entropy + VirusTotal via the blind
// Rust proxy). Intercept verdicts arrive as `security_event` pushes — main.ts
// feeds them into the shared audit bus, which also drives the log card here.
import type { PanelComponent, FileScan, InterceptorState } from '../types';
import { invoke, pickFile } from '../ipc';
import { addAudit, onAudit, type AuditEntry } from '../ui/audit';

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">EXE Interceptor</div>
    <div class="page-sub">Real-time guard for new executables and installers</div>
  </div>

  <div class="grid2">
    <div class="card">
      <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
        <div class="card-title" style="margin:0">Real-Time Interceptor</div>
        <span class="sec-badge badge-neutral" id="exe-status">—</span>
      </div>
      <div style="font-size:12px;color:var(--text2);line-height:1.6">
        Watches <span id="exe-dirs" style="color:var(--text1)">Downloads &amp; Desktop</span> for new
        <b>.exe</b> / <b>.msi</b> files. Each catch is locked against modification
        (deny-write handle), its Authenticode signature is validated natively via
        <b>WinVerifyTrust</b>, then hashed and checked against VirusTotal.
        Verdicts stream to the Dashboard and the Security audit log instantly.
      </div>
      <div class="btn-row" style="margin-top:14px">
        <button class="btn btn-success" id="exe-toggle" disabled>…</button>
      </div>
    </div>

    <div class="card">
      <div class="card-title">Manual File Scan</div>
      <div style="font-size:12px;color:var(--text2);line-height:1.6">
        Deep-scan any file on demand: SHA256, digital signature &amp; publisher,
        entropy (packing indicator), PE header, and VirusTotal reputation.
      </div>
      <div class="btn-row" style="margin-top:14px">
        <button class="btn btn-ghost" id="exe-browse">📂 Browse &amp; Scan…</button>
        <span style="font-size:12px;color:var(--text3);align-self:center" id="exe-scan-status"></span>
      </div>
      <div id="exe-result" style="margin-top:12px"></div>
    </div>
  </div>

  <div class="card" style="margin-top:16px">
    <div class="card-title">Interceptor Events</div>
    <div id="exe-events"></div>
  </div>
`;

const esc = (s: string) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

const RISK = {
  LOW: { color: 'var(--green)', badge: 'badge-ok' },
  MEDIUM: { color: 'var(--orange)', badge: 'badge-warn' },
  HIGH: { color: 'var(--red)', badge: 'badge-danger' },
} as const;

function renderScan(r: FileScan): string {
  if (!r.ok) {
    return `<div style="font-size:12px;color:var(--red)">Scan failed: ${esc(r.error ?? 'unknown error')}</div>`;
  }
  const label = r.risk_label ?? 'LOW';
  const v = RISK[label] ?? RISK.LOW;
  const name = (r.path ?? '').split('\\').pop() ?? r.path ?? '';
  const sizeMb = r.size != null ? `${(r.size / 1048576).toFixed(2)} MB` : '—';
  const vt =
    r.vt_status === 'found'
      ? `${r.vt_malicious}/${r.vt_total} engines flagged`
      : r.vt_status === 'unknown'
        ? 'hash unseen'
        : r.vt_status === 'rate_limited'
          ? 'rate-limited (4/min)'
          : 'unavailable';
  return `
    <div class="flex-between">
      <div style="font-size:13px;color:var(--text1);font-weight:600;word-break:break-all">${esc(name)}</div>
      <span class="sec-badge ${v.badge}">RISK ${esc(label)} · ${r.risk ?? 0}</span>
    </div>
    <div style="font-size:11px;color:var(--text3);margin-top:6px;word-break:break-all">
      ${sizeMb} · entropy ${r.entropy ?? '—'} · ${r.signed ? `signed: ${esc(r.signer ?? '')}` : 'unsigned'} · VT: ${esc(vt)}<br>
      sha256 ${esc(r.sha256 ?? '—')}
    </div>
    <div style="margin-top:8px">
      ${(r.findings ?? []).map((f) => `<div style="font-size:12px;color:var(--text2);padding:2px 0">• ${esc(f)}</div>`).join('')}
    </div>`;
}

export function create(): PanelComponent {
  let unsubAudit: (() => void) | null = null;
  let running = false;
  let busy = false;

  const el = (id: string) => document.getElementById(id);

  function paintStatus() {
    const badge = el('exe-status');
    const btn = el('exe-toggle') as HTMLButtonElement | null;
    if (badge) {
      badge.textContent = running ? 'ARMED' : 'OFF';
      badge.className = `sec-badge ${running ? 'badge-ok' : 'badge-neutral'}`;
    }
    if (btn) {
      btn.disabled = busy;
      btn.textContent = running ? '⏸ Disarm Interceptor' : '🛡 Arm Interceptor';
      btn.className = `btn ${running ? 'btn-danger' : 'btn-success'}`;
    }
  }

  async function refreshStatus() {
    const s = await invoke<InterceptorState>('interceptor_status');
    running = s?.running ?? false;
    const dirs = el('exe-dirs');
    if (dirs && s?.dirs?.length) dirs.textContent = s.dirs.join(' · ');
    paintStatus();
  }

  async function toggle() {
    busy = true;
    paintStatus();
    const r = await invoke<InterceptorState>(running ? 'stop_interceptor' : 'start_interceptor');
    busy = false;
    if (r?.ok) {
      running = r.running;
    } else if (r?.error) {
      addAudit('INTERCEPTOR ERROR', r.error, 'warn');
    }
    paintStatus();
  }

  async function browseScan() {
    const path = await pickFile([
      { name: 'Executables & Installers', extensions: ['exe', 'msi', 'dll', 'bat', 'ps1'] },
      { name: 'All Files', extensions: ['*'] },
    ]);
    if (!path) return;
    const status = el('exe-scan-status');
    const result = el('exe-result');
    if (status) status.textContent = 'Scanning… (signature + VirusTotal, a few seconds)';
    if (result) result.innerHTML = '';
    const r = await invoke<FileScan>('scan_file', { path });
    if (status) status.textContent = '';
    if (!r) return;
    if (result) result.innerHTML = renderScan(r);
    const name = path.split('\\').pop() ?? path;
    if (r.ok) {
      const lvl = r.risk_label === 'HIGH' ? 'danger' : r.risk_label === 'MEDIUM' ? 'warn' : 'ok';
      addAudit('FILE SCAN', `${name} — risk ${r.risk_label} (${r.risk})`, lvl);
    }
  }

  // Interceptor-relevant slice of the shared audit bus.
  function renderEvents(entries: readonly AuditEntry[]) {
    const host = el('exe-events');
    if (!host) return;
    const rows = entries.filter((e) => /INTERCEPT|FILE SCAN/i.test(e.action)).slice(0, 30);
    if (!rows.length) {
      host.innerHTML = `<div style="font-size:12px;color:var(--text3);padding:8px 0">No intercepts yet — arm the interceptor, then download or drop an .exe/.msi into Downloads or Desktop.</div>`;
      return;
    }
    host.innerHTML = rows
      .map(
        (e) => `
      <div class="audit-row audit-${e.level}">
        <span class="audit-ts">${e.ts}</span>
        <span class="audit-action">${esc(e.action)}</span>
        <span class="audit-detail">${esc(e.detail)}</span>
      </div>`,
      )
      .join('');
  }

  return {
    async init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;
      el('exe-toggle')?.addEventListener('click', () => void toggle());
      el('exe-browse')?.addEventListener('click', () => void browseScan());
      unsubAudit = onAudit(renderEvents);
      await refreshStatus();
    },
    dispose() {
      unsubAudit?.();
      unsubAudit = null;
    },
  };
}
