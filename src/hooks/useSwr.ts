// React bridge over the stale-while-revalidate cache (src/ui/cache.ts). Paints
// instantly from the last cached frame, then repaints with the live backend
// result. `refresh()` forces a re-fetch (bypassing nothing — swr always hits
// the backend; this just re-runs it, e.g. after a state-changing action).
//
// `loading` is true while a live read is in flight; `error` is true when the
// last live read failed (IPC error / not in Tauri). With no cached frame that
// leaves `data` null — panels should show `error` with a Retry instead of an
// endless "Loading…".
import { useCallback, useEffect, useRef, useState } from 'react';
import { swr } from '../ui/cache';

export function useSwr<T>(cmd: string, args?: Record<string, unknown>) {
  const [data, setData] = useState<T | null>(null);
  const [fromCache, setFromCache] = useState(true);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(false);
  // Only the latest run may write state (a slow earlier read must not clobber a
  // newer one, and nothing writes after unmount).
  const seq = useRef(0);

  const run = useCallback(() => {
    const mine = ++seq.current;
    setLoading(true);
    void swr<T>(
      cmd,
      args,
      (value, cached) => {
        if (mine !== seq.current) return;
        setData(value);
        setFromCache(cached);
        if (!cached) setError(false);
      },
      () => { if (mine === seq.current) setError(true); },
    ).finally(() => { if (mine === seq.current) setLoading(false); });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cmd, JSON.stringify(args)]);

  useEffect(() => {
    run();
    return () => { seq.current++; };
  }, [run]);

  return { data, fromCache, loading, error, refresh: run };
}
