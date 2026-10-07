// EXE Interceptor. Arms/disarms the in-process Rust watcher, manual deep
// file scan (GridLock heuristics + Defender engine), WDAC Policy Guard,
// Malwarebytes read-only integration, headless Defender quick scan, and the
// VirusTotal-backed URL scanner (blind proxy — key stays in Rust). Same backend
// contract as v2; nothing here exposes a key or fabricates a verdict.
import { useCallback, useEffect, useRef, useState } from 'react';
import { Ban, ExternalLink, Eye, FileLock2, FileSearch, FolderOpen, Globe, Link2, RefreshCw, ScanSearch, ScrollText, ShieldCheck, Undo2 } from 'lucide-react';
import { Switch } from '../components/Controls';
import { invoke, pickFile } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { useAudit } from '../hooks/useAudit';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';
import { createStore, useStore, defenderScanBusy } from '../ui/jobs';
import type { FileScan, InterceptorState, UrlScan, PolicyGuardStatus, MbStatus, MbDetections } from '../types';

const RISK = {
  LOW: { badge: 'badge-ok' },
  MEDIUM: { badge: 'badge-warn' },
  HIGH: { badge: 'badge-danger' },
} as const;

// Headless quick-scan state outlives the panel (a scan runs for minutes), so
// navigating away and back can't re-enable the button mid-scan.
const glScanJob = createStore<{ running: boolean; tone: string; text: string } | null>(null);

