// Registry Editor (v3). Curated, accurately-described registry switches in three
// risk tiers (Safe · Advanced · Caution). All writes go through the allowlisted
// apply_registry and read live state via read_registry (see <TweakRows>).
import { useState } from 'react';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';

type Tab = 'safe' | 'advanced' | 'caution';

const SAFE: RegTweak[] = [
  { id: 'rg-darkapps', name: 'Dark mode for apps', desc: 'App windows (Explorer, Settings, most modern apps) render in dark theme.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'AppsUseLightTheme', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-darksys', name: 'Dark mode for system (taskbar / Start)', desc: 'Taskbar, Start menu and Action Center go dark.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'SystemUsesLightTheme', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-taskleft', name: 'Taskbar icons left-aligned (Win11)', desc: 'Moves Start and pinned icons back to the left edge, Win10-style.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'TaskbarAl', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-hidden', name: 'Show hidden files & folders', desc: 'Explorer shows items with the Hidden attribute (AppData etc.). System-protected files stay hidden unless changed separately.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'Hidden', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' }, relog: true },
  { id: 'rg-launchto', name: 'Explorer opens to "This PC"', desc: 'New Explorer windows land on This PC (drives) instead of Home/Quick Access.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'LaunchTo', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
  { id: 'rg-compact', name: 'Compact view in Explorer (Win11)', desc: 'Tightens Explorer row spacing back to Win10 density — more files per screen.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'UseCompactMode', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-menudelay', name: 'Faster menu open delay', desc: 'Cuts the artificial 400 ms hover delay before menus open to 100 ms. Pure snappiness, no risk.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'MenuShowDelay', on: { value: '100', kind: 'string' }, off: { value: '400', kind: 'string' }, relog: true },
  { id: 'rg-clockseconds', name: 'Show seconds in taskbar clock', desc: 'The system-tray clock shows HH:MM:SS. Microsoft notes a (tiny) power cost from the every-second repaint.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'ShowSecondsInSystemClock', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-searchicon', name: 'Taskbar search: icon only', desc: 'Shrinks the wide search box to a single magnifier icon (0 = hidden entirely is also valid; this toggles box ↔ icon).', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Search', value_name: 'SearchboxTaskbarMode', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
  { id: 'rg-taskview', name: 'Hide Task View button', desc: 'Removes the Task View taskbar button. Win+Tab and virtual desktops keep working.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'ShowTaskViewButton', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-autoplay', name: 'Disable AutoPlay', desc: 'USB sticks and discs no longer auto-open/auto-run a handler — small but classic security win.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\AutoplayHandlers', value_name: 'DisableAutoplay', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const ADVANCED: RegTweak[] = [
  { id: 'rg-widgets', name: 'Disable Widgets / News & Interests (Win11)', desc: 'Removes the Widgets board and its weather/news feed process (which runs an Edge WebView in the background).', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Dsh', value_name: 'AllowNewsAndInterests', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'rg-copilot', name: 'Disable Windows Copilot', desc: 'Policy-removes the Copilot button and sidebar for this user.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\WindowsCopilot', value_name: 'TurnOffWindowsCopilot', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-chat', name: 'Remove Teams Chat icon (Win11)', desc: 'Policy-removes the consumer Teams "Chat" taskbar integration (3 = disabled, 1 = shown).', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Chat', value_name: 'ChatIcon', on: { value: '3', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'rg-edgeboost', name: 'Disable Edge startup boost', desc: 'Stops Microsoft Edge pre-loading itself at logon when it isn’t your browser — frees RAM and a background process.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge', value_name: 'StartupBoostEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-startupdelay', name: 'Remove startup-app launch delay', desc: 'Windows staggers startup apps by ~10 s after logon; this launches them immediately. Desktop feels ready sooner, brief CPU spike at logon.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Serialize', value_name: 'StartupDelayInMSec', on: { value: '0', kind: 'dword' }, off: { value: '4000', kind: 'dword' } },
  { id: 'rg-autoreboot', name: 'Show blue screens instead of instant reboot', desc: 'On a crash (BSOD) the machine stays on the error screen so you can read the stop code, instead of rebooting instantly. Essential for diagnosing crashes.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\CrashControl', value_name: 'AutoReboot', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];

const CAUTION: RegTweak[] = [
  { id: 'rg-autoend', name: 'Auto-kill hung apps at shutdown', desc: 'Windows force-closes non-responding apps at shutdown instead of waiting. CAUTION: an app that was about to save gets killed — unsaved work can be lost.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'AutoEndTasks', on: { value: '1', kind: 'string' }, off: { value: '0', kind: 'string' }, also_on: [{ key: 'HKCU:\\Control Panel\\Desktop', value_name: 'WaitToKillAppTimeout', value: '3000', kind: 'string' }], also_off: [{ key: 'HKCU:\\Control Panel\\Desktop', value_name: 'WaitToKillAppTimeout', value: '20000', kind: 'string' }] },
  { id: 'rg-hungapp', name: 'Shorter "Not Responding" timeout', desc: 'Windows flags a frozen app after 2 s instead of 5 s, so End Task is offered sooner. CAUTION: heavy apps doing legit work (exports, big loads) get flagged too.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'HungAppTimeout', on: { value: '2000', kind: 'string' }, off: { value: '5000', kind: 'string' } },
  { id: 'rg-notifcenter', name: 'Disable Notification Center', desc: 'Removes the notification flyout entirely. CAUTION: you stop seeing app notifications including security alerts — only for distraction-free setups.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer', value_name: 'DisableNotificationCenter', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-uacdim', name: 'UAC prompt without screen dim', desc: 'UAC elevation prompts render on the normal desktop instead of the dimmed secure desktop — faster, but malware can theoretically overlay/automate the prompt. Keep ON (dim) for max security.', key: 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System', value_name: 'PromptOnSecureDesktop', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];

const TABS: { id: Tab; label: string; title: string; data: RegTweak[] }[] = [
  { id: 'safe', label: '✅ Safe', title: 'Safe — shell & visual preferences, instantly reversible', data: SAFE },
  { id: 'advanced', label: '⚙️ Advanced', title: 'Advanced — feature & policy switches', data: ADVANCED },
  { id: 'caution', label: '⚠️ Caution', title: 'Caution — read the trade-off before flipping', data: CAUTION },
];

export function RegistryEditor() {
  const [tab, setTab] = useState<Tab>('safe');
  const current = TABS.find((t) => t.id === tab)!;
  return (
    <>
      <div className="page-header">
        <div className="page-title">Registry Editor</div>
        <div className="page-sub">Curated registry switches with live state — no raw regedit roulette</div>
      </div>

      <div className="btn-row" style={{ marginBottom: 16 }}>
        {TABS.map((t) => (
          <button key={t.id} className={`btn ${tab === t.id ? 'btn-primary' : 'btn-ghost'}`} onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
      </div>

      <div className="card mb8">
        <div className="card-title">{current.title}</div>
        <TweakRows tweaks={current.data} auditTag="REGISTRY" />
      </div>
    </>
  );
}
