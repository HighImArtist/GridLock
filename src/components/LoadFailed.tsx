// Inline "couldn't load" state for panels backed by useSwr: says what failed
// and offers a Retry, instead of an infinite "Loading…". A live region so screen
// readers announce it politely (role=alert is reserved for the PanelBoundary
// crash card).
import { AlertTriangle, RotateCw } from 'lucide-react';

export function LoadFailed({ what, onRetry, busy = false }: { what: string; onRetry: () => void; busy?: boolean }) {
  return (
    <div role="status" aria-live="polite" className="alert alert-warn load-failed">
      <span className="alert-icon"><AlertTriangle size={16} strokeWidth={1.75} aria-hidden /></span>
      <div>Couldn't load {what}. The desktop backend didn't answer.</div>
      <button type="button" className="btn btn-ghost" disabled={busy} onClick={onRetry}>
        <RotateCw size={14} strokeWidth={1.75} aria-hidden /> {busy ? 'Retrying…' : 'Retry'}
      </button>
    </div>
  );
}
