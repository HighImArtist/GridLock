// Transient toast notification. Public API (`showNotif`) is unchanged so panels
// call it exactly as before; rendering now happens in the React <Overlays> host
// which subscribes via onNotif. Decoupled from the DOM so it survives the React
// migration.
export interface NotifPayload { text: string; icon: string; id: number }

let seq = 0;
const subscribers = new Set<(n: NotifPayload) => void>();

export function showNotif(text: string, icon = '✓'): void {
  const payload: NotifPayload = { text, icon, id: ++seq };
  subscribers.forEach((fn) => fn(payload));
}

export function onNotif(fn: (n: NotifPayload) => void): () => void {
  subscribers.add(fn);
  return () => { subscribers.delete(fn); };
}