function ScanResult({ r, avLine }: { r: FileScan; avLine?: { tone: string; text: string } }) {
  if (!r.ok) return <div className="ex-status ovt-danger">Scan failed: {r.error ?? 'unknown error'}</div>;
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
        <div className="ex-name">{name}</div>
        <span className={`sec-badge ${v.badge}`}>risk {label.toLowerCase()} · {r.risk ?? 0}</span>
      </div>
      <dl className="ex-facts">
        <dt>Size</dt><dd className="num">{sizeMb}</dd>
        <dt>Entropy</dt><dd className="num">{r.entropy ?? '—'}</dd>
        <dt>Signature</dt><dd>{r.signed ? `signed: ${r.signer ?? ''}` : 'unsigned'}</dd>
        <dt>VirusTotal</dt><dd>{vt}</dd>
        <dt>SHA256</dt><dd className="num ex-wrap">{r.sha256 ?? '—'}</dd>
      </dl>
      {(r.findings ?? []).length > 0 && (
        <ul className="ex-findings">
          {(r.findings ?? []).map((f, i) => <li key={i}>{f}</li>)}
        </ul>
      )}
      {avLine && <div className={`ex-status ${avLine.tone}`}>{avLine.text}</div>}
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
  const [scan, setScan] = useState<{ r: FileScan; avLine?: { tone: string; text: string } } | null>(null);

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
      ? { tone: '', text: `Defender engine: ${av?.error ?? 'unavailable'}` }
      : av.infected
        ? { tone: 'ovt-danger', text: `Defender engine: infected — ${(av.threats ?? []).join(', ') || 'threat detected & actioned by Defender'}` }
        : { tone: 'ovt-ok', text: 'Defender engine: clean (signature scan)' };
    setScan({ r, avLine });
    if (av?.ok) {
      addAudit('AV ENGINE', `${name} — ${av.infected ? `INFECTED: ${(av.threats ?? []).join(', ')}` : 'clean'}`, av.infected ? 'danger' : 'ok');
      if (av.infected) showNotif(`Defender flagged ${name} — threat actioned`, '⚠');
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
      showNotif(note, res.mode === 'enforce' ? '⚠' : '✓');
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
    if (busy) { showNotif(`${busy} is already running`, '⚠'); return; }
    defenderScanBusy.set('Headless quick scan');
    setGlScan({ running: true, tone: '', text: 'Quick scan running headless on the Defender engine (typically 1–5 min)…' });
    addAudit('VIRUS SCAN', 'Headless quick scan started (Defender engine)', 'info');
    const r = await invoke<{ ok: boolean; threats?: string[]; clean?: boolean; msg?: string; error?: string }>('defender_scan', { full: false });
    defenderScanBusy.set(null);
    if (!r?.ok) {
      setGlScan({ running: false, tone: 'ovt-warn', text: r?.msg || r?.error || 'Scan failed.' });
      addAudit('VIRUS SCAN', r?.msg ?? 'quick scan failed', 'warn');
      return;
    }
    if (r.clean) {
      setGlScan({ running: false, tone: 'ovt-ok', text: 'Quick scan finished: no threats found.' });
      showNotif('Quick virus scan: clean', '✓');
      addAudit('VIRUS SCAN', 'Quick scan finished — clean', 'ok');
    } else {
      const names = (r.threats ?? []).join(', ');
      setGlScan({ running: false, tone: 'ovt-danger', text: `${r.threats?.length ?? 0} threat(s) detected & actioned by Defender: ${names}` });
      showNotif(`Virus scan: ${r.threats?.length ?? 0} threat(s) found`, '⚠');
      addAudit('VIRUS SCAN', `Quick scan: threats — ${names}`, 'danger');
    }
  };

  const mbLaunchScan = async () => {
    setMbMsg('Opening Malwarebytes…');
    const r = await invoke<{ ok: boolean; msg?: string; error?: string }>('mb_launch_scan');
    setMbMsg('');
    if (r?.ok) {
      showNotif('Malwarebytes opened — run the Threat Scan there', '✓');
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
        <div className="page-sub">Inspects downloaded programs (signer, fingerprint, reputation). It warns; it does not block.</div>
      </div>

      <div className="grid2 mb8">
        <div className="card">
          <div className="card-title"><ShieldCheck aria-hidden strokeWidth={1.75} />
            Real-time interceptor
            <div className="card-actions">
              <span className={`sec-badge ${running ? 'badge-ok' : 'badge-neutral'}`}>{running ? 'armed' : 'off'}</span>
              <Switch checked={running} disabled={intBusy} label="Real-time interceptor" onChange={() => void toggle()} />
            </div>
          </div>
          <p className="ex-copy">
            Watches <b>{dirs}</b> for new <code>.exe</code> / <code>.msi</code> files. Each catch is locked against writes while it is
            inspected, its Authenticode signature is validated with <b>WinVerifyTrust</b>, then it is hashed and checked against
            VirusTotal. Verdicts stream to the Dashboard and the audit log.
          </p>
          <p className="ex-copy dim">Advisory only: it flags risky downloads but does not stop them running. To block unsigned code, enforce Policy Guard.</p>
        </div>

        <div className="card">
          <div className="card-title"><FileSearch aria-hidden strokeWidth={1.75} />
            Manual file scan
            <button type="button" className="btn btn-ghost" onClick={() => void browseScan()}>
              <FolderOpen size={14} strokeWidth={1.75} aria-hidden /> Browse and scan…
            </button>
          </div>
          <p className="ex-copy">
            SHA256, signature and publisher, entropy, PE header and VirusTotal reputation, plus an antivirus verdict from
            Defender's built-in scanner (MpCmdRun). No third-party AV required.
          </p>
          {scanStatus && <div className="ex-status" role="status">{scanStatus}</div>}
          {scan && <div className="ex-result"><ScanResult r={scan.r} avLine={scan.avLine} /></div>}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title"><FileLock2 aria-hidden strokeWidth={1.75} />
          Policy Guard (WDAC)
          <div className="card-actions">
            {pgMsg && <span className="meta">{pgMsg}</span>}
            <span className={`sec-badge ${pgMode === 'enforce' ? 'badge-danger' : pgMode === 'audit' ? 'badge-warn' : 'badge-neutral'}`}>
              {pgMode === 'enforce' ? 'enforcing' : pgMode === 'audit' ? 'audit' : 'off'}
            </span>
          </div>
        </div>
        <p className="ex-copy">
          System-wide signed-code-only execution via Windows App Control. GridLock deploys Microsoft's <i>Signed and Reputable</i>{' '}
          code-integrity policy (SRP is deprecated since Windows 11 22H2). <b>Audit</b> only logs would-be blocks to the CodeIntegrity
          event log; start there. <b>Enforce</b> blocks unsigned executables and can break legitimate unsigned apps. Rollback is one
          click (CiTool, no reboot), and the policy is unsigned so an administrator can always delete it from CiPolicies\Active.
        </p>
        <div className="btn-row">
          <button type="button" className="btn btn-ghost" disabled={pgBusy || pgMode === 'audit'} onClick={() => void pgApply('audit')}>
            <Eye size={14} strokeWidth={1.75} aria-hidden /> Arm in audit mode
          </button>
          <button type="button" className="btn btn-danger" disabled={pgBusy || pgMode === 'enforce'} onClick={pgEnforce}>
            <Ban size={14} strokeWidth={1.75} aria-hidden /> Enforce
          </button>
          <button type="button" className="btn btn-quiet" disabled={pgBusy || !(pgMode === 'audit' || pgMode === 'enforce')} onClick={() => void pgApply('disarm')}>
            <Undo2 size={14} strokeWidth={1.75} aria-hidden /> Disarm
          </button>
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title"><ScanSearch aria-hidden strokeWidth={1.75} />
          Virus scan and Malwarebytes
          <span className={`meta sec-badge ${!mbInstalled ? 'badge-neutral' : mbState?.service_running ? 'badge-ok' : 'badge-warn'}`}>
            {!mbInstalled ? 'malwarebytes not found' : `malwarebytes ${mbState?.service_running ? 'active' : 'installed, service stopped'}${mbState?.version ? ` · v${mbState.version}` : ''}`}
          </span>
        </div>
        <p className="ex-copy">
          The quick virus scan runs a signature scan headlessly on the Windows Defender engine; no window opens. Malwarebytes is an
          optional extra layer: GridLock reads its detection logs and quarantine from disk (read-only), but its consumer engine has
          no API, so its scans can only be started from the Malwarebytes window.
        </p>
        <div className="btn-row">
          <button type="button" className="btn btn-primary" disabled={!!defenderBusy} onClick={() => void glQuickScan()}>
            <ShieldCheck size={14} strokeWidth={1.75} aria-hidden /> {glScan?.running ? 'Scanning…' : 'Quick virus scan'}
          </button>
          <button type="button" className="btn btn-ghost" disabled={!mbInstalled} onClick={() => void mbLaunchScan()}>
            <ExternalLink size={14} strokeWidth={1.75} aria-hidden /> Open Malwarebytes
          </button>
          <button type="button" className="btn btn-quiet" disabled={!mbInstalled} onClick={() => refreshMbDet()}>
            <RefreshCw size={14} strokeWidth={1.75} aria-hidden /> Refresh detections
          </button>
          {mbMsg && <span className="ex-status">{mbMsg}</span>}
        </div>
        <div role="status" aria-live="polite">
          {glScan && <div className={`ex-status ${glScan.tone}`}>{glScan.text}</div>}
          {!glScan?.running && defenderBusy && <div className="ex-status">A Defender scan started from the Security Center is running. Wait for it to finish.</div>}
        </div>
        <div className="ex-mb">
          {!mbInstalled ? (
            <div className="ex-status">Malwarebytes not detected. Install it from malwarebytes.com to add its detections here.</div>
          ) : !mbDet?.ok ? (
            <div className="ex-status ovt-warn">{mbDet?.error ?? 'Could not read Malwarebytes data.'}</div>
          ) : (
            <>
              <div className="ex-status">
                <span className="num">{mbDet.quarantine_count ?? 0}</span> item(s) in quarantine · parsed <span className="num">{mbDet.scans_parsed ?? 0}</span> recent scan log(s)
              </div>
              {(mbDet.detections ?? []).length === 0 ? (
                <div className="ex-status">No detections in recent scan logs.</div>
              ) : (
                (mbDet.detections ?? []).map((t, i) => (
                  <div className="audit-row audit-warn" key={i}>
                    <span className="audit-ts">{t.when ?? ''}</span>
                    <span className="audit-action" title={t.name}>{t.name}</span>
                    <span className="audit-detail">{t.path ?? ''}</span>
                  </div>
                ))
              )}
            </>
          )}
        </div>
      </div>

      <div className="card mb8">
        <div className="card-title"><Link2 aria-hidden strokeWidth={1.75} />
          URL scanner
          <span className="meta">VirusTotal · key set in Security Center</span>
        </div>
        <div className="ex-url">
          <input
            type="text" placeholder="https://example.com" aria-label="URL to check" value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') void scanURL(); }}
          />
          <button type="button" className="btn btn-ghost" onClick={() => void scanURL()}>
            <Globe size={14} strokeWidth={1.75} aria-hidden /> Scan URL
          </button>
        </div>
        {urlRes && (
          <div className="ex-result">
            {urlRes === 'pending' ? (
              <div className="ex-status" role="status">Scanning via GridLock…</div>
            ) : urlRes === 'unavailable' ? (
              <div className="ex-status">Scanner available in the desktop app.</div>
            ) : urlRes.ok === false || urlRes.status !== 'completed' ? (
              <div className="ex-status ovt-warn">{urlRes.error || (urlRes.status === 'queued' ? 'Queued at VirusTotal. Re-scan in a moment.' : 'Scan unavailable.')}</div>
            ) : (() => {
              const verdict = urlRes.verdict ?? 'CLEAN';
              const b = verdict === 'MALICIOUS' ? 'badge-danger' : verdict === 'SUSPICIOUS' ? 'badge-warn' : 'badge-ok';
              return (
                <>
                  <div className="flex-between">
                    <code className="ex-wrap">{url}</code>
                    <span className={`sec-badge ${b}`}>{verdict.toLowerCase()}</span>
                  </div>
                  <div className="ex-counts num">
                    <span>malicious <b className="ovt-danger">{urlRes.malicious ?? 0}</b></span>
                    <span>suspicious <b className="ovt-warn">{urlRes.suspicious ?? 0}</b></span>
                    <span>harmless <b className="ovt-ok">{urlRes.harmless ?? 0}</b></span>
                  </div>
                </>
              );
            })()}
          </div>
        )}
      </div>

      <div className="card">
        <div className="card-title"><ScrollText aria-hidden strokeWidth={1.75} />
          Interceptor events
          {intEvents.length > 0 && <span className="meta">{intEvents.length}</span>}
        </div>
        {intEvents.length === 0 ? (
          <div className="empty">No intercepts yet. Arm the interceptor, then download or drop an .exe or .msi into Downloads or Desktop.</div>
        ) : (
          intEvents.map((e, i) => (
            <div className={`audit-row audit-${e.level}`} key={i}>
              <span className="audit-ts">{e.ts}</span>
              <span className="audit-action" title={e.action}>{e.action}</span>
              <span className="audit-detail">{e.detail}</span>
            </div>
          ))
        )}
      </div>
    </>
  );
}
