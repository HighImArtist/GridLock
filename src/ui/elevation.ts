// Admin-elevation state for the UI. HKCU tweaks work without admin; HKLM tweaks
// (Registry Editor "Advanced", half of FPS Boost), the WFP kill switch and WDAC
// Policy Guard need it. The backend reports the real token state via
// `elevation_status`; `relaunch_as_admin` restarts the app elevated.
import { invoke } from '../ipc';

let cached: boolean | undefined;
let inflight: Promise<boolean> | undefined;

/**
 * Whether GridLock is running elevated. Cached for the session (elevation can't
 * change without a relaunch). Defaults to `true` outside Tauri / on error so the
 * browser dev preview doesn't show the admin banner.
 */
export async function isElevated(): Promise<boolean> {
  if (cached !== undefined) return cached;
  if (!inflight) {
    inflight = invoke<{ elevated: boolean }>('elevation_status').then((r) => {
      cached = r?.elevated ?? true;
      return cached;
    });
  }
  return inflight;
}

/** Synchronous read of the cached value (undefined until isElevated() resolves). */
export function elevatedNow(): boolean | undefined {
  return cached;
}

/**
 * Restart GridLock with administrator rights. On success the current process
 * exits and an elevated instance takes over, so this never really "returns"
 * when it works. Resolves false if the user declined the UAC prompt.
 */
export async function restartAsAdmin(): Promise<boolean> {
  const r = await invoke<{ ok: boolean; error?: string }>('relaunch_as_admin');
  return Boolean(r?.ok);
}

/** True if any registry key the tweak touches lives under HKLM (needs admin). */
export function tweakNeedsAdmin(keys: string[]): boolean {
  return keys.some((k) => k.startsWith('HKLM'));
}
