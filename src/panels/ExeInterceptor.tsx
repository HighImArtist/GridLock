// EXE Interceptor. Arms/disarms the in-process Rust watcher and its
// auto-quarantine settings, the manual deep file scan (the same layered verdict
// the watcher uses), the quarantine, WDAC Policy Guard,
// Malwarebytes read-only integration, headless Defender quick scan, and the
// VirusTotal-backed URL scanner (blind proxy — key stays in Rust). Same backend
// contract as v2; nothing here exposes a key or fabricates a verdict.
import { useCallback, useEffect, useRef, useState } from 'react';
import { Archive, Ban, ExternalLink, Eye, FileLock2, FileSearch, FolderOpen, Globe, Link2, RefreshCw, RotateCcw, ScanSearch, ScrollText, ShieldCheck, Trash2, Undo2 } from 'lucide-react';
import { Switch } from '../components/Controls';
import { invoke, pickFile } from '../ipc';
import { useSwr } from '../hooks/useSwr';
import { useAudit } from '../hooks/useAudit';
import { showNotif } from '../ui/notify';
import { showConfirm } from '../ui/confirm';
import { addAudit } from '../ui/audit';
import { createStore, useStore, defenderScanBusy } from '../ui/jobs';
import { quarantineRev } from '../ui/verdicts';
import { VerdictView } from '../components/VerdictView';
import type { FileScan, FileVerdict, InterceptConfig, InterceptorState, QuarantineItem, UrlScan, PolicyGuardStatus, MbStatus, MbDetections } from '../types';

// Headless quick-scan state outlives the panel (a scan runs for minutes), so
// navigating away and back can't re-enable the button mid-scan.
const glScanJob = createStore<{ running: boolean; tone: string; text: string } | null>(null);

const AUDIT_LEVEL: Record<FileVerdict['level'], 'ok' | 'warn' | 'danger'> = { clean: 'ok', caution: 'warn', suspicious: 'danger', malicious: 'danger' };

