// One native subscription to the Rust `metrics` push event, fanned out to any
// number of UI subscribers. Avoids each panel opening its own IPC listener and
// lets a freshly-mounted component render immediately from the cached frame.
import { listen, invoke } from './ipc';
import type { MetricsPayload } from './types';

let latest: MetricsPayload | null = null;
const subscribers = new Set<(m: MetricsPayload) => void>();

export function getLatest(): MetricsPayload | null {
  return latest;
}

/** Register a render callback. Fires immediately with the last frame if present. */
export function onMetrics(fn: (m: MetricsPayload) => void): () => void {
  subscribers.add(fn);
  if (latest) fn(latest);
  return () => subscribers.delete(fn);
}

/** Open the single backend subscription. Call once at startup. */
export async function startMetrics(): Promise<void> {
  await listen<MetricsPayload>('metrics', (e) => {
    latest = e.payload;
    subscribers.forEach((fn) => fn(latest!));
  });

  // Tell the backend to throttle its push cadence when the window isn't visible
  // (minimised to tray, hidden, or unfocused). 250ms when active → 1000ms idle.
  let active = !document.hidden;
  const report = (next: boolean) => {
    if (next === active) return;
    active = next;
    void invoke('set_metrics_active', { active });
  };
  document.addEventListener('visibilitychange', () => report(!document.hidden));
  window.addEventListener('focus', () => report(true));
  window.addEventListener('blur', () => report(false));
  void invoke('set_metrics_active', { active }); // sync initial state
}
