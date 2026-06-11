// Security Center. Every signal is independently verifiable — no cosmetic badges.
// - Windows Security card mirrors the OS Security app via `get_security_status`.
// - Microsoft Defender card runs real Quick/Full scans via `defender_scan` with a
//   live ETA progress bar (`defender_eta`); the OS Defender UI is never opened.
// - URL scanner routes through the `scan_url` blind proxy — GridLock's own
//   VirusTotal key lives in Rust and is never exposed to the frontend (free for
//   the community). No API key input.
// - GridLock's own modules report honest build state (PLANNED until shipped).
// All scan commands are async on the Rust side, so the window never freezes.
import type { PanelComponent, SecurityScan, DefenderScan, UrlScan } from '../types';
import { invoke } from '../ipc';
import { getSecurityStatus } from '../security';
import { showNotif } from '../ui/notify';
import { addAudit, renderAudit, onAudit } from '../ui/audit';

type BadgeKind = 'ok' | 'warn' | 'danger' | 'neutral';

// mm:ss from a second count.
const fmtDur = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

// One Windows-Security row: icon, name + live detail, status badge.
function secRow(id: string, icon: string, name: string, desc: string): string {
  return `
    <div class="sec-item">
      <div class="sec-icon ok">${icon}</div>
      <div class="sec-text"><div class="sec-name">${name}</div><div class="sec-desc" id="${id}-desc">${desc}</div></div>
      <div class="sec-badge badge-neutral" id="${id}">…</div>
    </div>`;
}

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">Security Center</div>
    <div class="page-sub" id="sec-sub">Live Windows Security posture</div>
  </div>
  <div class="alert alert-warn" id="sec-alert" style="display:none">
    <span class="alert-icon">⚠</span>
    <span id="sec-alert-text"></span>
  </div>

  <div class="card mb8">
    <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
      <div class="card-title" style="margin:0">Windows Security</div>
      <button class="btn btn-ghost" id="sec-refresh" style="font-size:12px">↻ Refresh</button>
    </div>
    ${secRow('ws-realtime', '🛡', 'Real-Time Protection', 'Microsoft Defender real-time scanning')}
    ${secRow('ws-cloud', '☁', 'Cloud & Network Protection', 'Cloud-delivered protection (NIS/MAPS)')}
    ${secRow('ws-tamper', '🔒', 'Tamper Protection', 'Prevents apps from disabling Defender')}
    ${secRow('ws-firewall', '🧱', 'Firewall', 'Domain / Private / Public profiles')}
    ${secRow('ws-memory', '🧬', 'Memory Integrity', 'HVCI core isolation (hypervisor-enforced)')}
    ${secRow('ws-uac', '🔐', 'User Account Control', 'Elevation consent prompts')}
    ${secRow('ws-sig', '📡', 'Definition Freshness', 'Antivirus signature age')}
    ${secRow('ws-scan', '🔍', 'Last Quick Scan', 'Defender quick scan recency')}
    ${secRow('ws-threats', '🦠', 'Active Threats', 'Recent Defender threat detections')}
  </div>

  <div class="card mb8">
    <div class="card-title">Microsoft Defender Scan</div>
    <div style="font-size:12px;color:var(--text2);margin-bottom:12px">Runs a real Defender scan in the background — the Windows Security app is never opened. Quick scans common locations; Full scans every file (can take a while).</div>
    <div class="btn-row">
      <button class="btn btn-primary" id="def-quick">⚡ Quick Scan</button>
      <button class="btn btn-ghost" id="def-full">🔬 Full Scan</button>
    </div>
    <div id="def-progress" style="display:none;margin-top:14px">
      <div style="display:flex;justify-content:space-between;font-size:12px;color:var(--text2);margin-bottom:6px">
        <span id="def-status">Scanning…</span>
        <span id="def-eta" style="font-family:var(--mono)">—:—</span>
      </div>
      <div style="height:8px;background:var(--bg3);border-radius:4px;overflow:hidden">
        <div id="def-bar" style="height:100%;width:0%;background:var(--red);transition:width .25s linear"></div>
      </div>
    </div>
    <div id="def-result" style="margin-top:12px;display:none"></div>
  </div>

  <div class="card mb8">
    <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:12px">
      <div class="card-title" style="margin:0">System Hardening Audit</div>
      <div style="font-family:var(--mono);font-size:22px;font-weight:600" id="sec-score">—</div>
    </div>
    <div class="grid2" style="margin-bottom:12px">
      <div class="sec-item" style="padding:8px 0"><div class="sec-text"><div class="sec-name">Defender Real-Time</div></div><div class="sec-badge badge-neutral" id="sec-defender">—</div></div>
      <div class="sec-item" style="padding:8px 0"><div class="sec-text"><div class="sec-name">Firewall Profiles</div></div><div class="sec-badge badge-neutral" id="sec-firewall">—</div></div>
      <div class="sec-item" style="padding:8px 0"><div class="sec-text"><div class="sec-name">SMBv1 Disabled</div></div><div class="sec-badge badge-neutral" id="sec-smb1">—</div></div>
      <div class="sec-item" style="padding:8px 0"><div class="sec-text"><div class="sec-name">UAC Enabled</div></div><div class="sec-badge badge-neutral" id="sec-uac">—</div></div>
    </div>
    <div class="btn-row">
      <button class="btn btn-primary" id="sec-scan-btn">🛡 Full Security Audit</button>
    </div>
  </div>

  <div class="card mb8">
    <div class="card-title">GridLock Modules</div>
    <div style="font-size:12px;color:var(--text2);margin-bottom:10px">GridLock's own protection features and their real implementation state. Honest status — nothing here reports active until it ships.</div>
    <div class="sec-item">
      <div class="sec-icon warn">🧱</div>
      <div class="sec-text"><div class="sec-name">WFP Kill Switch</div><div class="sec-desc">Kernel WFP filters dropping non-VPN traffic on tunnel loss — Phase 5</div></div>
      <div class="sec-badge badge-neutral">PLANNED</div>
    </div>
    <div class="sec-item">
      <div class="sec-icon warn">🔒</div>
      <div class="sec-text"><div class="sec-name">EXE / MSI Interceptor</div><div class="sec-desc">WinVerifyTrust signature check + TOCTOU lock on new binaries — Phase 3</div></div>
      <div class="sec-badge badge-neutral">PLANNED</div>
    </div>
    <div class="sec-item">
      <div class="sec-icon ok">🔑</div>
      <div class="sec-text"><div class="sec-name">VirusTotal Proxy</div><div class="sec-desc">GridLock's shared VT key stays server-side in Rust — scans are free, no key needed</div></div>
      <div class="sec-badge badge-ok">ACTIVE</div>
    </div>
    <div class="sec-item">
      <div class="sec-icon ok">🔐</div>
      <div class="sec-text"><div class="sec-name">Pinned + SHA256-Verified Updates</div><div class="sec-desc">Update endpoints hardcoded and hash-checked — shipped in the installer pipeline</div></div>
      <div class="sec-badge badge-ok">ACTIVE</div>
    </div>
  </div>

  <div class="card mb8">
    <div class="card-title">🌐 URL / Website Scanner</div>
    <div style="font-size:12px;color:var(--text2);margin-bottom:10px">Checks a URL against VirusTotal — powered by GridLock, free, no API key required.</div>
    <div style="display:flex;gap:8px">
      <input id="url-input" type="text" placeholder="https://example.com" style="flex:1;background:var(--bg3);border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:8px 12px;color:var(--text);font-family:var(--mono);font-size:12px;outline:none" />
      <button class="btn btn-primary" id="url-scan-btn">Scan URL</button>
    </div>
    <div id="url-result" style="margin-top:12px;display:none"></div>
  </div>

  <div class="card">
    <div class="card-title">Audit Log</div>
    <div id="audit-log-list" style="max-height:240px;overflow-y:auto"></div>
  </div>
