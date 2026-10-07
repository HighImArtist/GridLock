// App entry (React). Boots the framework-agnostic services exactly as the v2
// main.ts did — one metrics subscription, the security_event → audit bridge, and
// the real Windows-Security seed — then mounts the React shell into #root.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/main.css';
import './styles/flags.css';
import { App } from './App';
import { initTheme } from './theme';
import { startMetrics } from './metrics';
import { addAudit } from './ui/audit';
import { pushVerdict, quarantineRev } from './ui/verdicts';
import type { InterceptVerdict } from './types';
import { getSecurityStatus } from './security';
import { listen } from './ipc';
import type { SecurityEventPayload } from './types';

// Seed real Windows Security findings into the shared event bus at startup, so
// the Dashboard's "Recent Security Events" reflects actual posture the moment the
// app opens — not fabricated entries.
async function seedSecurityEvents(): Promise<void> {
  const s = await getSecurityStatus();
  if (!s || s.ok === false) return;
  const fwOn = [s.fw_domain, s.fw_private, s.fw_public].filter(Boolean).length;
  if (s.threat_count > 0) addAudit('DEFENDER THREAT', s.threats, 'danger');
  addAudit(
    'MONITORING',
    `Defender ${s.realtime ? 'active' : 'OFF'} · firewall ${fwOn}/3 · tamper ${s.tamper ? 'on' : 'off'}`,
    s.realtime && fwOn === 3 ? 'ok' : 'warn',
  );
}

async function boot() {
  // Apply the saved accent theme before first paint so there's no colour flash.
  // Best-effort: a theme failure must not stop the app rendering.
  try { initTheme(); } catch (err) { console.error('[boot] initTheme failed:', err); }

  // Render FIRST. The backend subscriptions below are async and can fail; the
  // UI must never hang on a blank window waiting for them (metrics consumers
  // already render "—" until the first frame arrives).
  // ponytail: EULA gate (S12) DISABLED by Con's order 2026-07-11 — render <App/>
  // directly. eula.rs + shell/EulaGate.tsx stay intact; to re-enable, wrap <App/>
  // in <EulaGate> again (import { EulaGate } from './shell/EulaGate').
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );

  // Single metrics subscription (titlebar + every panel subscribe on top via hooks).
  try { await startMetrics(); } catch (err) { console.error('[boot] startMetrics failed:', err); }

  // Backend security pushes (EXE/MSI interceptor verdicts) → shared audit bus.
  void listen<SecurityEventPayload>('security_event', (e) => {
    const { action, detail, level } = e.payload;
    addAudit(action, detail, level);
  });
  // Interceptor verdicts that need a decision → the shell's alert dialog.
  void listen<InterceptVerdict>('intercept_verdict', (e) => {
    pushVerdict(e.payload);
    if (e.payload.outcome !== 'kept') quarantineRev.set((n) => n + 1);
  });

  addAudit('GRIDLOCK START', `v${__APP_VERSION__} Beta — React frontend online`, 'ok');
  void seedSecurityEvents();
}

void boot();
