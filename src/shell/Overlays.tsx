// Shell-level overlays: the transient toast and the confirm modal. Subscribes to
// the imperative notify/confirm buses so any panel can trigger them without prop
// drilling. Reuses the legacy .notif / #confirm-modal styling.
import { useEffect, useState } from 'react';
import { onNotif, type NotifPayload } from '../ui/notify';
import { onConfirmRequest, type ConfirmRequest } from '../ui/confirm';

export function Overlays() {
  const [toast, setToast] = useState<NotifPayload | null>(null);
  const [show, setShow] = useState(false);
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);

  useEffect(() => {
    let hide: number | undefined;
    const off = onNotif((n) => {
      setToast(n);
      setShow(true);
      clearTimeout(hide);
      hide = window.setTimeout(() => setShow(false), 2400);
    });
    return () => { off(); clearTimeout(hide); };
  }, []);

  useEffect(() => onConfirmRequest(setConfirm), []);

  const resolve = (ok: boolean) => {
    confirm?.resolve(ok);
    setConfirm(null);
  };

  return (
    <>
      <div className={`notif${show ? ' show' : ''}`}>
        <span>{toast?.icon ?? '✓'}</span>
        <span>{toast?.text ?? ''}</span>
      </div>

      {confirm && (
        <div
          id="confirm-modal"
          className="active"
          style={{ position: 'fixed', inset: 0, zIndex: 9999, background: 'rgba(0,0,0,0.7)', backdropFilter: 'blur(8px)', alignItems: 'center', justifyContent: 'center' }}
          onClick={(e) => { if (e.target === e.currentTarget) resolve(false); }}
        >
          <div style={{ background: 'var(--bg3)', border: '0.5px solid var(--border2)', borderRadius: 'var(--radius-lg)', padding: 28, width: 360, boxShadow: '0 24px 64px rgba(0,0,0,0.6)' }}>
            <div style={{ fontSize: 15, fontWeight: 600, marginBottom: 10, color: 'var(--text)' }}>{confirm.title}</div>
            <div style={{ fontSize: 13, color: 'var(--text2)', lineHeight: 1.5, marginBottom: 22, whiteSpace: 'pre-line' }}>{confirm.body}</div>
            <div style={{ display: 'flex', gap: 10, justifyContent: 'flex-end' }}>
              <button className="btn btn-ghost" onClick={() => resolve(false)}>Cancel</button>
              <button className="btn btn-primary" onClick={() => resolve(true)}>Confirm</button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
