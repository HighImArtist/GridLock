// Shared VPN tunnel / kill-switch status. `killswitch_status` is the one honest
// source for "is a tunnel up" (it enumerates WireGuard/Wintun adapters), and the
// titlebar pill, Dashboard card, VPN Manager and Security Center all show it.
// Same shape as security.ts: one cached value, listeners, and a single in-flight
// request — plus a ~10s poll that runs only while something is subscribed, so a
// tunnel dropping (or coming up outside GridLock) reaches every view.
import { useCallback, useEffect, useState } from 'react';
import { invoke } from './ipc';
import type { KillswitchStatus } from './types';

const POLL_MS = 10_000;

let cached: KillswitchStatus | undefined;
let inflight: Promise<KillswitchStatus | undefined> | null = null;
let timer: number | undefined;
const listeners = new Set<(s: KillswitchStatus | undefined) => void>();

function publish(s: KillswitchStatus | undefined) {
  cached = s;
  listeners.forEach((cb) => cb(s));
}

/** Fetch a fresh status (concurrent callers share one request) and push it to
 *  every subscriber. Call after connect / disconnect / arm so all views agree.
 *  An IPC failure or `ok:false` publishes `undefined` — "unknown", not "off". */
export function refreshKillswitch(): Promise<KillswitchStatus | undefined> {
  if (!inflight) {
    inflight = invoke<KillswitchStatus>('killswitch_status').then((s) => {
      inflight = null;
      const next = s && s.ok !== false ? s : undefined;
      publish(next);
      return next;
    });
  }
  return inflight;
}

function subscribe(cb: (s: KillswitchStatus | undefined) => void): () => void {
  listeners.add(cb);
  if (listeners.size === 1) {
    void refreshKillswitch();
    timer = window.setInterval(() => void refreshKillswitch(), POLL_MS);
  }
  return () => {
    listeners.delete(cb);
    if (listeners.size === 0) { clearInterval(timer); timer = undefined; }
  };
}

/** React hook: the latest status (`undefined` while unknown) and a refresh fn. */
export function useKillswitchStatus(): { status: KillswitchStatus | undefined; refresh: () => Promise<KillswitchStatus | undefined> } {
  const [status, setStatus] = useState<KillswitchStatus | undefined>(cached);
  useEffect(() => subscribe(setStatus), []);
  const refresh = useCallback(() => refreshKillswitch(), []);
  return { status, refresh };
}
