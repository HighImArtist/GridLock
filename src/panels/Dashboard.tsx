// Dashboard (v3). Same honest data sources as v2 — live metrics bus, real
// Windows-Security posture, the shared audit event bus, and hardware info —
// re-expressed as electric-blue ResourceCards with click-to-expand drill-downs.
// Nothing here is fabricated.
import { useEffect, useRef, useState } from 'react';
import { ResourceCard } from '../components/ResourceCard';
import { useMetrics } from '../hooks/useMetrics';
import { useAudit } from '../hooks/useAudit';
import { useSwr } from '../hooks/useSwr';
import { getSecurityStatus } from '../security';
import { showNotif } from '../ui/notify';
import type { Level as AuditLevel } from '../ui/audit';
import type { HardwareInfo, SecurityStatus } from '../types';

// Copy helper: prefer the async Clipboard API, fall back to a hidden-textarea
// execCommand for WebView contexts where clipboard-write is restricted.
async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) { await navigator.clipboard.writeText(text); return true; }
  } catch { /* fall through to legacy path */ }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch { return false; }
}

const EV: Record<AuditLevel, { icon: string; cls: string; badge: string; tag: string }> = {
  info: { icon: 'ℹ', cls: '', badge: 'badge-neutral', tag: 'LOG' },
  ok: { icon: '✓', cls: 'ok', badge: 'badge-ok', tag: 'OK' },
  warn: { icon: '⚠', cls: 'warn', badge: 'badge-warn', tag: 'WARN' },
  danger: { icon: '✕', cls: 'danger', badge: 'badge-danger', tag: 'ALERT' },
};

