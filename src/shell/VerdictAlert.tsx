// The interceptor's "we caught something" dialog. Appears over any panel when a
// download is judged suspicious or malicious: says what happened (removed,
// quarantined, or still on disk), why, and offers the one sensible next step.
import { useState } from 'react';
import { ShieldAlert } from 'lucide-react';
import { Modal } from '../components/Modal';
import { VerdictView } from '../components/VerdictView';
import { useStore } from '../ui/jobs';
import { dismissVerdict, pendingVerdicts, quarantineRev } from '../ui/verdicts';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';

export function VerdictAlert({ onNavigate }: { onNavigate: (id: string) => void }) {
  const queue = useStore(pendingVerdicts);
  const [busy, setBusy] = useState(false);
  const cur = queue[0];
  if (!cur) return null;
  const v = cur.verdict;
  const more = queue.length - 1;

  const quarantine = async () => {
    setBusy(true);
    const reason = v.reasons.filter((r) => r.tone === 'bad' || r.tone === 'warn').slice(0, 3).map((r) => r.text).join(' · ');
    const r = await invoke<{ ok: boolean; error?: string }>('quarantine_file', { path: v.path, level: v.level, reason });
    setBusy(false);
    if (r?.ok) {
      showNotif(`${v.name} moved to quarantine`, '✓');
      addAudit('QUARANTINE', `${v.name} — quarantined from the interceptor alert`, 'ok');
      quarantineRev.set((n) => n + 1);
      dismissVerdict();
    } else {
      showNotif(r?.error ?? 'Could not quarantine the file', '✕');
    }
  };

  const status = cur.outcome === 'removed_by_defender'
    ? { tone: 'ovt-ok', text: 'Microsoft Defender removed it. You can review it in Windows Security → Protection history.' }
    : cur.outcome === 'quarantined'
      ? { tone: 'ovt-ok', text: 'GridLock moved it to quarantine. It can’t run from there; restore it from the EXE Interceptor if you’re sure it’s safe.' }
      : cur.outcome === 'quarantine_failed'
        ? { tone: 'ovt-danger', text: `GridLock couldn’t quarantine it: ${cur.detail ?? 'unknown error'}. Don’t open it; delete it yourself.` }
        : { tone: 'ovt-warn', text: 'The file is still in your downloads. Don’t open it unless you trust exactly where it came from.' };

  return (
    // Keyed by file so the next queued alert remounts: focus moves into it and
    // Escape keeps working.
    <Modal
      key={v.path}
      title={<><ShieldAlert size={15} strokeWidth={1.75} color="var(--red)" aria-hidden /> {v.level === 'malicious' ? 'Dangerous file caught' : 'Suspicious download'}{more > 0 ? <span className="meta"> · {more} more</span> : null}</>}
      onClose={dismissVerdict}
      width={540}
      initialFocus="[data-verdict-default]"
    >
      <div className="ex-name">{v.name}</div>
      <VerdictView v={v} compact />
      <div className={`ex-status ${status.tone}`}>{status.text}</div>
      <div className="vd-actions">
        <button type="button" className="btn btn-quiet" onClick={() => { dismissVerdict(); onNavigate('exe'); }}>Details</button>
        {cur.outcome === 'kept' || cur.outcome === 'quarantine_failed' ? (
          <>
            <button type="button" className="btn btn-ghost" onClick={dismissVerdict}>Keep file</button>
            <button type="button" className="btn btn-danger" data-verdict-default disabled={busy} onClick={() => void quarantine()}>
              {busy ? 'Quarantining…' : 'Quarantine'}
            </button>
          </>
        ) : (
          <button type="button" className="btn btn-primary" data-verdict-default onClick={dismissVerdict}>OK</button>
        )}
      </div>
    </Modal>
  );
}
