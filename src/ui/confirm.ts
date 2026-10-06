// Confirmation modal. Public API (`showConfirm`) is unchanged so panels call it
// exactly as before; the modal is now rendered by the React <Overlays> host,
// which subscribes via onConfirmRequest and reports the user's choice back.
export interface ConfirmRequest {
  id: number;
  title: string;
  body: string;
  confirmLabel?: string;
  cancelLabel?: string;
  /** Auto-cancel after this many ms (for prompts the backend times out too). */
  timeoutMs?: number;
  resolve: (ok: boolean) => void;
}

export interface ConfirmOptions {
  confirmLabel?: string;
  cancelLabel?: string;
  timeoutMs?: number;
}

let seq = 0;
const subscribers = new Set<(r: ConfirmRequest) => void>();

export function showConfirm(title: string, body: string, cb: () => void, onCancel?: () => void, opts: ConfirmOptions = {}): void {
  const req: ConfirmRequest = {
    id: ++seq,
    title,
    body,
    ...opts,
    resolve: (ok) => { if (ok) cb(); else onCancel?.(); },
  };
  subscribers.forEach((fn) => fn(req));
}

export function onConfirmRequest(fn: (r: ConfirmRequest) => void): () => void {
  subscribers.add(fn);
  return () => { subscribers.delete(fn); };
}
