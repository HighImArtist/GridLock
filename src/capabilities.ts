// Host capability snapshot for the UI. One native, PowerShell-free source
// (capability.rs → `host_capabilities`) that lets inapplicable levers HIDE
// instead of failing: NVIDIA-only tabs, GPU overclocking, NVMe / boot-disk
// awareness (P2). Hardware is fixed for the process lifetime, so this is fetched
// once and cached for the whole session — exactly like elevation.ts.
import { useEffect, useState } from 'react';
import { invoke } from './ipc';
import type { Capabilities } from './types';

let cached: Capabilities | undefined;
let inflight: Promise<Capabilities | undefined> | undefined;

/**
 * The host capability snapshot, fetched once and memoized. Resolves `undefined`
 * outside Tauri / on IPC error / if the backend reports `ok:false` — callers
 * treat an unknown snapshot as "applies" (fail OPEN for visibility: never hide a
 * lever we can't confirm is inapplicable; the lever itself still self-degrades).
 */
export async function getCapabilities(): Promise<Capabilities | undefined> {
  if (cached !== undefined) return cached;
  if (!inflight) {
    inflight = invoke<Capabilities>('host_capabilities').then((c) => {
      if (c?.ok) cached = c;
      return cached;
    });
  }
  return inflight;
}

/** Synchronous read of the cached snapshot (undefined until first resolve). */
export function capabilitiesNow(): Capabilities | undefined {
  return cached;
}

/** React hook: `undefined` until the one-time fetch resolves, then the snapshot. */
export function useCapabilities(): Capabilities | undefined {
  const [caps, setCaps] = useState<Capabilities | undefined>(cached);
  useEffect(() => {
    if (cached !== undefined) return;
    let alive = true;
    void getCapabilities().then((c) => { if (alive) setCaps(c); });
    return () => { alive = false; };
  }, []);
  return caps;
}
