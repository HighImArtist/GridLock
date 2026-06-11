// Confirmation modal. The OK/Cancel buttons in the shell call back into here
// via the exported handlers wired in main.ts.
let confirmCallback: (() => void) | null = null;

export function showConfirm(title: string, body: string, cb: () => void): void {
  const t = document.getElementById('confirm-title');
  const b = document.getElementById('confirm-body');
  if (t) t.textContent = title;
  if (b) b.textContent = body;
  confirmCallback = cb;
  document.getElementById('confirm-modal')?.classList.add('active');
}

export function confirmOK(): void {
  document.getElementById('confirm-modal')?.classList.remove('active');
  const cb = confirmCallback;
  confirmCallback = null;
  cb?.();
}

export function confirmCancel(): void {
  document.getElementById('confirm-modal')?.classList.remove('active');
  confirmCallback = null;
}
