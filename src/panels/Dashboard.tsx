// Dashboard: an instrument panel over the same honest data sources — the live
// metrics bus, the real Windows-Security posture (shared cached probe), the
// shared audit event bus, the VPN killswitch store and hardware info.
// Nothing here is fabricated; anything not yet known reads as "—".
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { BrickWall, Copy, Cpu, Lock, Network, ScrollText, Shield, ShieldCheck, UserCheck, type LucideIcon } from 'lucide-react';
import { Stat } from '../components/Controls';
import { Sparkline } from '../components/Sparkline';
import { useMetrics } from '../hooks/useMetrics';
import { useAudit } from '../hooks/useAudit';
import { useSwr } from '../hooks/useSwr';
import { getSecurityStatus, securityPosture } from '../security';
import { useCapabilities } from '../capabilities';
import { useKillswitchStatus } from '../vpn';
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

const AUDIT_CLS: Record<AuditLevel, string> = {
  info: 'audit-info',
  ok: 'audit-ok',
  warn: 'audit-warn',
  danger: 'audit-danger',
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

const pct = (v: number) => <span className="num">{Math.round(v)}<small>%</small></span>;

export function Dashboard({ onNavigate }: { onNavigate: (id: string) => void }) {
  const m = useMetrics();
  const events = useAudit();
  const { data: hw } = useSwr<HardwareInfo>('get_hardware_info');
  const [sec, setSec] = useState<SecurityStatus | undefined>();
  const caps = useCapabilities();
  const { status: ks } = useKillswitchStatus();

  useEffect(() => {
    let alive = true;
    void getSecurityStatus().then((s) => { if (alive) setSec(s); });
    return () => { alive = false; };
  }, []);

  const live = !!m;
  const cpu = Number(m?.cpu) || 0;
  const ram = Number(m?.ram) || 0;
  const disk = Number(m?.disk) || 0;
  const gpuTemp = Number(m?.gpu_temp) || 0;
  const gpuUsage = Number(m?.gpu_usage) || 0;
  const uptime = useUptime(m?.uptime);

  // GPU telemetry comes from nvidia-smi; the backend reports 0/0 when there is
  // no NVIDIA GPU (or the probe failed), which must not read as "0°C, idle".
  const gpuTelemetry = gpuTemp > 0 || gpuUsage > 0;
  const gpuNa = caps?.has_nvidia === false ? 'n/a' : '—';
  const gpuTempText = gpuTelemetry && gpuTemp > 0 ? `${gpuTemp}°C` : gpuNa;

  // VPN: the shared killswitch_status store (same source as the titlebar pill).
  const vpnBadge = !ks
    ? <span className="sec-badge badge-neutral">—</span>
    : ks.tunnel_found
      ? <span className="sec-badge badge-ok">tunnel up{(ks.tunnel_count ?? 1) > 1 ? ` (${ks.tunnel_count})` : ''}</span>
      : <span className="sec-badge badge-neutral">no tunnel</span>;

  // Security posture (the five checks shared with the sidebar badge).
  const fwOn = sec ? [sec.fw_domain, sec.fw_private, sec.fw_public].filter(Boolean).length : 0;
  const [active, total] = securityPosture(sec);

  // Neutral "—" while the status is loading or unreadable — never a warn badge
  // for a check we haven't actually made.
  const secKnown = !!sec && sec.ok !== false;
  const tag = (ok: boolean, okText: string, badText: string) => (
    !secKnown
      ? <span className="sec-badge badge-neutral">—</span>
      : <span className={`sec-badge ${ok ? 'badge-ok' : 'badge-warn'}`}>{ok ? okText : badText}</span>
  );
  const checks: { icon: LucideIcon; name: string; desc: string; state: ReactNode }[] = [
    { icon: Shield, name: 'Defender real-time', desc: 'Microsoft Defender scans files as they open', state: tag(!!sec?.realtime, 'on', 'off') },
    { icon: BrickWall, name: 'Firewall', desc: 'Domain, private and public profiles', state: tag(fwOn === 3, '3/3', `${fwOn}/3`) },
    { icon: Lock, name: 'Tamper protection', desc: 'Blocks changes to Defender settings', state: tag(!!sec?.tamper, 'on', 'off') },
    { icon: UserCheck, name: 'User Account Control', desc: 'Prompts before elevation', state: tag(!!sec?.uac, 'on', 'off') },
    { icon: Cpu, name: 'Memory integrity', desc: 'Core isolation (HVCI)', state: tag(!!sec?.memory_integrity, 'on', 'off') },
  ];

  const specs: { k: string; v: string }[] = [
    { k: 'CPU', v: hw?.cpu ?? '—' },
    { k: 'Cores', v: hw?.cores ? String(hw.cores) : '—' },
    { k: 'RAM', v: hw?.ram ?? '—' },
    { k: 'GPU', v: hw?.gpu ?? '—' },
    { k: 'Driver', v: hw?.gpu_driver ?? '—' },
    { k: 'OS', v: hw?.os ?? '—' },
  ];

  const copyEvents = async () => {
    const text = events.map((e) => `[${e.ts}] ${e.action} — ${e.detail}`).join('\n');
    const ok = await copyToClipboard(text);
    showNotif(ok ? `Copied ${events.length} event(s)` : 'Copy failed', ok ? '✓' : '✕');
  };

  return (
    <>
      <div className="page-header">
        <div className="page-title">Dashboard</div>
        <div className="page-sub">Live load, protection state and recent activity for this PC.</div>
      </div>

      <div className="sm-specs dash-specs">
        {specs.map((s) => (
          <div className="sm-spec" key={s.k}>
            <span className="sm-spec-k">{s.k}</span>
            <span className="sm-spec-v">{s.v}</span>
          </div>
        ))}
      </div>

      <div className="stat-strip dash-strip">
        <Stat label="CPU" value={live ? pct(cpu) : '—'} sub={hw?.cores ? `${hw.cores} cores` : undefined}>
          {live && <Sparkline value={cpu} />}
        </Stat>
        <Stat label="Memory" value={live ? pct(ram) : '—'} sub={hw?.ram ? `of ${hw.ram}` : undefined}>
          {live && <Sparkline value={ram} />}
        </Stat>
        <Stat label="GPU" value={gpuTelemetry ? pct(gpuUsage) : gpuNa} sub={`temp ${gpuTempText}`}>
          {gpuTelemetry && <Sparkline value={gpuUsage} />}
        </Stat>
        <Stat label="Disk C:" value={live ? pct(disk) : '—'} sub="used">
          {live && <Sparkline value={disk} />}
        </Stat>
        <Stat label="Uptime" value={<span className="num dash-uptime">{uptime}</span>} sub="since last boot" />
      </div>

      <div className="grid2 dash-cols">
        <div className="card">
          <div className="card-title"><ShieldCheck aria-hidden strokeWidth={1.75} />
            Protection
            <div className="card-actions">
              <span className="meta">{total ? `${active} of ${total} on` : '—'}</span>
              <button type="button" className="btn btn-quiet" onClick={() => onNavigate('security')}>
                <ShieldCheck size={14} strokeWidth={1.75} aria-hidden /> Open Security Center
              </button>
            </div>
          </div>
          {checks.map((c) => (
            <div className="sec-item" key={c.name}>
              <span className="sec-icon"><c.icon size={16} strokeWidth={1.75} aria-hidden /></span>
              <div className="sec-text">
                <div className="sec-name">{c.name}</div>
                <div className="sec-desc">{c.desc}</div>
              </div>
              {c.state}
            </div>
          ))}
          <div className="sec-item">
            <span className="sec-icon"><Network size={16} strokeWidth={1.75} aria-hidden /></span>
            <div className="sec-text">
              <div className="sec-name">VPN</div>
              <div className="sec-desc">
                {ks ? `Kill switch ${ks.armed ? 'armed' : 'off'}` : 'Tunnel state not read yet'}
              </div>
            </div>
            {vpnBadge}
          </div>
        </div>

        <div className="card">
          <div className="card-title"><ScrollText aria-hidden strokeWidth={1.75} />
            Recent events
            <div className="card-actions">
            <span className="meta">{events.length ? `${events.length} logged` : ''}</span>
            {events.length > 0 && (
              <button
                type="button"
                className="btn btn-quiet"
                title="Copy all recent security events to the clipboard"
                onClick={() => void copyEvents()}
              >
                <Copy size={14} strokeWidth={1.75} aria-hidden /> Copy
              </button>
            )}
            </div>
          </div>
          {events.length === 0 ? (
            <div className="empty">No security events yet. Run a scan from the Security Center.</div>
          ) : (
            <div className="dash-audit">
              {events.slice(0, 12).map((e, i) => (
                <div className={`audit-row ${AUDIT_CLS[e.level]}`} key={i}>
                  <span className="audit-ts">{e.ts}</span>
                  <span className="audit-action" title={e.action}>{e.action}</span>
                  <span className="audit-detail">{e.detail}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </>
  );
}
