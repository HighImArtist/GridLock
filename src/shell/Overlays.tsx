// Shell-level overlays: the transient toast and the confirm modal. Subscribes to
// the imperative notify/confirm buses so any panel can trigger them without prop
// drilling. The toast reuses the legacy .notif styling; the confirm dialog is the
// shared <Modal> (focus handling, Escape, outside-click cancel).
import { useEffect, useState } from 'react';
import { onNotif, type NotifPayload } from '../ui/notify';
import { onConfirmRequest, type ConfirmRequest } from '../ui/confirm';
import { Modal } from '../components/Modal';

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
      <div className={`notif${show ? ' show' : ''}`} role="status" aria-live="polite">
        <span>{toast?.icon ?? '✓'}</span>
        <span>{toast?.text ?? ''}</span>
      </div>

      {confirm && (
        // Initial focus on Cancel: every confirm guards a system change, so a
        // stray Enter must never be the thing that applies it.
        <Modal title={confirm.title} onClose={() => resolve(false)} width={380} initialFocus="[data-confirm-cancel]">
          <div style={{ fontSize: 13, color: 'var(--text2)', lineHeight: 1.5, marginBottom: 22, whiteSpace: 'pre-line' }}>{confirm.body}</div>
          <div style={{ display: 'flex', gap: 10, justifyContent: 'flex-end' }}>
            <button type="button" className="btn btn-ghost" data-confirm-cancel onClick={() => resolve(false)}>Cancel</button>
            <button type="button" className="btn btn-primary" onClick={() => resolve(true)}>Confirm</button>
          </div>
        </Modal>
      )}
    </>
  );
}
