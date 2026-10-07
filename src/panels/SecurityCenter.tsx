// Security Center. Every signal is independently verifiable — no cosmetic
// badges. Same backend contract as v2: get_security_status, defender_scan +
// defender_eta, scan_security, killswitch_status/vpn_killswitch,
// interceptor_status. VirusTotal is bring-your-own-key: the user's key is stored
// in Windows Credential Manager (set/cleared here), never embedded or shown back.
import { useCallback, useEffect, useState } from 'react';
import {
  AlertTriangle, BrickWall, Bug, ClipboardCheck, Cloud, Cpu, Database, FileLock, KeyRound, Lock, PackageCheck,
  RefreshCw, ScanSearch, ScrollText, Share2, Shield, ShieldCheck, UserCheck, Zap, type LucideIcon,
} from 'lucide-react';
import { Switch } from '../components/Controls';
import { DefenderBoosters } from '../components/DefenderBoosters';
import { invoke } from '../ipc';
import { getSecurityStatus, securityFetchedAt } from '../security';
import { useKillswitchStatus } from '../vpn';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { createStore, useStore, defenderScanBusy } from '../ui/jobs';
import { useAudit } from '../hooks/useAudit';
import type { SecurityScan, DefenderScan, InterceptorState, KillswitchStatus, SecurityStatus } from '../types';

type BadgeKind = 'ok' | 'warn' | 'danger' | 'neutral';
const fmtDur = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

// "just now" / "4 min ago" / "2 h ago" for the cached Windows Security read.
function fmtAgo(ts: number | undefined): string {
  if (!ts) return 'just now';
  const s = Math.max(0, Math.round((Date.now() - ts) / 1000));
  if (s < 45) return 'just now';
  if (s < 3600) return `${Math.max(1, Math.round(s / 60))} min ago`;
  return `${Math.round(s / 3600)} h ago`;
}

// Defender scan state lives at module level: a full scan runs for up to 30 min,
// and navigating away must neither lose the progress nor re-enable the buttons
// (the backend holds no lock). The progress ticker is module-level too, so it is
// always cleared when the scan resolves — never left running against an
// unmounted panel.
interface DefenderJob {
  progress: { pct: number; status: string; eta: string } | null;
  result: { clean: boolean; threats: string[]; count: number } | null;
}
const defenderJob = createStore<DefenderJob>({ progress: null, result: null });
let progTimer: number | undefined;

function Badge({ text, kind }: { text: string; kind: BadgeKind }) {
  return <span className={`sec-badge badge-${kind}`}>{text}</span>;
}

function SecRow({ icon: Icon, name, desc, badge }: { icon: LucideIcon; name: string; desc: string; badge: { text: string; kind: BadgeKind } }) {
  return (
    <div className="sec-item">
      <div className="sec-icon"><Icon size={16} strokeWidth={1.75} aria-hidden /></div>
      <div className="sec-text"><div className="sec-name">{name}</div><div className="sec-desc">{desc}</div></div>
      <Badge text={badge.text} kind={badge.kind} />
    </div>
  );
}

const onOff = (on: boolean, onText = 'on', offText = 'off', offKind: BadgeKind = 'warn'): { text: string; kind: BadgeKind } =>
  ({ text: on ? onText : offText, kind: on ? 'ok' : offKind });

