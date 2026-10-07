// Stale-while-revalidate cache for panel loaders. Slow reads (nvidia-smi /
// PowerShell / display enumeration) paint instantly from the last known result
// (sessionStorage — survives panel switches, dies with the app), then refresh
// from the backend and repaint with live data. Actions that change state should
// re-run their loader so the fresh result overwrites the cache.
import { invoke } from '../ipc';

const PREFIX = 'gl-cache:';

const keyFor = (cmd: string, args?: Record<string, unknown>) =>
  `${PREFIX}${cmd}:${args ? JSON.stringify(args) : ''}`;

function getCached<T>(cmd: string, args?: Record<string, unknown>): T | null {
  try {
    const raw = sessionStorage.getItem(keyFor(cmd, args));
    return raw ? (JSON.parse(raw) as T) : null;
  } catch {
    return null;
  }
}

function setCached(cmd: string, args: Record<string, unknown> | undefined, value: unknown): void {
  try {
    sessionStorage.setItem(keyFor(cmd, args), JSON.stringify(value));
  } catch { /* quota — caching is best-effort */ }
}

/// Invoke with cache: `onData` fires immediately with the cached result (if
/// any), then again with the live result. `fromCache` lets callers show a
/// subtle "refreshing…" state if they care. `onError` fires when the live
/// read fails (IPC error / not running in Tauri) — the cached frame, if any,
/// stays on screen, but callers can now say the refresh failed instead of
/// spinning forever. Resolves true when live data arrived.
export async function swr<T>(
  cmd: string,
  args: Record<string, unknown> | undefined,
  onData: (value: T, fromCache: boolean) => void,
  onError?: (hadCache: boolean) => void,
): Promise<boolean> {
  const cached = getCached<T>(cmd, args);
  if (cached !== null) onData(cached, true);
  const fresh = await invoke<T>(cmd, args);
  if (fresh !== null && fresh !== undefined) {
    setCached(cmd, args, fresh);
    onData(fresh, false);
    return true;
  }
  onError?.(cached !== null);
  return false;
}
