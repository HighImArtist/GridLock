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
  { id: 'tw-ext', name: 'Show file extensions', desc: 'Makes Windows show the file type at the end of every filename (.exe, .pdf, .docx). The best protection there is against fake files — a virus named "invoice.pdf.exe" can no longer pretend to be a PDF.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'HideFileExt', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'tw-adid', name: 'Disable advertising ID', desc: 'Every Windows account has a hidden ID that apps use to follow you between apps and build an advertising profile. This switches it off. Nothing stops working — the ads you see just get less targeted.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo', value_name: 'Enabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-suggest', name: 'Disable Start menu & lock-screen suggestions', desc: 'Removes the "suggested" apps, tips and adverts Microsoft slots into your Start menu and lock screen.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SystemPaneSuggestionsEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SubscribedContent-338388Enabled', value: '0', kind: 'dword' }, { key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SoftLandingEnabled', value: '0', kind: 'dword' }], also_off: [{ key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SubscribedContent-338388Enabled', value: '1', kind: 'dword' }, { key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager', value_name: 'SoftLandingEnabled', value: '1', kind: 'dword' }] },
  { id: 'tw-tailored', name: 'Disable tailored experiences', desc: 'Stops Windows using the data it collects about you to personalise the tips, ads and recommendations it shows you.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Privacy', value_name: 'TailoredExperiencesWithDiagnosticDataEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-feedback', name: 'Disable feedback requests', desc: 'Stops the "How likely are you to recommend Windows?" survey pop-ups.', key: 'HKCU:\\Software\\Microsoft\\Siuf\\Rules', value_name: 'NumberOfSIUFInPeriod', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-bing', name: 'Disable Bing / web suggestions in Start search', desc: 'When you search from the Start menu, Windows also sends what you type to Bing and mixes in web results. This keeps search on your own PC only — more private, and the search box reacts faster.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer', value_name: 'DisableSearchBoxSuggestions', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'tw-sticky', name: 'Disable Sticky Keys shortcut popup', desc: 'Tapping Shift five times normally throws a pop-up on screen — usually right in the middle of a game. This stops the pop-up. Sticky Keys itself still works and can be turned on in Settings.', key: 'HKCU:\\Control Panel\\Accessibility\\StickyKeys', value_name: 'Flags', on: { value: '506', kind: 'string' }, off: { value: '510', kind: 'string' } },
  { id: 'tw-endtask', name: 'Taskbar right-click "End task" (Win11)', desc: 'Adds "End task" to the menu when you right-click a program on the taskbar, so you can force-close a frozen app without digging out Task Manager.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\TaskbarDeveloperSettings', value_name: 'TaskbarEndTask', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-verbose', name: 'Verbose startup / shutdown status', desc: 'While starting up or shutting down, Windows tells you what it is actually busy with instead of just spinning. Useful for working out why a boot is taking forever.', key: 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System', value_name: 'verbosestatus', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const ADVANCED: RegTweak[] = [
  { id: 'tw-telemetry', name: 'Diagnostic data: minimum', desc: 'Turns the data Windows sends back to Microsoft down to the lowest setting it allows. On Home and Pro editions Microsoft still insists on a basic "required" set — this stops everything optional on top of that.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection', value_name: 'AllowTelemetry', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-activity', name: 'Disable activity history collection & upload', desc: 'Windows keeps a running history of the apps and documents you open and uploads it to Microsoft. This stops both the recording and the upload. The "pick up where you left off" timeline stops filling in.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'PublishUserActivities', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, also_on: [{ key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'UploadUserActivities', value: '0', kind: 'dword' }], also_off: [{ key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', value_name: 'UploadUserActivities', value: '1', kind: 'dword' }] },
  { id: 'tw-location', name: 'Disable location services (system-wide)', desc: 'Blocks every app on this PC from using your location. Maps, weather and "find my device" will no longer know where you are.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\LocationAndSensors', value_name: 'DisableLocation', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-cortana', name: 'Disable Cortana', desc: 'Switches off the Cortana assistant built into Windows search. Ordinary search carries on working exactly as before.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Search', value_name: 'AllowCortana', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-websearch', name: 'Disable web results in Windows Search', desc: 'The same idea as the Bing switch in the Safe tab, but applied to the whole PC rather than just your account. Search then only looks at your own files, apps and settings.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Search', value_name: 'ConnectedSearchUseWeb', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'tw-onedrive', name: 'Block OneDrive file sync', desc: 'Stops OneDrive syncing anything to the cloud. Only use this if you don’t rely on OneDrive to back things up. Nothing gets deleted — your files simply stay on this PC.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\OneDrive', value_name: 'DisableFileSyncNGSC', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'tw-recall', name: 'Disable Windows Recall (24H2 Copilot+)', desc: 'Recall quietly screenshots whatever is on your screen every few seconds so an AI can search it later. This blocks it. Does nothing on PCs that never had Recall in the first place.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\WindowsAI', value_name: 'DisableAIDataAnalysis', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-werr', name: 'Disable Windows Error Reporting uploads', desc: 'When a program crashes, Windows sends a report about it to Microsoft. This keeps those reports on your PC instead. You can still look up crashes yourself in Event Viewer.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Error Reporting', value_name: 'Disabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-powerthrottle', name: 'Disable Power Throttling', desc: 'Windows deliberately slows down apps running in the background to save power. This stops it, so background work finishes faster. Costs a little extra power — mostly matters on laptops.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Power\\PowerThrottling', value_name: 'PowerThrottlingOff', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-longpaths', name: 'Enable Win32 long paths (>260 chars)', desc: 'Windows normally refuses any file path longer than 260 characters. This lifts that limit, which clears up "path too long" errors in deeply nested folders and developer tools.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\FileSystem', value_name: 'LongPathsEnabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const CAUTION: RegTweak[] = [
  { id: 'tw-lockscreen', name: 'Disable lock screen', desc: 'Goes straight to the password box instead of making you click past the wallpaper screen first. You give up lock-screen notifications and the daily Spotlight picture.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Personalization', value_name: 'NoLockScreen', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-wunotify', name: 'Windows Update: notify before download', desc: 'Windows Update asks your permission before downloading anything, instead of grabbing updates on its own. Turning this back off restores automatic download and install. CAUTION: putting off security updates is a genuine risk — only do this if you will actually approve them promptly.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU', value_name: 'AUOptions', on: { value: '2', kind: 'dword' }, off: { value: '4', kind: 'dword' } },
  { id: 'tw-bgapps', name: 'Disable background apps (Win10)', desc: 'Stops Microsoft Store apps doing anything while you are not using them. Frees up memory and CPU, but apps like Mail and Calendar will stop alerting you to new things until you open them. Windows 11 handles this app-by-app instead, so this mainly matters on Windows 10.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\BackgroundAccessApplications', value_name: 'GlobalUserDisabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];
// Every tweak on this panel — read by the Ctrl+K command palette.
export const CATALOG: RegTweak[] = [...SAFE, ...ADVANCED, ...CAUTION];


const ACTIONS: { tab: Tab; on: string; off: string; name: string; desc: string }[] = [
  { tab: 'safe', on: 'temp_clean', off: '', name: 'Clean temp files now', desc: 'Deletes the leftover junk that Windows and your programs pile up in the temp folders. Anything still in use is skipped. Safe to run whenever you like.' },
  { tab: 'advanced', on: 'diagtrack_off', off: 'diagtrack_on', name: 'Telemetry service (DiagTrack)', desc: 'Switches off the background service that uploads usage data to Microsoft — the main one, officially called "Connected User Experiences and Telemetry". Disable puts it back.' },
  { tab: 'advanced', on: 'telemetry_tasks_off', off: 'telemetry_tasks_on', name: 'Telemetry scheduled tasks', desc: 'Switches off two jobs Windows runs on a timer to collect compatibility and usage data. They are a well-known cause of random CPU spikes while the PC is sitting idle.' },
  { tab: 'caution', on: 'sysmain_off', off: 'sysmain_on', name: 'SysMain (Superfetch) service', desc: 'SysMain preloads the apps you use most into memory. Turning it off can quieten constant disk activity on older mechanical hard drives, but on an SSD — or a PC short on RAM — it usually makes apps open SLOWER. Leave it on unless you have actually measured a problem.' },
  { tab: 'caution', on: 'hibernate_off', off: 'hibernate_on', name: 'Hibernation & Fast Startup', desc: 'Hibernation reserves a hidden file as big as your RAM (often several GB) on your drive. Turning it off gets that space back, but also removes Hibernate and Fast Startup, so switching the PC on from cold may take longer.' },
];

const APPS: { id: string; icon: string; name: string; desc: string }[] = [
  { id: 'brave', icon: '🦁', name: 'Brave Browser', desc: 'Built on the same engine as Chrome, but blocks ads and trackers out of the box.' },
  { id: 'mullvad', icon: '🔒', name: 'Mullvad VPN', desc: 'A privacy-first VPN. You get a random account number instead of handing over an email address, and it is a flat monthly fee. Works with the kill switch in GridLock’s VPN Manager.' },
  { id: 'bitwarden', icon: '🔑', name: 'Bitwarden', desc: 'Password manager. Your vault is encrypted so that only you can read it — not even Bitwarden can.' },
  { id: 'signal', icon: '💬', name: 'Signal', desc: 'Private messenger. Messages are scrambled so only you and the person you are texting can read them.' },
  { id: 'simplewall', icon: '🧱', name: 'simplewall', desc: 'A small firewall that lets you see which programs are talking to the internet, and block the ones you don’t want phoning home.' },
  { id: 'shutup10', icon: '🤫', name: 'O&O ShutUp10++', desc: 'A free tool that gathers every Windows privacy setting into one list so you can review and change them in bulk.' },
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
        <div className="page-sub">Hand-picked Windows settings, sorted by how risky they are. Every switch makes a real change to your PC — and every one can be undone.</div>
      </div>

      <div className="card mb8" style={{ borderLeft: '3px solid var(--accent)' }}>
        <div style={{ fontSize: 12, color: 'var(--text2)', lineHeight: 1.6 }}>
          🛡 <b>Safe to use with anti-cheat:</b> nothing on this page touches the parts of Windows that anti-cheat software watches
          (Secure Boot, TPM, memory integrity or system drivers). These are all ordinary Windows settings that Easy Anti-Cheat,
          BattlEye, Vanguard and Ricochet are fine with.
        </div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {TABS.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      {tab === 'safe' && tier(SAFE, 'Safe — looks and privacy only. Nothing here can break anything.', 'safe')}
      {tab === 'advanced' && tier(ADVANCED, 'Advanced — privacy settings that genuinely change how Windows behaves.', 'advanced')}
      {tab === 'caution' && tier(CAUTION, 'Caution — each of these gives something up. Read the description before flipping one.', 'caution')}
      {tab === 'apps' && (
        <div className="card mb8">
          <div className="card-title">One-click App Installer</div>
          <div style={{ fontSize: 12, color: 'var(--text2)', marginBottom: 10, lineHeight: 1.6 }}>
            Installed for you using <span style={{ fontFamily: 'var(--mono)' }}>winget</span>, the app installer built into Windows.
            Each one comes straight from the official source — no toolbars, no bundled extras, nothing to click through.
          </div>
          {APPS.map((a) => <AppRow key={a.id} a={a} />)}
        </div>
      )}
    </>
  );
}
