// Shared audit/event bus. Any panel appends real events (security scans, process
// kills, URL/Defender scans, and — once they ship — the EXE interceptor + WFP
// kill switch). Subscribers (Security Center audit log, Dashboard "Recent
// Security Events") are notified live, so every view updates the instant an
// event triggers. This is the single source of truth for security events — no
// panel fabricates them.
export type Level = 'info' | 'ok' | 'warn' | 'danger';
export interface AuditEntry { ts: string; action: string; detail: string; level: Level; }

const log: AuditEntry[] = [];
const subscribers = new Set<(entries: AuditEntry[]) => void>();

export function addAudit(action: string, detail: string, level: Level = 'info'): void {
  log.unshift({ ts: new Date().toLocaleTimeString(), action, detail, level });
  if (log.length > 200) log.pop();
  subscribers.forEach((fn) => fn(log));
}

/** Subscribe to the event stream. Fires immediately with the current log; returns an unsubscribe fn. */
export function onAudit(fn: (entries: AuditEntry[]) => void): () => void {
  subscribers.add(fn);
  fn(log);
  return () => { subscribers.delete(fn); };
}

/** Current log snapshot (newest first). */
export function getAudit(): readonly AuditEntry[] {
  return log;
}

/** Render the newest entries into the Security Center's #audit-log-list. */
export function renderAudit(): void {
  const el = document.getElementById('audit-log-list');
  if (!el) return;
  el.innerHTML = log.slice(0, 50).map((e) => `
    <div class="audit-row audit-${e.level}">
      <span class="audit-ts">${e.ts}</span>
      <span class="audit-action">${e.action}</span>
      <span class="audit-detail">${e.detail}</span>
    </div>`).join('');
}
