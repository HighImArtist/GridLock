// EXE Interceptor: arms/disarms the in-process Rust watcher (notify +
// WinVerifyTrust + deny-write TOCTOU lock on Downloads/Desktop) and offers a
// manual deep scan (SHA256 + Authenticode + entropy + VirusTotal via the blind
// Rust proxy). Intercept verdicts arrive as `security_event` pushes — main.ts
// feeds them into the shared audit bus, which also drives the log card here.
// Phase 5 additions: the URL scanner (moved from Security Center) and the
// PowerShell Policy Guard (WDAC signed-only execution, audit-first).
import type { PanelComponent, FileScan, InterceptorState, UrlScan, PolicyGuardStatus } from '../types';
import { invoke, pickFile } from '../ipc';
import { addAudit, onAudit, type AuditEntry } from '../ui/audit';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';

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
    <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
      <div class="card-title" style="margin:0">PowerShell Policy Guard</div>
      <span class="sec-badge badge-neutral" id="pg-status">…</span>
    </div>
    <div style="font-size:12px;color:var(--text2);line-height:1.6">
      System-wide <b>signed-code-only</b> execution via Windows App Control (WDAC).
      SRP is deprecated since Windows 11 22H2, so GridLock deploys Microsoft's
      <i>Signed &amp; Reputable</i> code-integrity policy instead: Windows,
      Microsoft-signed and reputably-signed apps run; everything else is flagged.
      <b>Audit mode</b> only logs violations (CodeIntegrity event log) and blocks
      nothing — start there. <b>Enforce</b> actually blocks unsigned executables
      and can break legitimate unsigned apps. Rollback is one click (CiTool
      policy removal, no reboot) and the policy is unsigned, so an administrator
      can always delete it from CiPolicies\\Active even without GridLock.
    </div>
    <div class="btn-row" style="margin-top:14px">
      <button class="btn btn-ghost" id="pg-audit" disabled>👁 Arm (Audit)</button>
      <button class="btn btn-danger" id="pg-enforce" disabled>⛔ Enforce</button>
      <button class="btn btn-ghost" id="pg-disarm" disabled>↩ Disarm</button>
      <span style="font-size:12px;color:var(--text3);align-self:center" id="pg-msg"></span>
    </div>
  </div>

  <div class="card" style="margin-top:16px">
    <div class="card-title">🌐 URL / Website Scanner</div>
    <div style="font-size:12px;color:var(--text2);margin-bottom:10px">Checks a URL against VirusTotal — powered by GridLock, free, no API key required.</div>
    <div style="display:flex;gap:8px">
      <input id="url-input" type="text" placeholder="https://example.com" style="flex:1;background:var(--bg3);border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:8px 12px;color:var(--text);font-family:var(--mono);font-size:12px;outline:none" />
      <button class="btn btn-primary" id="url-scan-btn">Scan URL</button>
    </div>
    <div id="url-result" style="margin-top:12px;display:none"></div>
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

  // ── PowerShell Policy Guard (WDAC) ─────────────────────────
  let pgBusy = false;
  let pgMode: PolicyGuardStatus['mode'] = 'none';

  function paintPg() {
    const b = el('pg-status');
    if (b) {
      b.textContent = pgMode === 'enforce' ? 'ENFORCING' : pgMode === 'audit' ? 'AUDIT' : 'OFF';
      b.className = `sec-badge ${pgMode === 'enforce' ? 'badge-danger' : pgMode === 'audit' ? 'badge-warn' : 'badge-neutral'}`;
    }
    const deployed = pgMode === 'audit' || pgMode === 'enforce';
    const set = (id: string, disabled: boolean) => {
      const btn = el(id) as HTMLButtonElement | null;
      if (btn) btn.disabled = pgBusy || disabled;
    };
    set('pg-audit', pgMode === 'audit');
    set('pg-enforce', pgMode === 'enforce');
    set('pg-disarm', !deployed);
  }

  async function refreshPg() {
    const s = await invoke<PolicyGuardStatus>('policy_guard_status');
    pgMode = s?.deployed ? (s.mode ?? 'audit') : 'none';
    paintPg();
  }

  async function pgApply(action: 'audit' | 'enforce' | 'disarm') {
    if (pgBusy) return;
    pgBusy = true;
    paintPg();
    const msg = el('pg-msg');
    if (msg) msg.textContent = 'Working… (builds & deploys a code-integrity policy)';
    const res =
      action === 'disarm'
        ? await invoke<PolicyGuardStatus>('policy_guard_disarm')
        : await invoke<PolicyGuardStatus>('policy_guard_arm', { enforce: action === 'enforce' });
    pgBusy = false;
    if (msg) msg.textContent = '';
    if (res?.ok) {
      pgMode = res.deployed ? (res.mode ?? 'audit') : 'none';
      const note = res.msg ?? 'Policy Guard updated';
      showNotif(note, res.mode === 'enforce' ? '⛔' : '✓');
      addAudit('POLICY GUARD', note, res.mode === 'enforce' ? 'warn' : 'ok');
      if (res.reboot_pending) showNotif('Reboot required for the policy to take effect on this build', '⚠');
    } else if (res?.error) {
      showNotif(res.error, '✕');
      addAudit('POLICY GUARD', res.error, 'warn');
    }
    paintPg();
  }

  function pgEnforceConfirmed() {
    showConfirm(
      'Enforce signed-only execution?',
      'This blocks EVERY unsigned or non-reputably-signed executable system-wide — including legitimate tools, game mods and portable apps without signatures. Run AUDIT mode first and check the CodeIntegrity event log for would-be blocks. Rollback: the Disarm button removes the policy instantly (no reboot).',
      () => void pgApply('enforce'),
    );
  }

  // ── URL scanner (moved from Security Center) ───────────────
  async function scanURL() {
    const url = (el('url-input') as HTMLInputElement | null)?.value?.trim();
    const resultEl = el('url-result');
    if (!resultEl) return;
    if (!url) { showNotif('Enter a URL', '⚠'); return; }

    resultEl.style.display = 'block';
    resultEl.innerHTML = '<div style="color:var(--text2);font-size:12px">Scanning via GridLock…</div>';

    const res = await invoke<UrlScan>('scan_url', { url });
    if (!res) { resultEl.innerHTML = '<div style="color:var(--text2);font-size:12px">Scanner available in the desktop app.</div>'; return; }

    if (res.ok === false || res.status !== 'completed') {
      const note = res.error || (res.status === 'queued' ? 'Queued at VirusTotal — re-scan in a moment.' : 'Scan unavailable.');
      resultEl.innerHTML = `<div style="color:var(--orange);font-size:12px">${esc(note)}</div>`;
      addAudit('URL SCAN', `${url.substring(0, 40)} — ${res.status}`, 'warn');
      return;
    }

    const verdict = res.verdict ?? 'CLEAN';
    const c = verdict === 'MALICIOUS' ? 'var(--red)' : verdict === 'SUSPICIOUS' ? 'var(--orange)' : 'var(--green)';
    resultEl.innerHTML = `
      <div style="border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:14px">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
          <div style="word-break:break-all;font-size:12px">${esc(url)}</div>
          <div class="sec-badge" style="background:${c}22;color:${c};border:0.5px solid ${c}66">${verdict}</div>
        </div>
        <div style="font-family:var(--mono);font-size:11px;color:var(--text2);line-height:1.8">
          <div style="color:var(--red)">Malicious: ${res.malicious ?? 0}</div>
          <div style="color:var(--orange)">Suspicious: ${res.suspicious ?? 0}</div>
          <div style="color:var(--green)">Harmless: ${res.harmless ?? 0}</div>
        </div>
      </div>`;
    addAudit('URL SCAN', `${url.substring(0, 40)} — ${verdict}`, verdict === 'MALICIOUS' ? 'danger' : 'ok');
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
      el('pg-audit')?.addEventListener('click', () => void pgApply('audit'));
      el('pg-enforce')?.addEventListener('click', () => pgEnforceConfirmed());
      el('pg-disarm')?.addEventListener('click', () => void pgApply('disarm'));
      el('url-scan-btn')?.addEventListener('click', () => void scanURL());
      el('url-input')?.addEventListener('keydown', (e) => {
        if ((e as KeyboardEvent).key === 'Enter') void scanURL();
      });
      unsubAudit = onAudit(renderEvents);
      await Promise.all([refreshStatus(), refreshPg()]);
    },
    dispose() {
      unsubAudit?.();
      unsubAudit = null;
    },
  };
}