`;

export function create(): PanelComponent {
  let scanning = false; // guards the Defender scan buttons (one scan at a time)
  let progTimer: number | undefined;
  let unsubAudit: (() => void) | null = null;

  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;

  function badge(id: string, text: string, kind: BadgeKind) {
    const el = $(id);
    if (!el) return;
    el.textContent = text;
    el.className = `sec-badge badge-${kind}`;
  }
  function onOff(id: string, on: boolean, onText = 'ON', offText = 'OFF', offKind: BadgeKind = 'warn') {
    badge(id, on ? onText : offText, on ? 'ok' : offKind);
  }

  async function loadStatus(force = false) {
    const s = await getSecurityStatus(force);
    if (!s || s.ok === false) {
      ['ws-realtime', 'ws-cloud', 'ws-tamper', 'ws-firewall', 'ws-memory', 'ws-uac', 'ws-sig', 'ws-scan', 'ws-threats']
        .forEach((id) => badge(id, 'N/A', 'neutral'));
      const sub = $('sec-sub');
      if (sub) sub.textContent = 'Windows Security unavailable (desktop app only)';
      return;
    }
    onOff('ws-realtime', s.realtime);
    onOff('ws-cloud', s.nis);
    onOff('ws-tamper', s.tamper);
    onOff('ws-uac', s.uac);
    onOff('ws-memory', s.memory_integrity, 'ON', 'OFF', 'warn');

    const fwOn = [s.fw_domain, s.fw_private, s.fw_public].filter(Boolean).length;
    badge('ws-firewall', `${fwOn}/3 ON`, fwOn === 3 ? 'ok' : fwOn === 0 ? 'danger' : 'warn');

    const sigDesc = $('ws-sig-desc');
    if (sigDesc) sigDesc.textContent = `Signatures ${s.sig_version || ''} · ${s.sig_age} day(s) old`;
    badge('ws-sig', `${s.sig_age}d`, s.sig_age <= 2 ? 'ok' : s.sig_age <= 7 ? 'warn' : 'danger');

    const scanDesc = $('ws-scan-desc');
    if (scanDesc) scanDesc.textContent = `Quick scan ${s.quick_scan_age} day(s) ago`;
    badge('ws-scan', `${s.quick_scan_age}d ago`, s.quick_scan_age <= 7 ? 'ok' : 'warn');

    const threatDesc = $('ws-threats-desc');
    if (threatDesc) threatDesc.textContent = s.threat_count ? s.threats : 'No recent Defender detections';
    badge('ws-threats', s.threat_count ? String(s.threat_count) : 'CLEAN', s.threat_count ? 'danger' : 'ok');

    const sub = $('sec-sub');
    if (sub) {
      const issues = [!s.realtime && 'Defender off', fwOn < 3 && 'firewall gaps', !s.tamper && 'tamper protection off'].filter(Boolean);
      sub.textContent = issues.length ? `Live posture — ${issues.join(', ')}` : 'Live posture — protected';
    }
  }

  function setDefBtns(disabled: boolean) {
    ['def-quick', 'def-full'].forEach((id) => { const b = $<HTMLButtonElement>(id); if (b) b.disabled = disabled; });
  }

  async function defenderScan(full: boolean) {
    if (scanning) { showNotif('A scan is already running', '⏳'); return; }
    scanning = true;
    setDefBtns(true);
    const label = full ? 'Full scan' : 'Quick scan';
    const prog = $('def-progress'), bar = $('def-bar'), status = $('def-status'), eta = $('def-eta'), result = $('def-result');
    if (prog) prog.style.display = 'block';
    if (result) result.style.display = 'none';
    if (bar) bar.style.width = '0%';
    if (status) status.textContent = `${label} running…`;

    // ETA drives the bar: ramp to 95% over the estimate, then snap to 100% on the
    // real result. Defender can finish early (jump to 100%) or overrun (hold ~95%).
    const estimate = (await invoke<number>('defender_eta', { full })) || (full ? 1800 : 120);
    const start = Date.now();
    progTimer = window.setInterval(() => {
      const elapsed = (Date.now() - start) / 1000;
      if (bar) bar.style.width = `${Math.min(95, (elapsed / estimate) * 100).toFixed(1)}%`;
      if (eta) eta.textContent = fmtDur(Math.max(0, Math.ceil(estimate - elapsed)));
    }, 250);
    addAudit('DEFENDER SCAN', `${label} started (~${fmtDur(estimate)})`, 'info');

    const res = await invoke<DefenderScan>('defender_scan', { full });
    clearInterval(progTimer);
    scanning = false;
    setDefBtns(false);

    if (!res || res.ok === false) {
      const msg = res?.msg || 'Scan could not start (Defender/admin required)';
      if (bar) bar.style.width = '0%';
      if (status) status.textContent = msg;
      if (eta) eta.textContent = '';
      addAudit('DEFENDER SCAN', msg, 'warn');
      showNotif(msg, '✕');
      return;
    }

    if (bar) bar.style.width = '100%';
    if (status) status.textContent = `${label} complete`;
    if (eta) eta.textContent = 'done';
    if (result) {
      result.style.display = 'block';
      result.innerHTML = res.clean
        ? `<div style="color:var(--green);font-size:12px">✓ No threats found.</div>`
        : `<div style="color:var(--red);font-size:12px">⚠ ${res.threat_count} threat(s): ${res.threats.join(', ')}</div>`;
    }
    addAudit('DEFENDER SCAN', res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? 'ok' : 'danger');
    showNotif(res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? '✓' : '⚠');
    void loadStatus(); // refresh scan-age + threats on the Windows Security card
  }

  async function runScan(btn?: HTMLButtonElement) {
    if (btn) { btn.disabled = true; btn.textContent = '⏳ Scanning…'; }
    showNotif('Security scan running…', '🛡');
    addAudit('SECURITY SCAN', 'Full audit initiated', 'info');
    const [res] = await Promise.all([invoke<SecurityScan>('scan_security'), loadStatus(true)]);
    if (btn) { btn.disabled = false; btn.textContent = '🛡 Full Security Audit'; }
    if (!res) { showNotif('Scan unavailable (desktop app only)', '✕'); return; }

    const { score, issues } = res;
    const scoreEl = $('sec-score');
    if (scoreEl) {
      scoreEl.textContent = `${score}/100`;
      scoreEl.style.color = score > 80 ? 'var(--green)' : score > 60 ? 'var(--orange)' : 'var(--red)';
    }
    onOff('sec-defender', res.defender, 'ACTIVE', 'OFF');
    onOff('sec-firewall', res.firewall, 'ALL ON', 'GAPS');
    onOff('sec-smb1', !res.smb1, 'DISABLED', 'ENABLED');
    onOff('sec-uac', res.uac, 'ENABLED', 'OFF');

    const alert = $('sec-alert'), alertText = $('sec-alert-text');
    if (issues.length && alert && alertText) {
      alert.style.display = '';
      alertText.textContent = `${issues.length} issue${issues.length > 1 ? 's' : ''} require attention: ${issues.join('; ')}`;
    } else if (alert) {
      alert.style.display = 'none';
    }

    showNotif(`Scan complete — ${score}/100`, '✓');
    addAudit('SECURITY SCAN', `Score: ${score}/100 · Issues: ${issues.length}`, score > 80 ? 'ok' : 'warn');
  }

  async function scanURL() {
    const url = $<HTMLInputElement>('url-input')?.value?.trim();
    const resultEl = $('url-result');
    if (!resultEl) return;
    if (!url) { showNotif('Enter a URL', '⚠'); return; }

    resultEl.style.display = 'block';
    resultEl.innerHTML = '<div style="color:var(--text2);font-size:12px">Scanning via GridLock…</div>';

    const res = await invoke<UrlScan>('scan_url', { url });
    if (!res) { resultEl.innerHTML = '<div style="color:var(--text2);font-size:12px">Scanner available in the desktop app.</div>'; return; }

    if (res.ok === false || res.status !== 'completed') {
      const note = res.error || (res.status === 'queued' ? 'Queued at VirusTotal — re-scan in a moment.' : 'Scan unavailable.');
      resultEl.innerHTML = `<div style="color:var(--orange);font-size:12px">${note}</div>`;
      addAudit('URL SCAN', `${url.substring(0, 40)} — ${res.status}`, 'warn');
      return;
    }

    const verdict = res.verdict ?? 'CLEAN';
    const c = verdict === 'MALICIOUS' ? 'var(--red)' : verdict === 'SUSPICIOUS' ? 'var(--orange)' : 'var(--green)';
    resultEl.innerHTML = `
      <div style="border:0.5px solid var(--border2);border-radius:var(--radius-sm);padding:14px">
        <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
          <div style="word-break:break-all;font-size:12px">${url}</div>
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

  return {
    init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;

      const scanBtn = vp.querySelector('#sec-scan-btn') as HTMLButtonElement | null;
      scanBtn?.addEventListener('click', () => void runScan(scanBtn));
      vp.querySelector('#sec-refresh')?.addEventListener('click', () => void loadStatus(true));
      vp.querySelector('#def-quick')?.addEventListener('click', () => void defenderScan(false));
      vp.querySelector('#def-full')?.addEventListener('click', () => void defenderScan(true));
      vp.querySelector('#url-scan-btn')?.addEventListener('click', () => void scanURL());
      vp.querySelector('#url-input')?.addEventListener('keydown', (e) => {
        if ((e as KeyboardEvent).key === 'Enter') void scanURL();
      });

      unsubAudit = onAudit(() => renderAudit()); // live audit log, renders now + on every event
      void loadStatus();
    },
    dispose() {
      clearInterval(progTimer);
      unsubAudit?.();
      unsubAudit = null;
    },
  };
}
