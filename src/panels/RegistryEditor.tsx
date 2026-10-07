// Registry Editor (v3). Curated, accurately-described registry switches in three
// risk tiers (Safe · Advanced · Caution). All writes go through the allowlisted
// apply_registry and read live state via read_registry (see <TweakRows>).
import { useState } from 'react';
import { ShieldCheck, SlidersHorizontal, TriangleAlert } from 'lucide-react';
import { Seg } from '../components/Controls';
import { pendingTweak } from '../ui/focus';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';

type Tab = 'safe' | 'advanced' | 'caution';

const SAFE: RegTweak[] = [
  { id: 'rg-darkapps', name: 'Dark mode for apps', desc: 'Switches app windows - File Explorer, Settings and most modern apps - to a dark colour scheme.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'AppsUseLightTheme', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-darksys', name: 'Dark mode for system (taskbar / Start)', desc: 'Switches the taskbar, Start menu and notification panel to dark as well. Turn on both this and the one above for a fully dark desktop.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize', value_name: 'SystemUsesLightTheme', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-taskleft', name: 'Move taskbar icons to the left', desc: 'Moves the Start button and your pinned apps back to the left-hand corner, the way Windows 10 had them, instead of centred.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'TaskbarAl', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-hidden', name: 'Show hidden files & folders', desc: 'Shows the files and folders Windows normally keeps out of sight, such as AppData. Files Windows marks as protected system files stay hidden - that is a separate setting.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'Hidden', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' }, relog: true },
  { id: 'rg-launchto', name: 'Explorer opens to "This PC"', desc: 'When you open a File Explorer window it starts at This PC, showing your drives, rather than the Home / Quick Access shortcut list.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'LaunchTo', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
  { id: 'rg-compact', name: 'Tighter spacing in File Explorer', desc: 'Squeezes the spacing between files in File Explorer back to how Windows 10 looked, so more of them fit on screen at once.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'UseCompactMode', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-menudelay', name: 'Make menus open instantly', desc: 'Windows deliberately waits a fraction of a second before opening a menu you hover over. This cuts that wait to almost nothing, so menus feel instant. Nothing can go wrong here.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'MenuShowDelay', on: { value: '100', kind: 'string' }, off: { value: '400', kind: 'string' }, relog: true },
  { id: 'rg-clockseconds', name: 'Show seconds in taskbar clock', desc: 'Adds seconds to the clock in the corner of the taskbar. Microsoft points out that it uses a tiny bit more power, since the clock has to redraw every second.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'ShowSecondsInSystemClock', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-searchicon', name: 'Shrink the taskbar search box to an icon', desc: 'Shrinks the wide search bar on the taskbar down to a single magnifying-glass icon, giving you the space back.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Search', value_name: 'SearchboxTaskbarMode', on: { value: '1', kind: 'dword' }, off: { value: '2', kind: 'dword' } },
  { id: 'rg-taskview', name: 'Hide Task View button', desc: 'Removes the Task View button from the taskbar. You can still get to it - and to virtual desktops - with Windows key + Tab.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced', value_name: 'ShowTaskViewButton', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-autoplay', name: 'Disable AutoPlay', desc: 'Stops Windows automatically opening or running something when you plug in a USB stick or insert a disc. A small but well-established way of avoiding an infected drive.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\AutoplayHandlers', value_name: 'DisableAutoplay', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];

const ADVANCED: RegTweak[] = [
  { id: 'rg-widgets', name: 'Remove the Widgets panel', desc: 'Removes the Widgets panel and the news and weather feed behind it. That feed quietly runs a mini web browser in the background, so this frees up memory too.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Dsh', value_name: 'AllowNewsAndInterests', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'rg-copilot', name: 'Disable Windows Copilot', desc: 'Removes the Copilot button and its sidebar from Windows for your account.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\WindowsCopilot', value_name: 'TurnOffWindowsCopilot', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-chat', name: 'Remove the Teams Chat button', desc: 'Removes the Microsoft Teams "Chat" button that Windows 11 pins to the taskbar. Teams itself, if you installed it, is left alone.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Chat', value_name: 'ChatIcon', on: { value: '3', kind: 'dword' }, off: { value: '1', kind: 'dword' }, relog: true },
  { id: 'rg-edgeboost', name: 'Disable Edge startup boost', desc: 'Edge loads part of itself when you sign in so it opens faster later - even if you never use it. This stops that, freeing up memory and one background process.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge', value_name: 'StartupBoostEnabled', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  { id: 'rg-startupdelay', name: 'Start your startup apps immediately', desc: 'Windows waits about ten seconds after you sign in before starting your startup apps. This starts them straight away, so the desktop is usable sooner - at the cost of a short burst of activity while you sign in.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Serialize', value_name: 'StartupDelayInMSec', on: { value: '0', kind: 'dword' }, off: { value: '4000', kind: 'dword' } },
  { id: 'rg-autoreboot', name: 'Show blue screens instead of instant reboot', desc: 'If Windows crashes, the PC stays on the blue error screen so you can actually read the error code, instead of restarting before you can see it. Essential if you are trying to work out why a PC keeps crashing.', key: 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\CrashControl', value_name: 'AutoReboot', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];

const CAUTION: RegTweak[] = [
  { id: 'rg-autoend', name: 'Auto-kill hung apps at shutdown', desc: 'When you shut down, Windows stops waiting for frozen programs and closes them itself. CAUTION: a program that was in the middle of saving gets closed too, so you can lose unsaved work.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'AutoEndTasks', on: { value: '1', kind: 'string' }, off: { value: '0', kind: 'string' }, also_on: [{ key: 'HKCU:\\Control Panel\\Desktop', value_name: 'WaitToKillAppTimeout', value: '3000', kind: 'string' }], also_off: [{ key: 'HKCU:\\Control Panel\\Desktop', value_name: 'WaitToKillAppTimeout', value: '20000', kind: 'string' }] },
  { id: 'rg-hungapp', name: 'Shorter "Not Responding" timeout', desc: 'Windows decides an app has frozen - and offers to close it - after two seconds instead of five. CAUTION: a program doing something genuinely slow, like exporting a large video, gets labelled "Not Responding" as well when it is working fine.', key: 'HKCU:\\Control Panel\\Desktop', value_name: 'HungAppTimeout', on: { value: '2000', kind: 'string' }, off: { value: '5000', kind: 'string' } },
  { id: 'rg-notifcenter', name: 'Disable Notification Center', desc: 'Removes the notifications panel completely. CAUTION: you will stop seeing all notifications, including security warnings. Only worth it if you genuinely want zero interruptions.', key: 'HKCU:\\Software\\Policies\\Microsoft\\Windows\\Explorer', value_name: 'DisableNotificationCenter', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' }, relog: true },
  { id: 'rg-uacdim', name: 'Skip the screen dimming on permission prompts', desc: 'When Windows asks "do you want to allow this app to make changes?", it normally dims the whole screen first. That dimming is a security measure - it stops other programs drawing over the prompt or clicking it for you. Turning it off makes the prompt appear faster but is genuinely less safe. Leave it alone unless the dimming causes you trouble.', key: 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System', value_name: 'PromptOnSecureDesktop', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
];
// Every tweak on this panel — read by the Ctrl+K command palette.
export const CATALOG: RegTweak[] = [...SAFE, ...ADVANCED, ...CAUTION];


const TABS: { id: Tab; name: string; sub: string; data: RegTweak[] }[] = [
  { id: 'safe', name: 'Safe', sub: 'How Windows looks and behaves. Every one flips straight back.', data: SAFE },
  { id: 'advanced', name: 'Advanced', sub: 'Turns whole Windows features on and off.', data: ADVANCED },
  { id: 'caution', name: 'Caution', sub: 'Each of these costs you something. Read it first.', data: CAUTION },
];

function tabOf(id: string | null): Tab | null {
  if (!id) return null;
  return TABS.find((t) => t.data.some((d) => d.id === id))?.id ?? null;
}

export function RegistryEditor() {
  const [tab, setTab] = useState<Tab>(() => tabOf(pendingTweak()) ?? 'safe');
  const current = TABS.find((t) => t.id === tab)!;
  return (
    <>
      <div className="page-header">
        <div className="page-title">Registry Editor</div>
        <div className="page-sub">Settings that normally need regedit, as plain switches that show their live state.</div>
      </div>

      <Seg<Tab>
        label="Risk tier"
        value={tab}
        onChange={setTab}
        options={TABS.map((t) => ({
          id: t.id,
          label: t.name,
          icon: t.id === 'caution' ? TriangleAlert : t.id === 'advanced' ? SlidersHorizontal : ShieldCheck,
        }))}
      />

      <div className="card">
        <div className="card-title">{tab === 'caution' ? <TriangleAlert aria-hidden strokeWidth={1.75} /> : tab === 'advanced' ? <SlidersHorizontal aria-hidden strokeWidth={1.75} /> : <ShieldCheck aria-hidden strokeWidth={1.75} />}{current.name}<span className="meta">{current.data.length} settings</span></div>
        <div className="opt-card-sub">{current.sub}</div>
        <TweakRows key={tab} tweaks={current.data} auditTag="REGISTRY" />
      </div>
    </>
  );
}
