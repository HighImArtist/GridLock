// Inline "couldn't load" state for panels backed by useSwr: says what failed
// and offers a Retry, instead of an infinite "Loading…". A live region so screen
// readers announce it politely (role=alert is reserved for the PanelBoundary
// crash card).
export function LoadFailed({ what, onRetry, busy = false }: { what: string; onRetry: () => void; busy?: boolean }) {
  return (
    <div role="status" aria-live="polite" style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12, color: 'var(--orange)' }}>
      <span>⚠ Couldn't load {what}. The desktop backend didn't answer.</span>
      <button type="button" className="btn btn-ghost" style={{ fontSize: 11 }} disabled={busy} onClick={onRetry}>
        {busy ? 'Retrying…' : '↻ Retry'}
      </button>
    </div>
  );
}
