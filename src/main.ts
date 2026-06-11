// App entry. Vite injects the stylesheet from this import; everything else is
// explicit ES modules (no withGlobalTauri, no inline handlers).
import './styles/main.css';
import { initTitlebar } from './titlebar';
import { initRouter } from './router';
import { startMetrics, onMetrics } from './metrics';
import { confirmOK, confirmCancel } from './ui/confirm';
import { addAudit } from './ui/audit';
import { getSecurityStatus } from './security';
import { listen } from './ipc';
import type { SecurityEventPayload } from './types';

// Seed real Windows Security findings into the shared event bus at startup, so
// the Dashboard's "Recent Security Events" reflects actual posture (and any live
// Defender threat detections) the moment the app opens — not fabricated entries.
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
  initTitlebar();

  // Confirm-modal buttons (shell-level, shared across panels).
  document.getElementById('confirm-ok')?.addEventListener('click', confirmOK);
  document.getElementById('confirm-cancel')?.addEventListener('click', confirmCancel);

  // Single metrics subscription; keep the persistent titlebar readout live on
  // every panel (panels add their own gauge subscribers on top).
  await startMetrics();
  onMetrics((m) => {
    const d = document.getElementById('cpu-display');
    if (d) d.textContent = `CPU ${m.cpu}% · RAM ${m.ram}%`;
  });

  // Backend security pushes (EXE/MSI interceptor verdicts) → shared audit bus,
  // so the Dashboard event list + Security Center log update live.
  void listen<SecurityEventPayload>('security_event', (e) => {
    const { action, detail, level } = e.payload;
    addAudit(action, detail, level);
  });

  const viewport = document.getElementById('main-viewport');
  if (viewport) initRouter(viewport);

  addAudit('GRIDLOCK START', 'v2.1.0 — modular frontend online', 'ok');
  void seedSecurityEvents();
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => void boot());
} else {
  void boot();
}
