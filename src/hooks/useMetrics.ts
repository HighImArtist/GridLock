// React bridge over the framework-agnostic metrics bus (src/metrics.ts). One
// native IPC subscription is shared app-wide; this hook just mirrors the latest
// frame into component state and fires immediately with the cached frame.
import { useEffect, useState } from 'react';
import { onMetrics, getLatest } from '../metrics';
import type { MetricsPayload } from '../types';

export function useMetrics(): MetricsPayload | null {
  const [m, setM] = useState<MetricsPayload | null>(getLatest());
  useEffect(() => onMetrics(setM), []);
  return m;
}