export function SecurityCenter() {
  const [sec, setSec] = useState<SecurityStatus | undefined>();
  const events = useAudit();

  // Defender scan state (module-level — see defenderJob)
  const { progress, result: defResult } = useStore(defenderJob);
  const scanBusy = useStore(defenderScanBusy);
  const scanning = !!scanBusy;
  const setProgress = (p: DefenderJob['progress']) => defenderJob.set((j) => ({ ...j, progress: p }));

  // Hardening audit
  const [audit, setAudit] = useState<SecurityScan | null>(null);
  const [auditing, setAuditing] = useState(false);

  // GridLock modules
  const { status: ks, refresh: refreshKs } = useKillswitchStatus();
  const [ksBusy, setKsBusy] = useState(false);
  const [intRunning, setIntRunning] = useState(false);

  // VirusTotal bring-your-own-key (stored in Windows Credential Manager, never embedded)
  const [vtHasKey, setVtHasKey] = useState(false);
  const [vtInput, setVtInput] = useState('');
  const [vtBusy, setVtBusy] = useState(false);

  const loadStatus = useCallback(async (force = false) => {
    setSec(await getSecurityStatus(force));
  }, []);

  const loadModules = useCallback(async () => {
    const [ic, vt] = await Promise.all([
      invoke<InterceptorState>('interceptor_status'),
      invoke<{ has_key: boolean }>('vt_key_status'),
      refreshKs(),
    ]);
    setIntRunning(!!ic?.running);
    setVtHasKey(!!vt?.has_key);
  }, [refreshKs]);

  const saveVtKey = useCallback(async () => {
    const key = vtInput.trim();
    if (!key) return;
    setVtBusy(true);
    const res = await invoke<{ ok: boolean; error?: string }>('set_vt_key', { key });
    setVtBusy(false);
    if (res?.ok) {
      setVtHasKey(true);
      setVtInput('');
      addAudit('VIRUSTOTAL', 'API key saved to Windows Credential Manager', 'ok');
      showNotif('VirusTotal key saved', '✓');
    } else {
      showNotif(res?.error || 'Could not save key', '✕');
    }
  }, [vtInput]);

  const clearVtKey = useCallback(async () => {
    setVtBusy(true);
    const res = await invoke<{ ok: boolean }>('clear_vt_key');
    setVtBusy(false);
    if (res?.ok) {
      setVtHasKey(false);
      addAudit('VIRUSTOTAL', 'API key removed', 'info');
      showNotif('VirusTotal key removed', '✓');
    } else {
      showNotif(res === undefined ? 'Could not remove the key (desktop app only)' : 'Could not remove the VirusTotal key', '✕');
    }
  }, []);

  // Re-render every 30s so "Checked N min ago" stays truthful while open.
  const [, tick] = useState(0);
  useEffect(() => {
    const t = window.setInterval(() => tick((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    void loadStatus();
    void loadModules();
  }, [loadStatus, loadModules]);

  async function defenderScan(full: boolean) {
    // Shared with the EXE Interceptor's headless scan — one defender_scan at a time.
    const busy = defenderScanBusy.get();
    if (busy) { showNotif(`${busy} is already running`, '⚠'); return; }
    const label = full ? 'Full scan' : 'Quick scan';
    defenderScanBusy.set(label);
    defenderJob.set({ progress: { pct: 0, status: `${label} running…`, eta: '—:—' }, result: null });

    const estimate = (await invoke<number>('defender_eta', { full })) || (full ? 1800 : 120);
    const start = Date.now();
    clearInterval(progTimer);
    progTimer = window.setInterval(() => {
      const elapsed = (Date.now() - start) / 1000;
      setProgress({ pct: Math.min(95, (elapsed / estimate) * 100), status: `${label} running…`, eta: fmtDur(Math.max(0, Math.ceil(estimate - elapsed))) });
    }, 250);
    addAudit('DEFENDER SCAN', `${label} started (~${fmtDur(estimate)})`, 'info');

    const res = await invoke<DefenderScan>('defender_scan', { full });
    clearInterval(progTimer);
    progTimer = undefined;
    defenderScanBusy.set(null);

    if (!res || res.ok === false) {
      const msg = res?.msg || 'Scan could not start (Defender/admin required)';
      setProgress({ pct: 0, status: msg, eta: '' });
      addAudit('DEFENDER SCAN', msg, 'warn');
      showNotif(msg, '✕');
      return;
    }
    defenderJob.set({
      progress: { pct: 100, status: `${label} complete`, eta: 'done' },
      result: { clean: res.clean, threats: res.threats, count: res.threat_count },
    });
    addAudit('DEFENDER SCAN', res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? 'ok' : 'danger');
    showNotif(res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? '✓' : '⚠');
    void loadStatus(true);
  }

  async function runAudit() {
    setAuditing(true);
    showNotif('Security scan running…', '✓');
    addAudit('SECURITY SCAN', 'Full audit initiated', 'info');
    const [res] = await Promise.all([invoke<SecurityScan>('scan_security'), loadStatus(true)]);
    setAuditing(false);
    if (!res) { showNotif('Scan unavailable (desktop app only)', '✕'); return; }
    setAudit(res);
    showNotif(`Scan complete — ${res.score}/100`, '✓');
    addAudit('SECURITY SCAN', `Score: ${res.score}/100 · Issues: ${res.issues.length}`, res.score > 80 ? 'ok' : 'warn');
  }

  async function toggleKillswitch() {
    if (ksBusy) return;
    setKsBusy(true);
    const res = await invoke<KillswitchStatus>('vpn_killswitch', { enable: !(ks?.armed ?? false) });
    setKsBusy(false);
    if (res?.ok) {
      showNotif(res.armed ? 'Kill switch armed — WFP filters live' : 'Kill switch disarmed', '✓');
    } else {
      const msg = res?.error || 'Kill switch change failed (desktop app / admin required)';
      showNotif(msg, '✕');
      addAudit('KILL SWITCH', msg, 'warn');
    }
    void refreshKs();
  }

  // Derived Windows Security badges
  const unavailable = !sec || sec.ok === false;
  const fwOn = sec ? [sec.fw_domain, sec.fw_private, sec.fw_public].filter(Boolean).length : 0;
  const na = { text: 'n/a', kind: 'neutral' as BadgeKind };
  const subText = unavailable
    ? 'Cannot read Windows Security from here (desktop app only)'
    : (() => {
        const issues = [!sec!.realtime && 'Defender is off', fwOn < 3 && 'a firewall is off', !sec!.tamper && 'tamper protection is off'].filter(Boolean);
        const when = `Checked ${fmtAgo(securityFetchedAt())}`;
        return issues.length ? `${when} — needs attention: ${issues.join(', ')}` : `${when} — you are protected`;
      })();

  const ksArmed = ks?.armed ?? false;
  const wfpDesc = ks
    ? `Blocks all internet traffic that is not going through your VPN, so nothing leaks if the VPN drops. ${ks.tunnel_found ? `VPN tunnel detected (${ks.tunnel_count})` : 'No VPN tunnel is up right now'}${ks.endpoints?.length ? ` · allowed: ${ks.endpoints.join(', ')}` : ''}`
    : 'Blocks all internet traffic that is not going through your VPN, so nothing leaks if the VPN drops. The block is tied to GridLock running - if GridLock closes, your connection goes back to normal rather than staying stuck.';

  return (
    <>
      <div className="page-header">
        <div className="page-title">Security Center</div>
        <div className="page-sub">{subText}</div>
        <div className="page-actions">
          <button type="button" className="btn btn-primary" disabled={auditing} onClick={() => void runAudit()}>
            <ShieldCheck size={14} strokeWidth={1.75} aria-hidden /> {auditing ? 'Scanning…' : 'Run security audit'}
          </button>
        </div>
      </div>

      {audit && audit.issues.length > 0 && (
        <div className="alert alert-warn">
          <span className="alert-icon"><AlertTriangle size={16} strokeWidth={1.75} aria-hidden /></span>
          <div>{audit.issues.length} issue{audit.issues.length > 1 ? 's' : ''} need attention: {audit.issues.join('; ')}</div>
        </div>
      )}

      <div className="card mb8">
        <div className="card-title"><ShieldCheck aria-hidden strokeWidth={1.75} />
          Windows Security
          <div className="card-actions">
            <span className="meta">{unavailable ? 'unavailable' : `checked ${fmtAgo(securityFetchedAt())}`}</span>
            <button type="button" className="btn btn-quiet" onClick={() => void loadStatus(true)}>
              <RefreshCw size={14} strokeWidth={1.75} aria-hidden /> Refresh
            </button>
          </div>
        </div>
        <SecRow icon={Shield} name="Real-time protection" desc="Defender checks every file as it is opened, not only during scans" badge={unavailable ? na : onOff(sec!.realtime)} />
        <SecRow icon={Cloud} name="Cloud and network protection" desc="Checks suspicious files against Microsoft's live database to catch new threats" badge={unavailable ? na : onOff(sec!.nis)} />
        <SecRow icon={Lock} name="Tamper protection" desc="Stops any program, including malware, from switching Defender off" badge={unavailable ? na : onOff(sec!.tamper)} />
        <SecRow icon={BrickWall} name="Firewall" desc="Domain, private and public profiles. All three should be on" badge={unavailable ? na : { text: `${fwOn}/3 on`, kind: fwOn === 3 ? 'ok' : fwOn === 0 ? 'danger' : 'warn' }} />
        <SecRow icon={Cpu} name="Memory integrity" desc="Isolates the Windows kernel from tampering. Some older drivers and games will not run with it on" badge={unavailable ? na : onOff(sec!.memory_integrity)} />
        <SecRow icon={UserCheck} name="User Account Control" desc="The 'allow this app to make changes?' prompt; stops silent installs" badge={unavailable ? na : onOff(sec!.uac)} />
        <SecRow icon={Database} name="Definition freshness" desc={unavailable ? 'How up to date your antivirus is' : `Threat list is ${sec!.sig_age} day(s) old${sec!.sig_version ? ` (version ${sec!.sig_version})` : ''}. Under 2 days is healthy.`} badge={unavailable ? na : { text: `${sec!.sig_age}d`, kind: sec!.sig_age <= 2 ? 'ok' : sec!.sig_age <= 7 ? 'warn' : 'danger' }} />
        <SecRow icon={ScanSearch} name="Last quick scan" desc={unavailable ? 'When Defender last checked the usual hiding places' : `Defender last checked the usual hiding places ${sec!.quick_scan_age} day(s) ago`} badge={unavailable ? na : { text: `${sec!.quick_scan_age}d ago`, kind: sec!.quick_scan_age <= 7 ? 'ok' : 'warn' }} />
        <SecRow icon={Bug} name="Active threats" desc={unavailable ? 'Anything Defender has caught recently' : sec!.threat_count ? sec!.threats : 'Defender has not caught anything recently'} badge={unavailable ? na : { text: sec!.threat_count ? String(sec!.threat_count) : 'clean', kind: sec!.threat_count ? 'danger' : 'ok' }} />
      </div>

      <div className="grid2 mb8 sc-cols">
        <div className="card">
          <div className="card-title"><ScanSearch aria-hidden strokeWidth={1.75} />
            Defender scan
            <div className="card-actions">
              <button type="button" className="btn btn-ghost" disabled={scanning} onClick={() => void defenderScan(false)}>
                <Zap size={14} strokeWidth={1.75} aria-hidden /> Quick scan
              </button>
              <button type="button" className="btn btn-ghost" disabled={scanning} onClick={() => void defenderScan(true)}>
                <ScanSearch size={14} strokeWidth={1.75} aria-hidden /> Full scan
              </button>
            </div>
          </div>
          <div className="sc-note">Runs a real Defender scan in the background; the Windows Security app never opens. Quick covers common locations, full checks every file.</div>
          {scanBusy === 'Headless quick scan' && (
            <div className="sc-note" role="status">A quick scan started from EXE Interceptor is running. These unlock when it finishes.</div>
          )}
          {progress && (
            <div className="sc-progress">
              <div className="flex-between">
                <span role="status" aria-live="polite">{progress.status}</span>
                <span className="num">{progress.eta}</span>
              </div>
              <div className="sc-bar"><div style={{ width: `${progress.pct}%` }} /></div>
            </div>
          )}
          {defResult && (
            <div className="sc-result">
              {defResult.clean
                ? <span className="sec-badge badge-ok">no threats found</span>
                : <><span className="sec-badge badge-danger">{defResult.count} threat(s)</span> <span>{defResult.threats.join(', ')}</span></>}
            </div>
          )}
        </div>

        <div className="card">
          <div className="card-title"><ClipboardCheck aria-hidden strokeWidth={1.75} />
            Health check
            <span className={`meta sc-score ${audit ? (audit.score > 80 ? 'badge-ok' : audit.score > 60 ? 'badge-warn' : 'badge-danger') : ''}`}>
              {audit ? `${audit.score}/100` : 'not run'}
            </span>
          </div>
          <div className="sec-item"><span className="sec-icon"><Shield size={16} strokeWidth={1.75} aria-hidden /></span><div className="sec-text"><div className="sec-name">Defender real-time</div></div><Badge {...(audit ? onOff(audit.defender, 'active', 'off') : na)} /></div>
          <div className="sec-item"><span className="sec-icon"><BrickWall size={16} strokeWidth={1.75} aria-hidden /></span><div className="sec-text"><div className="sec-name">Firewall profiles</div></div><Badge {...(audit ? onOff(audit.firewall, 'all on', 'gaps') : na)} /></div>
          <div className="sec-item"><span className="sec-icon"><Share2 size={16} strokeWidth={1.75} aria-hidden /></span><div className="sec-text"><div className="sec-name">SMBv1 disabled</div></div><Badge {...(audit ? onOff(!audit.smb1, 'disabled', 'enabled') : na)} /></div>
          <div className="sec-item"><span className="sec-icon"><UserCheck size={16} strokeWidth={1.75} aria-hidden /></span><div className="sec-text"><div className="sec-name">UAC enabled</div></div><Badge {...(audit ? onOff(audit.uac, 'enabled', 'off') : na)} /></div>
        </div>
      </div>

      <DefenderBoosters />

      <div className="card mb8">
        <div className="card-title"><ShieldCheck aria-hidden strokeWidth={1.75} />
          GridLock protections
          <span className="meta">real implementation state</span>
        </div>
        <div className="sec-item">
          <div className="sec-icon"><BrickWall size={16} strokeWidth={1.75} aria-hidden /></div>
          <div className="sec-text"><div className="sec-name">WFP kill switch</div><div className="sec-desc">{wfpDesc}</div></div>
          <Badge text={ksArmed ? 'armed' : 'off'} kind={ksArmed ? 'ok' : 'neutral'} />
          <Switch checked={ksArmed} disabled={ksBusy} label="WFP kill switch" onChange={() => void toggleKillswitch()} />
        </div>
        <div className="sec-item">
          <div className="sec-icon"><FileLock size={16} strokeWidth={1.75} aria-hidden /></div>
          <div className="sec-text"><div className="sec-name">EXE / MSI interceptor</div><div className="sec-desc">Checks the signature of every downloaded installer and locks the file while it does. Switch it on in EXE Interceptor.</div></div>
          <Badge text={intRunning ? 'armed' : 'off'} kind={intRunning ? 'ok' : 'neutral'} />
        </div>
        <div className="sec-item">
          <div className="sec-icon"><KeyRound size={16} strokeWidth={1.75} aria-hidden /></div>
          <div className="sec-text">
            <div className="sec-name">VirusTotal (bring your own key)</div>
            <div className="sec-desc">
              {vtHasKey
                ? 'Key stored in Windows Credential Manager; file and URL reputation is on. The key never leaves your PC.'
                : 'Add a free VirusTotal API key (virustotal.com, profile, API key) for file and URL reputation. Stored locally in Windows Credential Manager, never embedded.'}
            </div>
            {!vtHasKey && (
              <div className="sc-vt">
                <input
                  type="password"
                  aria-label="VirusTotal API key"
                  autoComplete="off"
                  placeholder="VirusTotal API key (64 hex characters)"
                  value={vtInput}
                  onChange={(e) => setVtInput(e.target.value)}
                />
                <button type="button" className="btn btn-ghost" disabled={vtBusy || !vtInput.trim()} onClick={() => void saveVtKey()}>Save</button>
              </div>
            )}
          </div>
          {vtHasKey && (
            <button type="button" className="btn btn-quiet" disabled={vtBusy} onClick={() => void clearVtKey()}>Remove</button>
          )}
          <Badge text={vtHasKey ? 'active' : 'no key'} kind={vtHasKey ? 'ok' : 'neutral'} />
        </div>
        <div className="sec-item">
          <div className="sec-icon"><PackageCheck size={16} strokeWidth={1.75} aria-hidden /></div>
          <div className="sec-text"><div className="sec-name">Pinned, SHA256-verified updates</div><div className="sec-desc">Not built. GridLock has no auto-updater; updates are manual rebuilds from source, so nothing is downloaded or run on its behalf.</div></div>
          <Badge text="not built" kind="neutral" />
        </div>
      </div>

      <div className="card">
        <div className="card-title"><ScrollText aria-hidden strokeWidth={1.75} />
          Audit log
          <span className="meta">{events.length ? `${Math.min(50, events.length)} of ${events.length}` : ''}</span>
        </div>
        {events.length === 0 ? (
          <div className="empty">No events yet.</div>
        ) : (
          <div className="sc-audit">
            {events.slice(0, 50).map((e, i) => (
              <div className={`audit-row audit-${e.level}`} key={i}>
                <span className="audit-ts">{e.ts}</span>
                <span className="audit-action" title={e.action}>{e.action}</span>
                <span className="audit-detail">{e.detail}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </>
  );
}