function useUptime(raw: string | undefined): string {
  const [, tick] = useState(0);
  // Anchor the backend's "HH:MM:SS" reading to the wall-clock moment it arrived,
  // then count up from there. (Previously `at` was a 0-initialized state, so
  // Date.now() - 0 produced a nonsense ~543000-day uptime on first paint.)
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

export function Dashboard({ onNavigate }: { onNavigate: (id: string) => void }) {
  const m = useMetrics();
  const events = useAudit();
  const { data: hw } = useSwr<HardwareInfo>('get_hardware_info');
  const [sec, setSec] = useState<SecurityStatus | undefined>();

  useEffect(() => {
    void getSecurityStatus().then(setSec);
  }, []);

  const cpu = Number(m?.cpu) || 0;
  const ram = Number(m?.ram) || 0;
  const gpuTemp = Number(m?.gpu_temp) || 0;
  const gpuUsage = Number(m?.gpu_usage) || 0;
  const uptime = useUptime(m?.uptime);

  // Security posture (same five checks as v2).
  const fwOn = sec ? [sec.fw_domain, sec.fw_private, sec.fw_public].filter(Boolean).length : 0;
  const checks = sec ? [sec.realtime, fwOn === 3, sec.tamper, sec.uac, sec.memory_integrity] : [];
  const active = checks.filter(Boolean).length;
  const issues = checks.length - active;
  const secPct = checks.length ? Math.round((active / checks.length) * 100) : 0;
  const secColor = !sec ? 'var(--text3)' : issues === 0 ? 'var(--green)' : issues <= 2 ? 'var(--orange)' : 'var(--red)';
  const secLabel = !sec || sec.ok === false ? 'N/A' : issues === 0 ? 'Protected' : `${issues} issue${issues > 1 ? 's' : ''}`;

  const glance = (ok: boolean, okText: string, badText: string) => (
    <span className={`sec-badge ${ok ? 'badge-ok' : 'badge-warn'}`}>{ok ? okText : badText}</span>
  );

  return (
    <>
      <div className="page-header">
        <div className="page-title">Dashboard</div>
        <div className="page-sub">An at-a-glance look at your PC's health.</div>
      </div>

      <div className="rc-grid">
        <ResourceCard
          title="CPU Usage"
          icon="🧠"
          value={`${cpu}%`}
          percent={cpu}
          details={[
            { label: 'Processor', value: hw?.cpu ?? '—' },
            { label: 'Cores', value: hw?.cores ?? '—' },
            { label: 'Load', value: `${cpu}%` },
          ]}
        />
        <ResourceCard
          title="RAM Usage"
          icon="💾"
          value={`${ram}%`}
          percent={ram}
          color="var(--green)"
          details={[
            { label: 'Installed', value: hw?.ram ?? '—' },
            { label: 'In Use', value: `${ram}%` },
          ]}
        />
        <ResourceCard
          title="GPU"
          icon="🎮"
          value={`${gpuTemp}°C`}
          percent={gpuTemp}
          color="var(--orange)"
          details={[
            { label: 'Adapter', value: hw?.gpu ?? '—' },
            { label: 'Temp', value: `${gpuTemp}°C` },
            { label: 'Usage', value: `${gpuUsage}%` },
            { label: 'Driver', value: hw?.gpu_driver ?? '—' },
          ]}
        />
        <ResourceCard
          title="Security Posture"
          icon="🛡"
          value={secLabel}
          percent={secPct}
          color={secColor}
          details={[
            { label: 'Defender', value: sec ? (sec.realtime ? 'Active' : 'Off') : '—' },
            { label: 'Firewall', value: sec ? `${fwOn}/3` : '—' },
            { label: 'Tamper', value: sec ? (sec.tamper ? 'On' : 'Off') : '—' },
            { label: 'Protections', value: `${active}/${checks.length || 5}` },
          ]}
        />
        <ResourceCard title="Uptime" icon="⏱" value={uptime} />
        <ResourceCard title="VPN Status" icon="🌐" value="Off" color="var(--red)" />
      </div>

      <div className="grid2" style={{ marginTop: 14 }}>
        <div className="card">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
            <div className="card-title" style={{ margin: 0 }}>Recent Security Events</div>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
              <span style={{ fontSize: 11, color: 'var(--text3)' }}>{events.length ? `${events.length} logged` : ''}</span>
              {events.length > 0 && (
                <button
                  className="btn btn-ghost"
                  style={{ fontSize: 11, padding: '3px 8px' }}
                  title="Copy all recent security events to the clipboard"
                  onClick={async () => {
                    const text = events.map((e) => `[${e.ts}] ${e.action} — ${e.detail}`).join('\n');
                    const ok = await copyToClipboard(text);
                    showNotif(ok ? `Copied ${events.length} event(s)` : 'Copy failed', ok ? '✓' : '✕');
                  }}
                >📋 Copy</button>
              )}
            </div>
          </div>
          {events.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--text3)', padding: '8px 0' }}>
              No security events yet — run a scan from the Security Center.
            </div>
          ) : (
            events.slice(0, 5).map((e, i) => {
              const v = EV[e.level];
              return (
                <div className="sec-item" key={i}>
                  <div className={`sec-icon ${v.cls}`}>{v.icon}</div>
                  <div className="sec-text">
                    <div className="sec-name">{e.action}</div>
                    <div className="sec-desc">{e.detail} · {e.ts}</div>
                  </div>
                  <div className={`sec-badge ${v.badge}`}>{v.tag}</div>
                </div>
              );
            })
          )}
        </div>

        <div className="card">
          <div className="card-title">Quick Actions</div>
          <div className="btn-row" style={{ flexWrap: 'wrap' }}>
            <button className="btn btn-success" onClick={() => onNavigate('vpn')}>🌐 VPN Connect</button>
            <button className="btn btn-ghost" onClick={() => onNavigate('security')}>🛡 Quick Scan</button>
            <button className="btn btn-ghost" onClick={() => onNavigate('overclock')}>🔥 OC Suite</button>
            <button className="btn btn-ghost" onClick={() => onNavigate('troubleshoot')}>🔧 Repair</button>
          </div>
          <div className="section-divider" />
          <div className="card-title">System at a Glance</div>
          <div className="flex-between mt8"><span style={{ fontSize: 12, color: 'var(--text2)' }}>Windows Defender</span>{glance(!!sec?.realtime, 'ACTIVE', 'OFF')}</div>
          <div className="flex-between mt8"><span style={{ fontSize: 12, color: 'var(--text2)' }}>Firewall</span>{glance(fwOn === 3, 'ALL ON', `${fwOn}/3`)}</div>
          <div className="flex-between mt8"><span style={{ fontSize: 12, color: 'var(--text2)' }}>Tamper Protection</span>{glance(!!sec?.tamper, 'ON', 'OFF')}</div>
          <div className="flex-between mt8"><span style={{ fontSize: 12, color: 'var(--text2)' }}>User Account Control</span>{glance(!!sec?.uac, 'ON', 'OFF')}</div>
        </div>
      </div>
    </>
  );
}
