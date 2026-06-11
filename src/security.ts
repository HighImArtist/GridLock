// Shared Windows Security status accessor. `get_security_status` spawns a
// PowerShell probe, so several panels asking for it at once (startup seed +
// dashboard glance + security panel) would otherwise fire redundant spawns and
// race. This caches the last result and collapses concurrent callers onto a
// single in-flight request. Pass force=true to bypass the cache (refresh button,
// post-scan re-read).
import { invoke } from './ipc';
import type { SecurityStatus } from './types';

let cached: SecurityStatus | undefined;
let inflight: Promise<SecurityStatus | undefined> | null = null;

export async function getSecurityStatus(force = false): Promise<SecurityStatus | undefined> {
  if (!force && cached) return cached;
  if (!inflight) {
    inflight = invoke<SecurityStatus>('get_security_status').then((s) => {
      inflight = null;
      if (s && s.ok !== false) cached = s;
      return s;
    });
  }
  return inflight;
}
