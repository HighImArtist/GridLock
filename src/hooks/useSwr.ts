// React bridge over the stale-while-revalidate cache (src/ui/cache.ts). Paints
// instantly from the last cached frame, then repaints with the live backend
// result. `refresh()` forces a re-fetch (bypassing nothing — swr always hits
// the backend; this just re-runs it, e.g. after a state-changing action).
import { useCallback, useEffect, useState } from 'react';
import { swr } from '../ui/cache';

export function useSwr<T>(cmd: string, args?: Record<string, unknown>) {
  const [data, setData] = useState<T | null>(null);
  const [fromCache, setFromCache] = useState(true);

  const run = useCallback(() => {
    void swr<T>(cmd, args, (value, cached) => {
      setData(value);
      setFromCache(cached);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cmd, JSON.stringify(args)]);

  useEffect(() => {
    run();
  }, [run]);

  return { data, fromCache, refresh: run };
}
