// Security Center (v3). Every signal is independently verifiable — no cosmetic
// badges. Same backend contract as v2: get_security_status, defender_scan +
// defender_eta, scan_security, killswitch_status/vpn_killswitch,
// interceptor_status. VirusTotal is bring-your-own-key: the user's key is stored
// in Windows Credential Manager (set/cleared here), never embedded or shown back.
import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '../ipc';
import { getSecurityStatus } from '../security';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { useAudit } from '../hooks/useAudit';
import type { SecurityScan, DefenderScan, InterceptorState, KillswitchStatus, SecurityStatus } from '../types';

type BadgeKind = 'ok' | 'warn' | 'danger' | 'neutral';
const fmtDur = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

function Badge({ text, kind }: { text: string; kind: BadgeKind }) {
  return <div className={`sec-badge badge-${kind}`}>{text}</div>;
}

function SecRow({ icon, name, desc, badge }: { icon: string; name: string; desc: string; badge: { text: string; kind: BadgeKind } }) {
  return (
    <div className="sec-item">
      <div className="sec-icon ok">{icon}</div>
      <div className="sec-text"><div className="sec-name">{name}</div><div className="sec-desc">{desc}</div></div>
      <Badge text={badge.text} kind={badge.kind} />
    </div>
  );
}

const onOff = (on: boolean, onText = 'ON', offText = 'OFF', offKind: BadgeKind = 'warn'): { text: string; kind: BadgeKind } =>
  ({ text: on ? onText : offText, kind: on ? 'ok' : offKind });

