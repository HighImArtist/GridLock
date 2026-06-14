// React bridge over the shared audit/event bus (src/ui/audit.ts). Subscribers
// receive the full log (newest first) and re-render live as events fire.
import { useEffect, useState } from 'react';
import { onAudit, getAudit, type AuditEntry } from '../ui/audit';

export function useAudit(): readonly AuditEntry[] {
  const [entries, setEntries] = useState<readonly AuditEntry[]>(getAudit());
  useEffect(() => onAudit((e) => setEntries([...e])), []);
  return entries;
}
