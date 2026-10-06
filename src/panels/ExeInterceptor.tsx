// EXE Interceptor (v3). Arms/disarms the in-process Rust watcher, manual deep
// file scan (GridLock heuristics + Defender engine), WDAC Policy Guard,
// Malwarebytes read-only integration, headless Defender quick scan, and the
// VirusTotal-backed URL scanner (blind proxy — key stays in Rust). Same backend
// contract as v2; nothing here exposes a key or fabricates a verdict.
import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke, pickFile } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { useAudit } from '../hooks/useAudit';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';
import { createStore, useStore, defenderScanBusy } from '../ui/jobs';
import type { FileScan, InterceptorState, UrlScan, PolicyGuardStatus, MbStatus, MbDetections } from '../types';

const RISK = {
  LOW: { color: 'var(--green)', badge: 'badge-ok' },
  MEDIUM: { color: 'var(--orange)', badge: 'badge-warn' },
  HIGH: { color: 'var(--red)', badge: 'badge-danger' },
} as const;

// Headless quick-scan state outlives the panel (a scan runs for minutes), so
// navigating away and back can't re-enable the button mid-scan.
const glScanJob = createStore<{ running: boolean; color: string; text: string } | null>(null);

function ScanResult({ r, avLine }: { r: FileScan; avLine?: { color: string; text: string } }) {
  if (!r.ok) return <div style={{ fontSize: 12, color: 'var(--red)' }}>Scan failed: {r.error ?? 'unknown error'}</div>;
  const label = r.risk_label ?? 'LOW';
  const v = RISK[label] ?? RISK.LOW;
  const name = (r.path ?? '').split('\\').pop() ?? r.path ?? '';
  const sizeMb = r.size != null ? `${(r.size / 1048576).toFixed(2)} MB` : '—';
  const vt = r.vt_status === 'found' ? `${r.vt_malicious}/${r.vt_total} engines flagged`
    : r.vt_status === 'unknown' ? 'hash unseen'
    : r.vt_status === 'rate_limited' ? 'rate-limited (4/min)' : 'unavailable';
  return (
    <>
      <div className="flex-between">
        <div style={{ fontSize: 13, color: 'var(--text)', fontWeight: 600, wordBreak: 'break-all' }}>{name}</div>
        <span className={`sec-badge ${v.badge}`}>RISK {label} · {r.risk ?? 0}</span>
      </div>
      <div style={{ fontSize: 11, color: 'var(--text3)', marginTop: 6, wordBreak: 'break-all' }}>
        {sizeMb} · entropy {r.entropy ?? '—'} · {r.signed ? `signed: ${r.signer ?? ''}` : 'unsigned'} · VT: {vt}<br />
        sha256 {r.sha256 ?? '—'}
      </div>
      <div style={{ marginTop: 8 }}>
        {(r.findings ?? []).map((f, i) => <div key={i} style={{ fontSize: 12, color: 'var(--text2)', padding: '2px 0' }}>• {f}</div>)}
      </div>
      {avLine && <div style={{ fontSize: 12, marginTop: 8, color: avLine.color }}>{avLine.text}</div>}
    </>
  );
}

