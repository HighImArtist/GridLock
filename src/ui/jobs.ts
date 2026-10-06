// Module-level state for long-running backend jobs (Defender scans, SFC/DISM
// repairs). Component state dies when the user navigates away mid-job, so the
// button would re-enable on return and a second run could start while the first
// is still in flight (the backend holds no lock). A store here outlives the
// panel: the job writes into it whether or not anything is mounted, and a
// remounted panel re-syncs from it via useStore.
import { useSyncExternalStore } from 'react';

export interface Store<S> {
  get: () => S;
  set: (next: S | ((prev: S) => S)) => void;
  subscribe: (cb: () => void) => () => void;
}

export function createStore<S>(initial: S): Store<S> {
  let value = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set: (next) => {
      value = typeof next === 'function' ? (next as (prev: S) => S)(value) : next;
      listeners.forEach((cb) => cb());
    },
    subscribe: (cb) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
}

/** React binding: re-renders on every store change. */
export function useStore<S>(store: Store<S>): S {
  return useSyncExternalStore(store.subscribe, store.get);
}

/** Shared lock for `defender_scan`: the Security Center and the EXE Interceptor
 *  both drive it, so one panel must not start a scan while the other's runs.
 *  Holds a label for the running scan ("Quick scan"), or null when idle. */
export const defenderScanBusy = createStore<string | null>(null);
