// Single choke point for all Tauri v2 IPC. Components import from here, never
// from @tauri-apps/* directly, so the native surface stays auditable in one file.
import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen as tauriListen, type EventCallback, type UnlistenFn } from '@tauri-apps/api/event';
import { open as tauriOpenDialog } from '@tauri-apps/plugin-dialog';

// True when running inside the Tauri webview (vs. a plain browser dev preview).
export const isTauri = (): boolean => '__TAURI_INTERNALS__' in window;

/** Typed invoke wrapper. Resolves to a safe default in non-Tauri previews. */
export async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T | undefined> {
  if (!isTauri()) return undefined;
  try {
    return await tauriInvoke<T>(cmd, args);
  } catch (err) {
    console.error(`[ipc] invoke("${cmd}") failed:`, err);
    return undefined;
  }
}

/** Typed event subscription. Returns an unlisten fn (no-op outside Tauri, and
 *  on a failed subscribe — logged, never thrown, so a broken event channel
 *  can't take down the caller). */
export async function listen<T>(event: string, handler: EventCallback<T>): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  try {
    return await tauriListen<T>(event, handler);
  } catch (err) {
    console.error(`[ipc] listen("${event}") failed:`, err);
    return () => {};
  }
}

/** Native file-open dialog (single file). Resolves null if cancelled or outside Tauri. */
export async function pickFile(filters?: { name: string; extensions: string[] }[]): Promise<string | null> {
  if (!isTauri()) return null;
  const sel = await tauriOpenDialog({ multiple: false, directory: false, filters });
  return typeof sel === 'string' ? sel : null;
}