export function ExeInterceptor() {
  const events = useAudit();

  // Interceptor
  const { data: intState, refresh: refreshInt } = useSwr<InterceptorState>('interceptor_status');
  const [intBusy, setIntBusy] = useState(false);
  const running = intState?.running ?? false;
  const dirs = intState?.dirs?.length ? intState.dirs.join(' · ') : 'Downloads & Desktop';

  // Manual scan
  const [scanStatus, setScanStatus] = useState('');
  const [scan, setScan] = useState<{ r: FileScan; avLine?: { color: string; text: string } } | null>(null);

  // Policy Guard
  const { data: pgState, refresh: refreshPg } = useSwr<PolicyGuardStatus>('policy_guard_status');
  const [pgBusy, setPgBusy] = useState(false);
  const [pgMsg, setPgMsg] = useState('');
  const pgMode: PolicyGuardStatus['mode'] = pgState?.deployed ? (pgState.mode ?? 'audit') : 'none';

  // Malwarebytes
  const { data: mbState } = useSwr<MbStatus>('mb_status');
  const { data: mbDet, refresh: refreshMbDet } = useSwr<MbDetections>('mb_detections');
  const [mbMsg, setMbMsg] = useState('');
  const mbInstalled = mbState?.installed ?? false;

  // Headless Defender quick scan
  const glScan = useStore(glScanJob);
  const setGlScan = glScanJob.set;
  const defenderBusy = useStore(defenderScanBusy);

  // URL scanner
  const [url, setUrl] = useState('');
  const [urlRes, setUrlRes] = useState<UrlScan | null | 'pending' | 'unavailable'>(null);

  const announcedMb = useRef(false);
  useEffect(() => {
    if (mbDet?.ok && mbDet.detections?.length && !announcedMb.current) {
      announcedMb.current = true;
      addAudit('MALWAREBYTES', `${mbDet.detections.length} detection(s) in recent MB scans, ${mbDet.quarantine_count ?? 0} quarantined`, 'warn');
    }
  }, [mbDet]);

  const toggle = async () => {
    setIntBusy(true);
    const r = await invoke<InterceptorState>(running ? 'stop_interceptor' : 'start_interceptor');
    setIntBusy(false);
    if (!r || r.ok === false) {
      const msg = r?.error || `Could not ${running ? 'disarm' : 'arm'} the interceptor (desktop app only)`;
      showNotif(msg, '✕');
      addAudit('INTERCEPTOR ERROR', msg, 'warn');
    }
    refreshInt();
  };

  const browseScan = async () => {
    const path = await pickFile([
      { name: 'Executables & Installers', extensions: ['exe', 'msi', 'dll', 'bat', 'ps1'] },
      { name: 'All Files', extensions: ['*'] },
    ]);
    if (!path) return;
    setScanStatus('Scanning… (signature + VirusTotal + Defender engine)');
    setScan(null);
    const defenderP = invoke<{ ok: boolean; infected?: boolean; threats?: string[]; error?: string }>('defender_scan_file', { path });
    const r = await invoke<FileScan>('scan_file', { path });
    if (!r) { setScanStatus(''); return; }
    const name = path.split('\\').pop() ?? path;
    if (r.ok) {
      const lvl = r.risk_label === 'HIGH' ? 'danger' : r.risk_label === 'MEDIUM' ? 'warn' : 'ok';
      addAudit('FILE SCAN', `${name} — risk ${r.risk_label} (${r.risk})`, lvl);
    }
    setScan({ r });
    setScanStatus('Defender engine scanning…');
    const av = await defenderP;
    setScanStatus('');
    const avLine = !av?.ok
      ? { color: 'var(--text3)', text: `Defender engine: ${av?.error ?? 'unavailable'}` }
      : av.infected
        ? { color: 'var(--red)', text: `🛑 Defender engine: INFECTED — ${(av.threats ?? []).join(', ') || 'threat detected & actioned by Defender'}` }
        : { color: 'var(--green)', text: '🛡 Defender engine: clean (signature scan)' };
    setScan({ r, avLine });
    if (av?.ok) {
      addAudit('AV ENGINE', `${name} — ${av.infected ? `INFECTED: ${(av.threats ?? []).join(', ')}` : 'clean'}`, av.infected ? 'danger' : 'ok');
      if (av.infected) showNotif(`Defender flagged ${name} — threat actioned`, '🛑');
    }
  };

  const pgApply = useCallback(async (action: 'audit' | 'enforce' | 'disarm') => {
    setPgBusy(true);
    setPgMsg('Working… (builds & deploys a code-integrity policy)');
    const res = action === 'disarm'
      ? await invoke<PolicyGuardStatus>('policy_guard_disarm')
      : await invoke<PolicyGuardStatus>('policy_guard_arm', { enforce: action === 'enforce' });
    setPgBusy(false);
    setPgMsg('');
    if (res?.ok) {
      const note = res.msg ?? 'Policy Guard updated';
      showNotif(note, res.mode === 'enforce' ? '⛔' : '✓');
      addAudit('POLICY GUARD', note, res.mode === 'enforce' ? 'warn' : 'ok');
      if (res.reboot_pending) showNotif('Reboot required for the policy to take effect on this build', '⚠');
    } else if (res?.error) {
      showNotif(res.error, '✕');
      addAudit('POLICY GUARD', res.error, 'warn');
    }
    refreshPg();
  }, [refreshPg]);

  const pgEnforce = () =>
    showConfirm(
      'Enforce signed-only execution?',
      'This blocks EVERY unsigned or non-reputably-signed executable system-wide — including legitimate tools, game mods and portable apps without signatures. Run AUDIT mode first and check the CodeIntegrity event log for would-be blocks. Rollback: the Disarm button removes the policy instantly (no reboot).',
      () => void pgApply('enforce'),
    );

  const glQuickScan = async () => {
    const busy = defenderScanBusy.get();
    if (busy) { showNotif(`${busy} is already running`, '⏳'); return; }
    defenderScanBusy.set('Headless quick scan');
    setGlScan({ running: true, color: 'var(--text2)', text: 'Quick scan running headless on the Defender engine (typically 1–5 min)…' });
    addAudit('VIRUS SCAN', 'Headless quick scan started (Defender engine)', 'info');
    const r = await invoke<{ ok: boolean; threats?: string[]; clean?: boolean; msg?: string; error?: string }>('defender_scan', { full: false });
    defenderScanBusy.set(null);
    if (!r?.ok) {
      setGlScan({ running: false, color: 'var(--orange)', text: r?.msg || r?.error || 'Scan failed.' });
      addAudit('VIRUS SCAN', r?.msg ?? 'quick scan failed', 'warn');
      return;
    }
    if (r.clean) {
      setGlScan({ running: false, color: 'var(--green)', text: '✓ Quick scan finished — no threats found.' });
      showNotif('Quick virus scan: clean', '✓');
      addAudit('VIRUS SCAN', 'Quick scan finished — clean', 'ok');
    } else {
      const names = (r.threats ?? []).join(', ');
      setGlScan({ running: false, color: 'var(--red)', text: `🛑 ${r.threats?.length ?? 0} threat(s) detected & actioned by Defender: ${names}` });
      showNotif(`Virus scan: ${r.threats?.length ?? 0} threat(s) found`, '🛑');
      addAudit('VIRUS SCAN', `Quick scan: threats — ${names}`, 'danger');
    }
  };

  const mbLaunchScan = async () => {
    setMbMsg('Opening Malwarebytes…');
    const r = await invoke<{ ok: boolean; msg?: string; error?: string }>('mb_launch_scan');
    setMbMsg('');
    if (r?.ok) {
      showNotif('Malwarebytes opened — run the Threat Scan there', '🦠');
      addAudit('MALWAREBYTES', 'Threat Scan launched via Malwarebytes UI', 'ok');
    } else {
      showNotif(r?.error ?? 'Could not launch Malwarebytes', '✕');
    }
  };

  const scanURL = async () => {
    const u = url.trim();
    if (!u) { showNotif('Enter a URL', '⚠'); return; }
    setUrlRes('pending');
    const res = await invoke<UrlScan>('scan_url', { url: u });
    if (!res) { setUrlRes('unavailable'); return; }
    setUrlRes(res);
    if (res.ok === false || res.status !== 'completed') {
      addAudit('URL SCAN', `${u.substring(0, 40)} — ${res.status}`, 'warn');
    } else {
      const verdict = res.verdict ?? 'CLEAN';
      addAudit('URL SCAN', `${u.substring(0, 40)} — ${verdict}`, verdict === 'MALICIOUS' ? 'danger' : 'ok');
    }
  };

  const intEvents = events.filter((e) => /INTERCEPT|FILE SCAN/i.test(e.action)).slice(0, 30);

  return (
    <>
      <div className="page-header">
        <div className="page-title">EXE Interceptor</div>
        <div className="page-sub">Checks every program you download - who signed it, its fingerprint, and its reputation. It warns you; it does not stop you running anything.</div>
      </div>

      <div className="grid2">
        <div className="card">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
            <div className="card-title" style={{ margin: 0 }}>Real-Time Interceptor</div>
            <span className={`sec-badge ${running ? 'badge-ok' : 'badge-neutral'}`}>{running ? 'ARMED' : 'OFF'}</span>
          </div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
            Watches <span style={{ color: 'var(--text)' }}>{dirs}</span> for new <b>.exe</b> / <b>.msi</b> files. Each catch is locked
            against modification (deny-write handle) <i>while it is inspected</i>, its Authenticode signature is validated natively via <b>WinVerifyTrust</b>, then
            hashed and checked against VirusTotal. Verdicts stream to the Dashboard and the Security audit log instantly.
            <br /><span style={{ color: 'var(--text3)' }}>This is an <b>advisory inspector</b> — it flags risky downloads but does <b>not</b> stop them from running. To actually block
            unsigned code from executing, enforce <b>Policy Guard</b> (below).</span>
          </div>
          <div className="btn-row" style={{ marginTop: 14 }}>
            <button className={`btn ${running ? 'btn-danger' : 'btn-success'}`} disabled={intBusy} onClick={() => void toggle()}>
              {running ? '⏸ Disarm Interceptor' : '🛡 Arm Interceptor'}
            </button>
          </div>
        </div>

        <div className="card">
          <div className="card-title">Manual File Scan</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
            Deep-scan any file on demand: SHA256, digital signature &amp; publisher, entropy (packing indicator), PE header,
            VirusTotal reputation — plus a real <b>antivirus engine verdict</b> from Windows Defender's built-in signature scanner
            (MpCmdRun). Works on every Windows box, no third-party AV required.
          </div>
          <div className="btn-row" style={{ marginTop: 14 }}>
            <button className="btn btn-ghost" onClick={() => void browseScan()}>📂 Browse &amp; Scan…</button>
            <span style={{ fontSize: 12, color: 'var(--text3)', alignSelf: 'center' }}>{scanStatus}</span>
          </div>
          <div style={{ marginTop: 12 }}>{scan && <ScanResult r={scan.r} avLine={scan.avLine} />}</div>
        </div>
      </div>

      <div className="card" style={{ marginTop: 16 }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>PowerShell Policy Guard</div>
          <span className={`sec-badge ${pgMode === 'enforce' ? 'badge-danger' : pgMode === 'audit' ? 'badge-warn' : 'badge-neutral'}`}>
            {pgMode === 'enforce' ? 'ENFORCING' : pgMode === 'audit' ? 'AUDIT' : 'OFF'}
          </span>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          System-wide <b>signed-code-only</b> execution via Windows App Control (WDAC). SRP is deprecated since Windows 11 22H2, so
          GridLock deploys Microsoft's <i>Signed &amp; Reputable</i> code-integrity policy instead: Windows, Microsoft-signed and
          reputably-signed apps run; everything else is flagged. <b>Audit mode</b> only logs violations (CodeIntegrity event log) and
          blocks nothing — start there. <b>Enforce</b> actually blocks unsigned executables and can break legitimate unsigned apps.
          Rollback is one click (CiTool policy removal, no reboot) and the policy is unsigned, so an administrator can always delete it
          from CiPolicies\Active even without GridLock.
        </div>
        <div className="btn-row" style={{ marginTop: 14 }}>
          <button className="btn btn-ghost" disabled={pgBusy || pgMode === 'audit'} onClick={() => void pgApply('audit')}>👁 Arm (Audit)</button>
          <button className="btn btn-danger" disabled={pgBusy || pgMode === 'enforce'} onClick={pgEnforce}>⛔ Enforce</button>
          <button className="btn btn-ghost" disabled={pgBusy || !(pgMode === 'audit' || pgMode === 'enforce')} onClick={() => void pgApply('disarm')}>↩ Disarm</button>
          <span style={{ fontSize: 12, color: 'var(--text3)', alignSelf: 'center' }}>{pgMsg}</span>
        </div>
      </div>

      <div className="card" style={{ marginTop: 16 }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
          <div className="card-title" style={{ margin: 0 }}>🦠 Malwarebytes Integration</div>
          <span className={`sec-badge ${!mbInstalled ? 'badge-neutral' : mbState?.service_running ? 'badge-ok' : 'badge-warn'}`}>
            {!mbInstalled ? 'NOT FOUND' : `${mbState?.service_running ? 'ACTIVE' : 'INSTALLED (service stopped)'}${mbState?.version ? ` · v${mbState.version}` : ''}`}
          </span>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          Layered defense: the <b>EXE Interceptor</b> inspects and flags new downloads in real time (advisory — to <i>block</i> unsigned code, enforce <b>Policy Guard</b> above); <b>Quick Virus Scan</b> runs a
          full signature scan <b>headlessly inside GridLock</b> on the Windows Defender engine — no window opens, nothing extra needs to
          be installed. <b>Malwarebytes</b> is an optional third layer: GridLock reads its detection logs and quarantine inventory from
          disk (read-only), but its consumer engine has no API or CLI that other apps may drive — so scanning <i>with MB's engine</i> can
          only be started from the Malwarebytes window itself.
        </div>
        <div className="btn-row" style={{ marginTop: 14 }}>
          <button className="btn btn-primary" disabled={!!defenderBusy} onClick={() => void glQuickScan()}>{glScan?.running ? '🛡 Scanning…' : '🛡 Quick Virus Scan (headless)'}</button>
          <button className="btn btn-ghost" disabled={!mbInstalled} onClick={() => void mbLaunchScan()}>🅼 Open Malwarebytes</button>
          <button className="btn btn-ghost" disabled={!mbInstalled} onClick={() => refreshMbDet()}>🔄 Refresh MB Detections</button>
          <span style={{ fontSize: 12, color: 'var(--text3)', alignSelf: 'center' }}>{mbMsg}</span>
        </div>
        <div role="status" aria-live="polite">
          {glScan && <div style={{ marginTop: 10, fontSize: 12, color: glScan.color }}>{glScan.text}</div>}
          {!glScan?.running && defenderBusy && <div style={{ marginTop: 10, fontSize: 12, color: 'var(--text3)' }}>A Defender scan started from the Security Center is running — wait for it to finish.</div>}
        </div>
        <div style={{ marginTop: 12 }}>
          {!mbInstalled ? (
            <div style={{ fontSize: 12, color: 'var(--text3)' }}>Malwarebytes not detected — install it from malwarebytes.com to add signature-based detection to GridLock's download inspection.</div>
          ) : !mbDet?.ok ? (
            <div style={{ fontSize: 12, color: 'var(--orange)' }}>{mbDet?.error ?? 'Could not read Malwarebytes data.'}</div>
          ) : (
            <>
              <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 8 }}>
                <b>{mbDet.quarantine_count ?? 0}</b> item(s) in quarantine · parsed {mbDet.scans_parsed ?? 0} recent scan log(s)
              </div>
              {(mbDet.detections ?? []).length === 0 ? (
                <div style={{ fontSize: 12, color: 'var(--text3)' }}>No detections in recent scan logs — clean.</div>
              ) : (
                (mbDet.detections ?? []).map((t, i) => (
                  <div className="audit-row audit-warn" key={i}>
                    <span className="audit-ts">{t.when ?? ''}</span>
                    <span className="audit-action">{t.name}</span>
                    <span className="audit-detail" style={{ wordBreak: 'break-all' }}>{t.path ?? ''}</span>
                  </div>
                ))
              )}
            </>
          )}
        </div>
      </div>

      <div className="card" style={{ marginTop: 16 }}>
        <div className="card-title">🌐 URL / Website Scanner</div>
        <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10 }}>Checks a URL against VirusTotal using your saved API key — add one in Security Center to enable.</div>
        <div style={{ display: 'flex', gap: 8 }}>
          <input
            type="text" placeholder="https://example.com" aria-label="URL to check" value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') void scanURL(); }}
            style={{ flex: 1, background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: '8px 12px', color: 'var(--text)', fontFamily: 'var(--mono)', fontSize: 12, outline: 'none' }}
          />
          <button className="btn btn-primary" onClick={() => void scanURL()}>Scan URL</button>
        </div>
        {urlRes && (
          <div style={{ marginTop: 12 }}>
            {urlRes === 'pending' ? (
              <div style={{ color: 'var(--text2)', fontSize: 12 }}>Scanning via GridLock…</div>
            ) : urlRes === 'unavailable' ? (
              <div style={{ color: 'var(--text2)', fontSize: 12 }}>Scanner available in the desktop app.</div>
            ) : urlRes.ok === false || urlRes.status !== 'completed' ? (
              <div style={{ color: 'var(--orange)', fontSize: 12 }}>{urlRes.error || (urlRes.status === 'queued' ? 'Queued at VirusTotal — re-scan in a moment.' : 'Scan unavailable.')}</div>
            ) : (() => {
              const verdict = urlRes.verdict ?? 'CLEAN';
              const c = verdict === 'MALICIOUS' ? 'var(--red)' : verdict === 'SUSPICIOUS' ? 'var(--orange)' : 'var(--green)';
              return (
                <div style={{ border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-sm)', padding: 14 }}>
                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 8 }}>
                    <div style={{ wordBreak: 'break-all', fontSize: 12 }}>{url}</div>
                    <div className="sec-badge" style={{ background: `color-mix(in srgb, ${c} 13%, transparent)`, color: c, border: `0.5px solid color-mix(in srgb, ${c} 40%, transparent)` }}>{verdict}</div>
                  </div>
                  <div style={{ fontFamily: 'var(--mono)', fontSize: 11, color: 'var(--text2)', lineHeight: 1.8 }}>
                    <div style={{ color: 'var(--red)' }}>Malicious: {urlRes.malicious ?? 0}</div>
                    <div style={{ color: 'var(--orange)' }}>Suspicious: {urlRes.suspicious ?? 0}</div>
                    <div style={{ color: 'var(--green)' }}>Harmless: {urlRes.harmless ?? 0}</div>
                  </div>
                </div>
              );
            })()}
          </div>
        )}
      </div>

      <div className="card" style={{ marginTop: 16 }}>
        <div className="card-title">Interceptor Events</div>
        <div>
          {intEvents.length === 0 ? (
            <div style={{ fontSize: 12, color: 'var(--text3)', padding: '8px 0' }}>No intercepts yet — arm the interceptor, then download or drop an .exe/.msi into Downloads or Desktop.</div>
          ) : (
            intEvents.map((e, i) => (
              <div className={`audit-row audit-${e.level}`} key={i}>
                <span className="audit-ts">{e.ts}</span>
                <span className="audit-action">{e.action}</span>
                <span className="audit-detail">{e.detail}</span>
              </div>
            ))
          )}
        </div>
      </div>
    </>
  );
}
