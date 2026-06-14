// System Tweaks (v3). Chris-Titus-style curated switches in three risk tiers
// (Safe · Advanced · Caution) plus a winget App Installer. Registry tweaks use
// the shared <TweakRows> (real allowlisted writes + live badges); service/task/
// powercfg switches go through the fixed-allowlist tweak_action; apps install via
// winget_install. Nothing touches TPM/Secure Boot/VBS/HVCI/kernel drivers.
import { useState } from 'react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';

type Tab = 'safe' | 'advanced' | 'caution' | 'apps';

const SAFE: RegTweak[] = [
  { id: 'tw-ext', name: 'Show file extensions', desc: 'Explorer shows ".exe/.pdf/.docx" on every file — the single best anti-phishing tweak ("invoice.pdf.exe" stops hiding).', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'HideFileExt', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'tw-adid', name: 'Disable advertising ID', desc: 'Stops apps reading your per-user ad-tracking identifier. No functional downside — ads just lose cross-app profiling.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo', value_name: 'Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-suggest', name: 'Disable Start menu & lock-screen suggestions', desc: 'Kills "suggested apps" and promoted content from the Start menu and lock screen (Content Delivery Manager).', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SystemPaneSuggestionsEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SubscribedContent-338388Enabled', value: '0', kind: 'dword' }, { key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SoftLandingEnabled', value: '0', kind: 'dword' }], also_off: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SubscribedContent-338388Enabled', value: '1', kind: 'dword' }, { key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SoftLandingEnabled', value: '1', kind: 'dword' }] },
  { id: 'tw-tailored', name: 'Disable tailored experiences', desc: 'Windows stops using your diagnostic data to personalize tips, ads and recommendations.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Privacy', value_name: 'TailoredExperiencesWithDiagnosticDataEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-feedback', name: 'Disable feedback requests', desc: 'Windows stops popping "How likely are you to recommend…" survey notifications.', key: 'HKCU:\\Software\\Microsoft\\Siuf\\Rules', value_name: 'NumberOfSIUFInPeriod', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-bing', name: 'Disable Bing / web suggestions in Start search', desc: 'Start-menu search stays local — no web results, no Bing round-trips, noticeably snappier search box.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer', value_name: 'DisableSearchBoxSuggestions', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'tw-sticky', name: 'Disable Sticky Keys shortcut popup', desc: 'Pressing Shift 5× mid-game no longer opens the Sticky Keys dialog (accessibility feature stays available in Settings).', key: 'HKCU:\\Control Panel\\Accessibility\\StickyKeys', value_name: 'Flags', on: { value: '506', kind: 'string' }, off: { value: '510', kind: 'string' } },
  { id: 'tw-endtask', name: 'Taskbar right-click "End task" (Win11)', desc: 'Adds an End task entry to taskbar right-click — kill a hung app without opening Task Manager.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\TaskbarDeveloperSettings', value_name: 'TaskbarEndTask', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-verbose', name: 'Verbose startup / shutdown status', desc: 'Logon screens say exactly what Windows is doing ("Applying group policy…") instead of a generic spinner — great for diagnosing slow boots.', key: 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System', value_name: 'verbosestatus', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const ADVANCED: RegTweak[] = [
  { id: 'tw-telemetry', name: 'Diagnostic data: minimum', desc: 'Caps telemetry at the lowest level the OS allows. On Home/Pro Windows still enforces "Required" — this stops all optional diagnostic data.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection', value_name: 'AllowTelemetry', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-activity', name: 'Disable activity history collection & upload', desc: 'Stops Windows recording your app/document timeline and syncing it to Microsoft. Timeline/"Resume" features stop populating.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'PublishUserActivities', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'UploadUserActivities', value: '0', kind: 'dword' }], also_off: [{ key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'UploadUserActivities', value: '1', kind: 'dword' }] },
  { id: 'tw-location', name: 'Disable location services (system-wide)', desc: 'Policy-blocks the location platform for every app and user. Maps, weather and "find my device" lose location.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\LocationAndSensors', value_name: 'DisableLocation', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-cortana', name: 'Disable Cortana', desc: 'Policy-disables the Cortana assistant integration in search. Plain Windows search keeps working.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Search', value_name: 'AllowCortana', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-websearch', name: 'Disable web results in Windows Search', desc: 'Machine-wide policy version of the Bing toggle — search indexes only local files, apps and settings.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Search', value_name: 'ConnectedSearchUseWeb', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-onedrive', name: 'Block OneDrive file sync', desc: 'Policy-stops OneDrive syncing entirely. Use only if you don’t rely on OneDrive backup — files stay local, nothing is deleted.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\OneDrive', value_name: 'DisableFileSyncNGSC', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'tw-recall', name: 'Disable Windows Recall (24H2 Copilot+)', desc: 'Policy-blocks the Recall feature from saving periodic screen snapshots for AI search. No effect on machines without Copilot+ Recall.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\WindowsAI', value_name: 'DisableAIDataAnalysis', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-werr', name: 'Disable Windows Error Reporting uploads', desc: 'Crash reports stay local instead of being sent to Microsoft. Local Event Viewer / minidump diagnostics are unaffected.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Error Reporting', value_name: 'Disabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-powerthrottle', name: 'Disable Power Throttling', desc: 'Stops Windows down-clocking background processes to save power. Slightly higher idle power draw; snappier background tasks. Mostly relevant on laptops.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Power\\PowerThrottling', value_name: 'PowerThrottlingOff', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-longpaths', name: 'Enable Win32 long paths (>260 chars)', desc: 'Lets modern apps use file paths longer than 260 characters — fixes "path too long" errors in dev tools and deep folder trees.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\FileSystem', value_name: 'LongPathsEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const CAUTION: RegTweak[] = [
  { id: 'tw-lockscreen', name: 'Disable lock screen', desc: 'Boots straight to the password prompt, skipping the lock-screen wallpaper. You lose lock-screen notifications and Spotlight.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Personalization', value_name: 'NoLockScreen', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-wunotify', name: 'Windows Update: notify before download', desc: 'Updates wait for your approval instead of auto-downloading (AUOptions=2). Disable restores auto-download+install (4). CAUTION: delaying security patches is a real risk — approve them promptly.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU', value_name: 'AUOptions', on: { value: '2', kind: 'dword' }, off: { value: '4', kind: 'dword' } },
  { id: 'tw-bgapps', name: 'Disable background apps (Win10)', desc: 'Blocks Store apps from running in the background. Saves RAM/CPU, but breaks their live tiles and push notifications (Mail, Calendar…). Win11 manages this per-app instead.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\BackgroundAccessApplications', value_name: 'GlobalUserDisabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const ACTIONS: { tab: Tab; on: string; off: string; name: string; desc: string }[] = [
  { tab: 'safe', on: 'temp_clean', off: '', name: 'Clean temp files now', desc: 'Empties the user and system temp folders (files in use are skipped). Safe to run any time.' },
  { tab: 'advanced', on: 'diagtrack_off', off: 'diagtrack_on', name: 'Telemetry service (DiagTrack)', desc: 'Stops and disables the Connected User Experiences & Telemetry service — the main diagnostic-data uploader. Disable restores it.' },
  { tab: 'advanced', on: 'telemetry_tasks_off', off: 'telemetry_tasks_on', name: 'Telemetry scheduled tasks', desc: 'Disables the Compatibility Appraiser and Customer Experience Improvement Program background tasks (known boot/idle CPU spikes).' },
  { tab: 'caution', on: 'sysmain_off', off: 'sysmain_on', name: 'SysMain (Superfetch) service', desc: 'Disabling can reduce background disk churn on older HDDs, but on SSDs/low-RAM systems it usually HURTS app-launch speed. Leave on unless you measured a problem.' },
  { tab: 'caution', on: 'hibernate_off', off: 'hibernate_on', name: 'Hibernation & Fast Startup', desc: 'Off frees hiberfil.sys (GBs on disk) but also removes Fast Startup and Hibernate from the power menu. Cold boots may feel slower.' },
];

const APPS: { id: string; icon: string; name: string; desc: string }[] = [
  { id: 'brave', icon: '🦁', name: 'Brave Browser', desc: 'Chromium with built-in ad/tracker blocking — better default privacy than Chrome/Edge.' },
  { id: 'mullvad', icon: '🔒', name: 'Mullvad VPN', desc: 'Privacy-first WireGuard VPN — anonymous numbered accounts, no email, flat fee. Pairs with the VPN Manager kill switch.' },
  { id: 'bitwarden', icon: '🔑', name: 'Bitwarden', desc: 'Open-source password manager with end-to-end encryption.' },
  { id: 'signal', icon: '💬', name: 'Signal', desc: 'End-to-end encrypted messenger — the privacy-tools staple.' },
  { id: 'simplewall', icon: '🧱', name: 'simplewall', desc: 'Lightweight per-app outbound firewall on top of WFP — see and block which programs phone home.' },
  { id: 'shutup10', icon: '🤫', name: 'O&O ShutUp10++', desc: 'Free privacy-settings auditor for Win10/11 — review and batch-apply anti-telemetry settings.' },
  { id: 'steam', icon: '🎮', name: 'Steam', desc: 'Valve’s game platform and store.' },
  { id: 'spotify', icon: '🎵', name: 'Spotify', desc: 'Music streaming. Note: Spotify’s installer refuses to run elevated — if the install fails, run it from a non-admin session.' },
];

function ActionRow({ a }: { a: { on: string; off: string; name: string; desc: string } }) {
  const [busy, setBusy] = useState(false);
  const run = async (id: string) => {
    setBusy(true);
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('tweak_action', { id });
    setBusy(false);
    if (res?.ok) { showNotif(res.msg ?? 'Done', '✓'); addAudit('TWEAK', res.msg ?? id, 'ok'); }
    else { const msg = res?.error || 'Action failed (admin rights may be required)'; showNotif(msg, '✕'); addAudit('TWEAK', `${id}: ${msg}`, 'warn'); }
  };
  return (
    <div className="sec-item">
      <div className="sec-text"><div className="sec-name">{a.name}</div><div className="sec-desc">{a.desc}</div></div>
      <div className="btn-row" style={{ margin: 0 }}>
        <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={busy} onClick={() => void run(a.on)}>{a.off ? 'Enable' : 'Run'}</button>
        {a.off && <button className="btn btn-ghost" style={{ fontSize: 11 }} disabled={busy} onClick={() => void run(a.off)}>Disable</button>}
      </div>
    </div>
  );
}

function AppRow({ a }: { a: { id: string; icon: string; name: string; desc: string } }) {
  const [busy, setBusy] = useState(false);
  const install = async () => {
    setBusy(true);
    const res = await invoke<{ ok: boolean; msg?: string; error?: string }>('winget_install', { id: a.id });
    setBusy(false);
    if (res?.ok) { showNotif(res.msg ?? 'Installed', '✓'); addAudit('APP INSTALL', res.msg ?? a.id, 'ok'); }
    else { const msg = res?.msg || res?.error || 'Install failed'; showNotif(msg, '✕'); addAudit('APP INSTALL', `${a.id}: ${msg}`, 'warn'); }
  };
  return (
    <div className="sec-item">
      <div className="sec-text"><div className="sec-name">{a.icon} {a.name}</div><div className="sec-desc">{a.desc}</div></div>
      <button className="btn btn-primary" style={{ fontSize: 11 }} disabled={busy} onClick={() => void install()}>{busy ? 'Installing…' : '⬇ Install'}</button>
    </div>
  );
}

const TABS: { id: Tab; label: string }[] = [
  { id: 'safe', label: '✅ Safe' },
  { id: 'advanced', label: '⚙️ Advanced' },
  { id: 'caution', label: '⚠️ Caution' },
  { id: 'apps', label: '📦 App Installer' },
];

export function SystemTweaks() {
  const [tab, setTab] = useState<Tab>('safe');
  const tier = (data: RegTweak[], title: string, t: Tab) => (
    <div className="card mb8">
      <div className="card-title">{title}</div>
      <TweakRows tweaks={data} auditTag="TWEAK" />
      {ACTIONS.filter((a) => a.tab === t).map((a) => <ActionRow key={a.on} a={a} />)}
    </div>
  );

  return (
    <>
      <div className="page-header">
        <div className="page-title">System Tweaks</div>
        <div className="page-sub">Curated Windows switches in three risk tiers — every toggle is a real, reversible system write</div>
      </div>

      <div className="card mb8" style={{ borderLeft: '3px solid var(--accent)' }}>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          🛡 <b>Anti-cheat safe:</b> nothing in this panel touches TPM, Secure Boot, memory integrity (VBS/HVCI) or kernel drivers —
          all tweaks are standard Windows settings tolerated by EAC, BattlEye and Vanguard.
        </div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {TABS.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      {tab === 'safe' && tier(SAFE, 'Safe — cosmetic & privacy, zero functional risk', 'safe')}
      {tab === 'advanced' && tier(ADVANCED, 'Advanced — privacy & policy switches that change OS behaviour', 'advanced')}
      {tab === 'caution' && tier(CAUTION, 'Caution — real trade-offs, read each description first', 'caution')}
      {tab === 'apps' && (
        <div className="card mb8">
          <div className="card-title">Curated App Installer (winget)</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
            Installed silently via Microsoft's <span style={{ fontFamily: 'var(--mono)' }}>winget</span> with exact package ids —
            official sources only, no bundled extras.
          </div>
          {APPS.map((a) => <AppRow key={a.id} a={a} />)}
        </div>
      )}
    </>
  );
}