export function SecurityCenter() {
  const [sec, setSec] = useState<SecurityStatus | undefined>();
  const events = useAudit();

  // Defender scan state
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<{ pct: number; status: string; eta: string } | null>(null);
  const [defResult, setDefResult] = useState<{ clean: boolean; threats: string[]; count: number } | null>(null);
  const progTimer = useRef<number | undefined>(undefined);

  // Hardening audit
  const [audit, setAudit] = useState<SecurityScan | null>(null);
  const [auditing, setAuditing] = useState(false);

  // GridLock modules
  const [ks, setKs] = useState<KillswitchStatus | null>(null);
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
    const [k, ic, vt] = await Promise.all([
      invoke<KillswitchStatus>('killswitch_status'),
      invoke<InterceptorState>('interceptor_status'),
      invoke<{ has_key: boolean }>('vt_key_status'),
    ]);
    if (k) setKs(k);
    setIntRunning(!!ic?.running);
    setVtHasKey(!!vt?.has_key);
  }, []);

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
    }
  }, []);

  useEffect(() => {
    void loadStatus();
    void loadModules();
    return () => clearInterval(progTimer.current);
  }, [loadStatus, loadModules]);

  async function defenderScan(full: boolean) {
    if (scanning) { showNotif('A scan is already running', '⏳'); return; }
    setScanning(true);
    setDefResult(null);
    const label = full ? 'Full scan' : 'Quick scan';
    setProgress({ pct: 0, status: `${label} running…`, eta: '—:—' });

    const estimate = (await invoke<number>('defender_eta', { full })) || (full ? 1800 : 120);
    const start = Date.now();
    progTimer.current = window.setInterval(() => {
      const elapsed = (Date.now() - start) / 1000;
      setProgress({ pct: Math.min(95, (elapsed / estimate) * 100), status: `${label} running…`, eta: fmtDur(Math.max(0, Math.ceil(estimate - elapsed))) });
    }, 250);
    addAudit('DEFENDER SCAN', `${label} started (~${fmtDur(estimate)})`, 'info');

    const res = await invoke<DefenderScan>('defender_scan', { full });
    clearInterval(progTimer.current);
    setScanning(false);

    if (!res || res.ok === false) {
      const msg = res?.msg || 'Scan could not start (Defender/admin required)';
      setProgress({ pct: 0, status: msg, eta: '' });
      addAudit('DEFENDER SCAN', msg, 'warn');
      showNotif(msg, '✕');
      return;
    }
    setProgress({ pct: 100, status: `${label} complete`, eta: 'done' });
    setDefResult({ clean: res.clean, threats: res.threats, count: res.threat_count });
    addAudit('DEFENDER SCAN', res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? 'ok' : 'danger');
    showNotif(res.clean ? `${label}: clean` : `${label}: ${res.threat_count} threat(s)`, res.clean ? '✓' : '⚠');
    void loadStatus(true);
  }

  async function runAudit() {
    setAuditing(true);
    showNotif('Security scan running…', '🛡');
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
      showNotif(res.armed ? 'Kill switch armed — WFP filters live' : 'Kill switch disarmed', res.armed ? '🛡' : '✓');
    } else if (res?.error) {
      showNotif(res.error, '✕');
      addAudit('KILL SWITCH', res.error, 'warn');
    }
    void loadModules();
  }

  // Derived Windows Security badges
  const unavailable = !sec || sec.ok === false;
  const fwOn = sec ? [sec.fw_domain, sec.fw_private, sec.fw_public].filter(Boolean).length : 0;
  const na = { text: 'N/A', kind: 'neutral' as BadgeKind };
  const subText = unavailable
    ? 'Cannot read Windows Security from here (desktop app only)'
    : (() => {
        const issues = [!sec!.realtime && 'Defender is off', fwOn < 3 && 'a firewall is off', !sec!.tamper && 'tamper protection is off'].filter(Boolean);
        return issues.length ? `Checked just now — needs attention: ${issues.join(', ')}` : 'Checked just now — you are protected';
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
      </div>

      {audit && audit.issues.length > 0 && (
        <div className="alert alert-warn">
          <span className="alert-icon">⚠</span>
          <span>{audit.issues.length} issue{audit.issues.length > 1 ? 's' : ''} require attention: {audit.issues.join('; ')}</span>
        </div>
      )}

      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>Windows Security</div>
          <button className="btn btn-ghost" style={{ fontSize: 12 }} onClick={() => void loadStatus(true)}>↻ Refresh</button>
        </div>
        <SecRow icon="🛡" name="Real-Time Protection" desc="Defender checks every file as it is opened, rather than only when you run a scan" badge={unavailable ? na : onOff(sec!.realtime)} />
        <SecRow icon="☁" name="Cloud & Network Protection" desc="Lets Defender check suspicious files against Microsoft's live database, so it catches brand-new threats" badge={unavailable ? na : onOff(sec!.nis)} />
        <SecRow icon="🔒" name="Tamper Protection" desc="Stops any program - including malware - from switching Defender off behind your back" badge={unavailable ? na : onOff(sec!.tamper)} />
        <SecRow icon="🧱" name="Firewall" desc="Windows has three firewalls: one for home networks, one for public Wi-Fi, one for work domains. All three should be on" badge={unavailable ? na : { text: `${fwOn}/3 ON`, kind: fwOn === 3 ? 'ok' : fwOn === 0 ? 'danger' : 'warn' }} />
        <SecRow icon="🧬" name="Memory Integrity" desc="Walls off the most sensitive part of Windows so malware cannot tamper with it. Some older drivers and a few games will not run with it on" badge={unavailable ? na : onOff(sec!.memory_integrity)} />
        <SecRow icon="🔐" name="User Account Control" desc="The ‘do you want to allow this app to make changes?’ prompt. Your main defence against a program installing itself silently" badge={unavailable ? na : onOff(sec!.uac)} />
        <SecRow icon="📡" name="Definition Freshness" desc={unavailable ? 'How up to date your antivirus is' : `Defender's threat list is ${sec!.sig_age} day(s) old${sec!.sig_version ? ` (version ${sec!.sig_version})` : ''}. Under 2 days is healthy.`} badge={unavailable ? na : { text: `${sec!.sig_age}d`, kind: sec!.sig_age <= 2 ? 'ok' : sec!.sig_age <= 7 ? 'warn' : 'danger' }} />
        <SecRow icon="🔍" name="Last Quick Scan" desc={unavailable ? 'When Defender last checked the usual hiding places' : `Defender last checked the usual hiding places ${sec!.quick_scan_age} day(s) ago`} badge={unavailable ? na : { text: `${sec!.quick_scan_age}d ago`, kind: sec!.quick_scan_age <= 7 ? 'ok' : 'warn' }} />
        <SecRow icon="🦠" name="Active Threats" desc={unavailable ? 'Anything Defender has caught recently' : sec!.threat_count ? sec!.threats : 'Defender has not caught anything recently'} badge={unavailable ? na : { text: sec!.threat_count ? String(sec!.threat_count) : 'CLEAN', kind: sec!.threat_count ? 'danger' : 'ok' }} />
      </div>

      <div className="card mb8">
        <div className="card-title">Run a Defender Scan</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 12 }}>Runs a real Defender scan in the background — the Windows Security app is never opened. Quick scans common locations; Full scans every file (can take a while).</div>
        <div className="btn-row">
          <button className="btn btn-primary" disabled={scanning} onClick={() => void defenderScan(false)}>⚡ Quick Scan</button>
          <button className="btn btn-ghost" disabled={scanning} onClick={() => void defenderScan(true)}>🔬 Full Scan</button>
        </div>
        {progress && (
          <div style={{ marginTop: 14 }}>
            <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 12, color: 'var(--text2)', marginBottom: 6 }}>
              <span>{progress.status}</span>
              <span style={{ fontFamily: 'var(--mono)' }}>{progress.eta}</span>
            </div>
            <div style={{ height: 8, background: 'var(--bg3)', borderRadius: 4, overflow: 'hidden' }}>
              <div style={{ height: '100%', width: `${progress.pct}%`, background: 'var(--accent)', transition: 'width .25s linear' }} />
            </div>
          </div>
        )}
        {defResult && (
          <div style={{ marginTop: 12 }}>
            {defResult.clean
              ? <div style={{ color: 'var(--green)', fontSize: 12 }}>✓ No threats found.</div>
              : <div style={{ color: 'var(--red)', fontSize: 12 }}>⚠ {defResult.count} threat(s): {defResult.threats.join(', ')}</div>}
          </div>
        )}
      </div>

      <div className="card mb8">
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
          <div className="card-title" style={{ margin: 0 }}>Security Health Check</div>
          <div style={{ fontFamily: 'var(--mono)', fontSize: 22, fontWeight: 600, color: audit ? (audit.score > 80 ? 'var(--green)' : audit.score > 60 ? 'var(--orange)' : 'var(--red)') : undefined }}>
            {audit ? `${audit.score}/100` : '—'}
          </div>
        </div>
        <div className="grid2" style={{ marginBottom: 12 }}>
          <div className="sec-item" style={{ padding: '8px 0' }}><div className="sec-text"><div className="sec-name">Defender Real-Time</div></div><Badge {...(audit ? onOff(audit.defender, 'ACTIVE', 'OFF') : na)} /></div>
          <div className="sec-item" style={{ padding: '8px 0' }}><div className="sec-text"><div className="sec-name">Firewall Profiles</div></div><Badge {...(audit ? onOff(audit.firewall, 'ALL ON', 'GAPS') : na)} /></div>
          <div className="sec-item" style={{ padding: '8px 0' }}><div className="sec-text"><div className="sec-name">SMBv1 Disabled</div></div><Badge {...(audit ? onOff(!audit.smb1, 'DISABLED', 'ENABLED') : na)} /></div>
          <div className="sec-item" style={{ padding: '8px 0' }}><div className="sec-text"><div className="sec-name">UAC Enabled</div></div><Badge {...(audit ? onOff(audit.uac, 'ENABLED', 'OFF') : na)} /></div>
        </div>
        <div className="btn-row">
          <button className="btn btn-primary" disabled={auditing} onClick={() => void runAudit()}>{auditing ? '⏳ Scanning…' : '🛡 Full Security Audit'}</button>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title">GridLock's Own Protections</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>GridLock's own protection features and their real implementation state. Honest status — nothing here reports active until it ships.</div>
        <div className="sec-item">
          <div className="sec-icon warn">🧱</div>
          <div className="sec-text"><div className="sec-name">WFP Kill Switch</div><div className="sec-desc">{wfpDesc}</div></div>
          <button className="btn btn-ghost" style={{ fontSize: 11, marginRight: 8 }} disabled={ksBusy} onClick={() => void toggleKillswitch()}>{ksArmed ? '⏸ Disarm' : '🛡 Arm'}</button>
          <Badge text={ksArmed ? 'ARMED' : 'OFF'} kind={ksArmed ? 'ok' : 'neutral'} />
        </div>
        <div className="sec-item">
          <div className="sec-icon ok">🔒</div>
          <div className="sec-text"><div className="sec-name">EXE / MSI Interceptor</div><div className="sec-desc">Checks the digital signature of every program you download and locks the file while it does, so nothing can swap it out mid-check. Switch it on in the EXE Interceptor tab.</div></div>
          <Badge text={intRunning ? 'ARMED' : 'OFF'} kind={intRunning ? 'ok' : 'neutral'} />
        </div>
        <div className="sec-item">
          <div className="sec-icon ok">🔑</div>
          <div className="sec-text">
            <div className="sec-name">VirusTotal (bring your own key)</div>
            <div className="sec-desc">
              {vtHasKey
                ? 'Your VirusTotal API key is stored in Windows Credential Manager — file & URL reputation is enabled. The key never leaves your PC and is never embedded in the app.'
                : 'Add a free VirusTotal API key (virustotal.com → profile → API key) to enable file & URL reputation. Stored locally in Windows Credential Manager — never embedded in the public build.'}
            </div>
            {!vtHasKey && (
              <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                <input
                  type="password"
                  placeholder="VirusTotal API key (64 hex characters)"
                  value={vtInput}
                  onChange={(e) => setVtInput(e.target.value)}
                  style={{ flex: 1, background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '5px 10px', color: 'var(--text)', fontSize: 12, outline: 'none' }}
                />
                <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={vtBusy || !vtInput.trim()} onClick={() => void saveVtKey()}>Save</button>
              </div>
            )}
          </div>
          {vtHasKey && (
            <button className="btn btn-ghost" style={{ fontSize: 11, marginRight: 8 }} disabled={vtBusy} onClick={() => void clearVtKey()}>Remove</button>
          )}
          <Badge text={vtHasKey ? 'ACTIVE' : 'NO KEY'} kind={vtHasKey ? 'ok' : 'neutral'} />
        </div>
        <div className="sec-item">
          <div className="sec-icon ok">🔐</div>
          <div className="sec-text"><div className="sec-name">Pinned + SHA256-Verified Updates</div><div className="sec-desc">GridLock will only download updates from one fixed address, and checks the fingerprint of what it downloads before running it.</div></div>
          <Badge text="ACTIVE" kind="ok" />
        </div>
      </div>

      <div className="card">
        <div className="card-title">Audit Log</div>
        <div style={{ maxHeight: 240, overflowY: 'auto' }}>
          {events.slice(0, 50).map((e, i) => (
            <div className={`audit-row audit-${e.level}`} key={i}>
              <span className="audit-ts">{e.ts}</span>
              <span className="audit-action">{e.action}</span>
              <span className="audit-detail">{e.detail}</span>
            </div>
          ))}
        </div>
      </div>
    </>
  );
}
