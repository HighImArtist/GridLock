// Interceptor verdicts that need the user's attention (suspicious/malicious).
// Filled by the `intercept_verdict` listener in main.tsx whether or not any
// panel is mounted; the shell's <VerdictAlert> shows the oldest one first.
import { createStore } from './jobs';
import type { InterceptVerdict } from '../types';

export const pendingVerdicts = createStore<InterceptVerdict[]>([]);

export function pushVerdict(v: InterceptVerdict): void {
  if (v.verdict.level !== 'suspicious' && v.verdict.level !== 'malicious') return;
  pendingVerdicts.set((q) => [...q.filter((x) => x.verdict.path !== v.verdict.path), v].slice(-10));
}

export function dismissVerdict(): void {
  pendingVerdicts.set((q) => q.slice(1));
}

/** Bumped whenever the quarantine changes so open lists refresh. */
export const quarantineRev = createStore(0);