function QuarantineCard() {
  const rev = useStore(quarantineRev);
  const { data, refresh } = useSwr<{ ok: boolean; items: QuarantineItem[] }>('quarantine_list');
  useEffect(() => { refresh(); }, [rev, refresh]);
  const items = data?.items ?? [];
  const restore = (q: QuarantineItem) => showConfirm(
    `Restore ${q.name}?`,
    `It goes back to ${q.original_path} with its download mark, so Windows SmartScreen still checks it when you open it.\n\nOnly do this if you're sure it's safe.${q.reason ? `\n\nIt was quarantined because: ${q.reason}` : ''}`,
    async () => {
      const r = await invoke<{ ok: boolean; path?: string; error?: string }>('quarantine_restore', { id: q.id });
      if (r?.ok) { showNotif(`Restored to ${r.path}`, '✓'); addAudit('QUARANTINE', `${q.name} restored by user`, 'warn'); }
      else showNotif(r?.error ?? 'Restore failed', '✕');
      quarantineRev.set((n) => n + 1);
    },
    undefined,
    { confirmLabel: 'Restore', cancelLabel: 'Keep in quarantine' },
  );
  const remove = (q: QuarantineItem) => showConfirm(
    `Delete ${q.name} permanently?`,
    'The quarantined copy is erased. This can\'t be undone.',
    async () => {
      const r = await invoke<{ ok: boolean; error?: string }>('quarantine_delete', { id: q.id });
      if (r?.ok) { showNotif(`${q.name} deleted`, '✓'); addAudit('QUARANTINE', `${q.name} deleted`, 'ok'); }
      else showNotif(r?.error ?? 'Delete failed', '✕');
      quarantineRev.set((n) => n + 1);
    },
    undefined,
    { confirmLabel: 'Delete' },
  );
  return (
    <div className="card mb8">
      <div className="card-title"><Archive aria-hidden strokeWidth={1.75} />
        Quarantine
        <span className="meta">{items.length ? `${items.length} item${items.length === 1 ? '' : 's'}` : 'empty'}</span>
      </div>
      <p className="ex-copy">Files GridLock removed are stored scrambled so they can't run. Detections Microsoft Defender removed itself are in Windows Security → Protection history.</p>
      {items.length === 0 ? (
        <div className="empty">Nothing in quarantine.</div>
      ) : items.map((q) => (
        <div className="sec-item q-row" key={q.id}>
          <div className="sec-text">
            <span className="sec-name ex-wrap">{q.name}</span>
            <span className="sec-desc ex-wrap">{new Date(q.when * 1000).toLocaleString()} · {q.original_path}{q.reason ? ` · ${q.reason}` : ''}</span>
          </div>
          <span className={`sec-badge ${q.level === 'malicious' || q.level === 'suspicious' ? 'badge-danger' : 'badge-neutral'}`}>{q.level}</span>
          <button type="button" className="btn btn-quiet" onClick={() => restore(q)}><RotateCcw size={14} strokeWidth={1.75} aria-hidden /> Restore</button>
          <button type="button" className="btn btn-quiet" onClick={() => remove(q)}><Trash2 size={14} strokeWidth={1.75} aria-hidden /> Delete</button>
        </div>
      ))}
    </div>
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
  const [scan, setScan] = useState<FileScan | null>(null);
  const [qBusy, setQBusy] = useState(false);

  // Interceptor settings
  const { data: cfg, refresh: refreshCfg } = useSwr<InterceptConfig>('interceptor_config');
  const setCfg = async (next: InterceptConfig) => {
    const r = await invoke<{ ok: boolean }>('set_interceptor_config', { config: next });
    if (!r?.ok) showNotif('Could not save the interceptor settings', '✕');
    refreshCfg();
  };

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
      { name: 'Programs, installers, scripts & archives', extensions: ['exe', 'msi', 'msix', 'dll', 'scr', 'bat', 'cmd', 'ps1', 'vbs', 'js', 'hta', 'lnk', 'jar', 'zip', 'rar', '7z', 'iso'] },
      { name: 'All Files', extensions: ['*'] },
    ]);
    if (!path) return;
    setScanStatus('Scanning… Defender engine, signature, origin, disguise checks and reputation');
    setScan(null);
    const r = await invoke<FileScan>('scan_file', { path });
    setScanStatus('');
    if (!r) return;
    setScan(r);
    if (r.ok && 'level' in r) {
      addAudit('FILE SCAN', `${r.name} — ${r.level.toUpperCase()}: ${r.headline}`, AUDIT_LEVEL[r.level]);
      if (r.level === 'malicious') showNotif(`${r.name} is malicious — quarantine it`, '⚠');
    }
  };

  const quarantineScanned = async (v: FileVerdict) => {
    setQBusy(true);
    const reason = v.reasons.filter((x) => x.tone === 'bad' || x.tone === 'warn').slice(0, 3).map((x) => x.text).join(' · ');
    const r = await invoke<{ ok: boolean; error?: string }>('quarantine_file', { path: v.path, level: v.level, reason });
    setQBusy(false);
    if (r?.ok) {
      showNotif(`${v.name} moved to quarantine`, '✓');
      addAudit('QUARANTINE', `${v.name} — quarantined after manual scan`, 'ok');
      setScan(null);
      quarantineRev.set((n) => n + 1);
    } else {
      showNotif(r?.error ?? 'Could not quarantine the file', '✕');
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

  const intEvents = events.filter((e) => /INTERCEPT|FILE SCAN|QUARANTINE/i.test(e.action)).slice(0, 30);

  return (
    <>
      <div className="page-header">
        <div className="page-title">EXE Interceptor</div>
        <div className="page-sub">Checks every new download that can run code — with Microsoft Defender, the file's origin, its signature and disguise checks — and quarantines what's dangerous.</div>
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
            Watches <b>{dirs}</b> (including folders you extract into Downloads) for programs, installers, scripts, shortcuts,
            disk images and archives. Each file is locked while it's checked: <b>Microsoft Defender</b> scans it (inside archives
            too), scripts go through the Windows script scanner (<b>AMSI</b>), and GridLock checks where it was downloaded from,
            its signature and publisher, disguised names like <code>photo.jpg.exe</code>, packers, password-protected archives
            and VirusTotal reputation.
          </p>
          <div className="sec-item">
            <div className="sec-text">
              <span className="sec-name">Quarantine malicious files automatically</span>
              <span className="sec-desc">When Defender, the script scanner or VirusTotal says it's malware. Recommended.</span>
            </div>
            <Switch checked={cfg?.quarantine_malicious ?? true} disabled={!cfg} label="Quarantine malicious files automatically"
              onChange={(on) => cfg && void setCfg({ ...cfg, quarantine_malicious: on })} />
          </div>
          <div className="sec-item">
            <div className="sec-text">
              <span className="sec-name">Strict mode: quarantine suspicious files too</span>
              <span className="sec-desc">Also removes unsigned programs from the internet that nobody vouches for. Safest for friends and family; restore anything you trust from the quarantine below.</span>
            </div>
            <Switch checked={cfg?.quarantine_suspicious ?? false} disabled={!cfg} label="Strict mode"
              onChange={(on) => cfg && void setCfg({ ...cfg, quarantine_suspicious: on })} />
          </div>
          <p className="ex-copy dim">No scanner catches everything. A suspicious verdict means "don't open this unless you trust exactly where it came from".</p>
        </div>

        <div className="card">
          <div className="card-title"><FileSearch aria-hidden strokeWidth={1.75} />
            Manual file scan
            <button type="button" className="btn btn-ghost" onClick={() => void browseScan()}>
              <FolderOpen size={14} strokeWidth={1.75} aria-hidden /> Browse and scan…
            </button>
          </div>
          <p className="ex-copy">
            Runs the same checks as the interceptor on any file: Defender engine (archives included), script scan, download
            origin, signature and publisher, disguise and structure checks, and VirusTotal reputation.
          </p>
          {scanStatus && <div className="ex-status" role="status">{scanStatus}</div>}
          {scan && (
            <div className="ex-result">
              {!scan.ok || !('level' in scan) ? (
                <div className="ex-status ovt-danger">Scan failed: {scan.error ?? 'unknown error'}</div>
              ) : (
                <>
                  <div className="flex-between">
                    <div className="ex-name">{scan.name}</div>
                    {scan.level !== 'clean' && (
                      <button type="button" className="btn btn-danger" disabled={qBusy} onClick={() => void quarantineScanned(scan)}>
                        <Archive size={14} strokeWidth={1.75} aria-hidden /> {qBusy ? 'Quarantining…' : 'Quarantine'}
                      </button>
                    )}
                  </div>
                  <VerdictView v={scan} />
                </>
              )}
            </div>
          )}
        </div>
      </div>

      <QuarantineCard />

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
          <div className="empty">No intercepts yet. Arm the interceptor, then download a program, script or archive into Downloads or Desktop.</div>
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
