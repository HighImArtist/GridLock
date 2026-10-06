// Shared Windows Security status accessor. `get_security_status` spawns a
// PowerShell probe, so several panels asking for it at once (startup seed +
// dashboard glance + security panel) would otherwise fire redundant spawns and
// race. This caches the last result and collapses concurrent callers onto a
// single in-flight request. Pass force=true to bypass the cache (refresh button,
// post-scan re-read).
import { invoke } from './ipc';
import type { SecurityStatus } from './types';

let cached: SecurityStatus | undefined;
let fetchedAt: number | undefined;
let inflight: Promise<SecurityStatus | undefined> | null = null;
const listeners = new Set<(s: SecurityStatus) => void>();

/** Subscribe to every fresh status (e.g. the Security Center's refresh), so
 *  always-mounted UI like the sidebar badge stays current. Returns unsubscribe. */
export function onSecurityStatus(cb: (s: SecurityStatus) => void): () => void {
  listeners.add(cb);
  return () => { listeners.delete(cb); };
}

export async function getSecurityStatus(force = false): Promise<SecurityStatus | undefined> {
  if (!force && cached) return cached;
  if (!inflight) {
    inflight = invoke<SecurityStatus>('get_security_status').then((s) => {
      inflight = null;
      if (s && s.ok !== false) {
        cached = s;
        fetchedAt = Date.now();
        listeners.forEach((cb) => cb(s));
      }
      return s;
    });
  }
  return inflight;
}

/** Wall-clock ms when the cached status was read from the backend (undefined
 *  until the first successful read). Lets UI say how old a cached result is
 *  instead of claiming it was "checked just now". */
export function securityFetchedAt(): number | undefined {
  return fetchedAt;
}

/** The five posture checks shared by the Dashboard card and the sidebar badge:
 *  Defender real-time, all three firewall profiles, tamper protection, UAC and
 *  memory integrity (HVCI). Returns [passing, total]; [0, 0] when unknown. */
export function securityPosture(s: SecurityStatus | undefined): [number, number] {
  if (!s || s.ok === false) return [0, 0];
  const fwOn = [s.fw_domain, s.fw_private, s.fw_public].filter(Boolean).length;
  const checks = [s.realtime, fwOn === 3, s.tamper, s.uac, s.memory_integrity];
  return [checks.filter(Boolean).length, checks.length];
}
