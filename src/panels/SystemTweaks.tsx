// System Tweaks (v3). Chris-Titus-style curated switches in three risk tiers
// (Safe · Advanced · Caution) plus a winget App Installer. Registry tweaks use
// the shared <TweakRows> (real allowlisted writes + live badges); service/task/
// powercfg switches go through the fixed-allowlist tweak_action; apps install via
// winget_install. Policy tweaks whose "off" is "not configured" delete the value
// (remove_registry, original captured first). The classic right-click menu, the
// desktop-only Ultimate Performance plan and System Restore points have their
// own small backends in tweaks.rs. Nothing touches TPM/Secure Boot/VBS/HVCI/
// kernel drivers, and nothing here disables Teredo/IPv6, MPO or toggles Hyper-V.
import { AppIcon } from '../components/AppIcon';
import { useEffect, useState } from 'react';
import { Download, History, ShieldCheck, SlidersHorizontal, TriangleAlert } from 'lucide-react';
import { invoke } from '../ipc';
import { showNotif } from '../ui/notify';
import { addAudit } from '../ui/audit';
import { TweakRows } from '../components/TweakRows';
import type { RegTweak } from '../ui/tweakrows';
import { pendingTweak, takeFocus } from '../ui/focus';
import { Seg, Switch } from '../components/Controls';

type Tab = 'safe' | 'advanced' | 'caution' | 'apps';

// A policy-style tweak: "on" writes every value, "off" DELETES them (the policy's
// "not configured" Windows default) instead of writing a guessed default. The
// first write is the one whose live value drives the row's badge. Originals are
// captured before every write or delete, so Undo / Restore Points put back
// exactly what was there. Registry values follow WinUtil's tweaks.json (MIT).
type PolicyWrite = [key: string, name: string, value: string, kind?: 'dword' | 'string'];
function policyTweak(t: { id: string; name: string; desc: string; reboot?: boolean; relog?: boolean }, writes: PolicyWrite[]): RegTweak {
  const [[key, name, value, kind = 'dword'], ...rest] = writes;
  return {
    ...t, key, value_name: name,
    on: { value, kind },
    off: { value: '', kind, remove: true },
    also_on: rest.map(([k, n, v, kd = 'dword']) => ({ key: k, value_name: n, value: v, kind: kd })),
    also_off: rest.map(([k, n, , kd = 'dword']) => ({ key: k, value_name: n, value: '', kind: kd, remove: true })),
  };
}

const BRAVE = 'HKLM:\\SOFTWARE\\Policies\\BraveSoftware\\Brave';
const EDGE = 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge';
const EXPLORER_ADV = 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced';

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
  policyTweak({ id: 'tw-consumer', name: 'Stop promoted app installs (consumer features)', desc: 'Windows quietly installs "suggested" apps and games on new accounts and fills Start with promoted Store content. This machine-wide policy tells it not to. Microsoft only guarantees it on Enterprise and Education editions — on Home and Pro it is harmless but may be partly ignored, so pair it with the Start-menu suggestions switch above.' },
    [['HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\CloudContent', 'DisableWindowsConsumerFeatures', '1']]),
  policyTweak({ id: 'tw-devmeta', name: 'Block device companion-app downloads', desc: 'When you plug something in, Windows can download the maker’s app, icons and info from the internet — some monitors and peripherals use this to push their own software. This stops those downloads. Drivers still install normally.' },
    [['HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Device Metadata', 'PreventDeviceMetadataFromNetwork', '1']]),
  policyTweak({ id: 'tw-bsod', name: 'Detailed blue-screen information', desc: 'If Windows crashes, the blue screen shows the technical stop code and parameters instead of just a sad face — the details you need to look up what actually went wrong.', reboot: true },
    [['HKLM:\\SYSTEM\\CurrentControlSet\\Control\\CrashControl', 'DisplayParameters', '1'], ['HKLM:\\SYSTEM\\CurrentControlSet\\Control\\CrashControl', 'DisableEmoticon', '1']]),
  policyTweak({ id: 'tw-homegallery', name: 'Hide Home and Gallery in File Explorer', desc: 'Removes the Home and Gallery entries from File Explorer’s side panel so it reads like a plain folder tree again. Your files and pictures are not touched.', relog: true },
    [['HKCU:\\Software\\Classes\\CLSID\\{f874310e-b6b7-47dc-bc84-b9e6b38f5903}', 'System.IsPinnedToNameSpaceTree', '0'], ['HKCU:\\Software\\Classes\\CLSID\\{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}', 'System.IsPinnedToNameSpaceTree', '0']]),
  { id: 'tw-scrollbars', name: 'Always show scrollbars', desc: 'Windows 11 shrinks scrollbars to a thin line until you hover them. This keeps them full-size and visible all the time.', key: 'HKCU:\\Control Panel\\Accessibility', value_name: 'DynamicScrollbars', on: { value: '0', kind: 'dword' }, off: { value: '1', kind: 'dword' } },
  policyTweak({ id: 'tw-battpct', name: 'Battery percentage on the taskbar', desc: 'Shows the battery level as a number next to the battery icon. Windows 11 24H2 and newer; does nothing on PCs without a battery.' },
    [[EXPLORER_ADV, 'IsBatteryPercentageEnabled', '1']]),
  policyTweak({ id: 'tw-loginblur', name: 'Sharp sign-in screen background', desc: 'Turns off the frosted-glass blur on the sign-in screen so your lock-screen picture shows clearly behind the password box.' },
    [['HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\System', 'DisableAcrylicBackgroundOnLogon', '1']]),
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
  policyTweak({ id: 'tw-wpbt', name: 'Block firmware-installed software (WPBT)', desc: 'Some PC makers hide a program in the firmware that Windows runs at every boot (the "WPBT" table) — used for vendor utility auto-installers and anti-theft agents such as Absolute/Computrace. This tells Windows not to run it. Leave it off on a work laptop whose IT department relies on that anti-theft tracking.', reboot: true },
    [['HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager', 'DisableWpbtExecution', '1']]),
  policyTweak({ id: 'tw-delivery', name: 'Delivery Optimization: download from Microsoft only', desc: 'Windows Update normally shares pieces of updates with other PCs — on your network and over the internet — using your upload bandwidth. This makes it download straight from Microsoft and share nothing. Store and Xbox game downloads may be slightly slower.' },
    [['HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\DeliveryOptimization', 'DODownloadMode', '0']]),
  policyTweak({ id: 'tw-typing', name: 'Disable typing & handwriting personalisation', desc: 'Windows learns from what you type and write (and from your contacts) to improve suggestions, and can send samples to Microsoft. This stops that collection. Text suggestions become a little less personal.' },
    [['HKCU:\\Software\\Microsoft\\InputPersonalization', 'RestrictImplicitTextCollection', '1'], ['HKCU:\\Software\\Microsoft\\InputPersonalization', 'RestrictImplicitInkCollection', '1'], ['HKCU:\\Software\\Microsoft\\InputPersonalization\\TrainedDataStore', 'HarvestContacts', '0'], ['HKCU:\\Software\\Microsoft\\Input\\TIPC', 'Enabled', '0']]),
  policyTweak({ id: 'tw-speech', name: 'Disable online speech recognition', desc: 'Stops your voice being sent to Microsoft’s cloud for recognition. Voice typing and dictation that depend on the online service stop working; offline speech features keep working.' },
    [['HKCU:\\Software\\Microsoft\\Speech_OneCore\\Settings\\OnlineSpeechPrivacy', 'HasAccepted', '0']]),
  policyTweak({ id: 'tw-trackprogs', name: 'Don’t track app launches', desc: 'Windows records which apps you open to rank Start and search results. This stops the tracking — the "most used" list in Start will stay empty.', relog: true },
    [[EXPLORER_ADV, 'Start_TrackProgs', '0']]),
  policyTweak({ id: 'tw-brave', name: 'Brave: turn off Rewards, Wallet, VPN, AI and telemetry', desc: 'Browser policies that switch off Brave Rewards, the crypto Wallet, Brave VPN, Leo AI chat, Brave News, Talk, Tor windows, usage pings and metrics. Brave will show "Managed by your organization" — that is just how browser policies are labelled. Does nothing if Brave isn’t installed.' },
    [[BRAVE, 'BraveRewardsDisabled', '1'], [BRAVE, 'BraveWalletDisabled', '1'], [BRAVE, 'BraveVPNDisabled', '1'], [BRAVE, 'BraveAIChatEnabled', '0'], [BRAVE, 'BraveStatsPingEnabled', '0'], [BRAVE, 'BraveNewsDisabled', '1'], [BRAVE, 'BraveTalkDisabled', '1'], [BRAVE, 'TorDisabled', '1'], [BRAVE, 'BraveP3AEnabled', '0'], [BRAVE, 'UrlKeyedAnonymizedDataCollectionEnabled', '0'], [BRAVE, 'SafeBrowsingExtendedReportingEnabled', '0'], [BRAVE, 'MetricsReportingEnabled', '0']]),
  policyTweak({ id: 'tw-edge', name: 'Edge: turn off shopping, rewards, promos and telemetry', desc: 'Browser policies that switch off Edge’s shopping assistant, Microsoft Rewards, first-run and "make Edge default" prompts, recommendations, Collections, the desktop search widget, diagnostic data and the desktop shortcut on updates. Edge stays installed and works normally (GridLock itself relies on Edge’s WebView2, which these policies don’t touch). Edge will show "Managed by your organization".' },
    [[EDGE, 'PersonalizationReportingEnabled', '0'], ['HKLM:\\SOFTWARE\\Policies\\Microsoft\\EdgeUpdate', 'CreateDesktopShortcutDefault', '0'], [EDGE, 'ShowRecommendationsEnabled', '0'], [EDGE, 'HideFirstRunExperience', '1'], [EDGE, 'UserFeedbackAllowed', '0'], [EDGE, 'ConfigureDoNotTrack', '1'], [EDGE, 'AlternateErrorPagesEnabled', '0'], [EDGE, 'EdgeCollectionsEnabled', '0'], [EDGE, 'EdgeShoppingAssistantEnabled', '0'], [EDGE, 'MicrosoftEdgeInsiderPromotionEnabled', '0'], [EDGE, 'ShowMicrosoftRewards', '0'], [EDGE, 'WebWidgetAllowed', '0'], [EDGE, 'DiagnosticData', '0'], [EDGE, 'EdgeAssetDeliveryServiceEnabled', '0'], [EDGE, 'WalletDonationEnabled', '0'], [EDGE, 'DefaultBrowserSettingsCampaignEnabled', '0']]),
  policyTweak({ id: 'tw-regbackup', name: 'Daily registry backup (RegBack)', desc: 'Since Windows 10 1803, Windows no longer keeps backup copies of the registry. This turns the built-in backup back on: the RegIdleBackup task copies the registry to System32\\config\\RegBack when the PC is idle — handy for repairing a PC that won’t boot. Takes a little disk space.', reboot: true },
    [['HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Configuration Manager', 'EnablePeriodicBackup', '1']]),
];

const CAUTION: RegTweak[] = [
  { id: 'tw-lockscreen', name: 'Disable lock screen', desc: 'Goes straight to the password box instead of making you click past the wallpaper screen first. You give up lock-screen notifications and the daily Spotlight picture.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\Personalization', value_name: 'NoLockScreen', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
  { id: 'tw-wunotify', name: 'Windows Update: notify before download', desc: 'Windows Update asks your permission before downloading anything, instead of grabbing updates on its own. Turning this back off restores automatic download and install. CAUTION: putting off security updates is a genuine risk — only do this if you will actually approve them promptly.', key: 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU', value_name: 'AUOptions', on: { value: '2', kind: 'dword' }, off: { value: '4', kind: 'dword' } },
  { id: 'tw-bgapps', name: 'Disable background apps (Win10)', desc: 'Stops Microsoft Store apps doing anything while you are not using them. Frees up memory and CPU, but apps like Mail and Calendar will stop alerting you to new things until you open them. Windows 11 handles this app-by-app instead, so this mainly matters on Windows 10.', key: 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\BackgroundAccessApplications', value_name: 'GlobalUserDisabled', on: { value: '1', kind: 'dword' }, off: { value: '0', kind: 'dword' } },
];
// Every registry tweak on this panel — read by the Ctrl+K command palette.
export const CATALOG: RegTweak[] = [...SAFE, ...ADVANCED, ...CAUTION];

interface Action { id: string; tab: Tab; on: string; off: string; name: string; desc: string }
const ACTIONS: Action[] = [
  { id: 'act-temp', tab: 'safe', on: 'temp_clean', off: '', name: 'Clean temp files now', desc: 'Deletes the leftover junk that Windows and your programs pile up in the temp folders. Anything still in use is skipped. Safe to run whenever you like.' },
  { id: 'act-diagtrack', tab: 'advanced', on: 'diagtrack_off', off: 'diagtrack_on', name: 'Telemetry service (DiagTrack)', desc: 'Switches off the background service that uploads usage data to Microsoft — the main one, officially called "Connected User Experiences and Telemetry". Disable puts it back.' },
  { id: 'act-teltasks', tab: 'advanced', on: 'telemetry_tasks_off', off: 'telemetry_tasks_on', name: 'Telemetry scheduled tasks', desc: 'Switches off two jobs Windows runs on a timer to collect compatibility and usage data. They are a well-known cause of random CPU spikes while the PC is sitting idle.' },
  { id: 'act-sysmain', tab: 'caution', on: 'sysmain_off', off: 'sysmain_on', name: 'SysMain (Superfetch) service', desc: 'SysMain preloads the apps you use most into memory. Turning it off can quieten constant disk activity on older mechanical hard drives, but on an SSD — or a PC short on RAM — it usually makes apps open SLOWER. Leave it on unless you have actually measured a problem.' },
  { id: 'act-hibernate', tab: 'caution', on: 'hibernate_off', off: 'hibernate_on', name: 'Hibernation & Fast Startup', desc: 'Hibernation reserves a hidden file as big as your RAM (often several GB) on your drive. Turning it off gets that space back, but also removes Hibernate and Fast Startup, so switching the PC on from cold may take longer.' },
];

// Rows with their own backend (not a single registry value).
const SPECIAL: { id: string; tab: Tab; name: string; desc: string }[] = [
  { id: 'tw-classicmenu', tab: 'safe', name: 'Classic right-click menu (Windows 11)', desc: 'Brings back the full Windows 10-style right-click menu in File Explorer, so you no longer have to click "Show more options". Turning it off restores the Windows 11 menu.' },
  { id: 'tw-ultimate', tab: 'caution', name: 'Ultimate Performance power plan (desktops only)', desc: 'A hidden Windows power plan that keeps the CPU out of its power-saving idle states. Expect little to no FPS change in most games — it mainly trims wake-up latency — while drawing more power at idle. Only offered on PCs without a battery. Turning it off returns to your previous plan and deletes only GridLock’s copy of this plan; your other plans are never touched.' },
];

// Non-registry rows for the Ctrl+K palette (same {id,name,desc} shape it shows).
export const PALETTE_EXTRA: { id: string; name: string; desc: string }[] = [
  ...SPECIAL.map(({ id, name, desc }) => ({ id, name, desc })),
  ...ACTIONS.map(({ id, name, desc }) => ({ id, name, desc })),
  { id: 'tw-restorepoint', name: 'Create a System Restore point', desc: 'Safety net before applying tweaks. Windows allows one per 24 hours.' },
];

// Ctrl+K jump for rows that aren't <TweakRows>: scroll, flash and focus.
function useRowFocus(ids: string[]) {
  useEffect(() => {
    const id = takeFocus(ids);
    if (!id) return;
    requestAnimationFrame(() => {
      const row = document.getElementById(`tweak-${id}`);
      row?.scrollIntoView({ block: 'center' });
      row?.classList.add('flash');
      row?.querySelector<HTMLElement>('input[role="switch"], button')?.focus();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ids.join('|')]);
}

type Res = { ok: boolean; msg?: string; error?: string; needs_admin?: boolean };
function report(res: Res | undefined, ok: string, tag = 'TWEAK') {
  if (res?.ok) { showNotif(res.msg ?? ok, '✓'); addAudit(tag, res.msg ?? ok, 'ok'); }
  else { const msg = res?.error || 'Action failed (admin rights may be required)'; showNotif(msg, '✕'); addAudit(tag, msg, 'warn'); }
}

function ActionRow({ a }: { a: Action }) {
  const [busy, setBusy] = useState(false);
  const run = async (id: string) => {
    setBusy(true);
    const res = await invoke<Res>('tweak_action', { id });
    setBusy(false);
    if (res?.ok) { showNotif(res.msg ?? 'Done', '✓'); addAudit('TWEAK', res.msg ?? id, 'ok'); }
    else { const msg = res?.error || 'Action failed (admin rights may be required)'; showNotif(msg, '✕'); addAudit('TWEAK', `${id}: ${msg}`, 'warn'); }
  };
  return (
    <div className="sec-item" id={`tweak-${a.id}`}>
      <div className="sec-text">
        <div className="sec-name">{a.name}<span className="sec-badge badge-neutral" title="Runs a one-off action; current state is not read back">action</span></div>
        <div className="sec-desc">{a.desc}</div>
      </div>
      <div className="flex-gap8">
        <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void run(a.on)}>{a.off ? 'Turn off' : 'Run'}</button>
        {a.off && <button type="button" className="btn btn-quiet" disabled={busy} onClick={() => void run(a.off)}>Turn back on</button>}
      </div>
    </div>
  );
}

function ClassicMenuRow() {
  const s = SPECIAL[0];
  const [state, setState] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let alive = true;
    void invoke<{ state?: string }>('classic_menu_status').then((r) => { if (alive) setState(r?.state ?? 'unknown'); });
    return () => { alive = false; };
  }, []);
  const toggle = async (on: boolean) => {
    setBusy(true);
    const res = await invoke<Res & { state?: string }>('classic_menu_set', { on });
    setBusy(false);
    setState(res?.state ?? 'unknown');
    report(res, on ? 'Classic menu enabled' : 'Windows 11 menu restored');
  };
  const text = busy ? 'saving' : state === 'on' ? 'on' : state === 'off' ? 'off' : state === 'other' ? 'in use' : state === 'unknown' ? 'unknown' : '…';
  return (
    <div className="sec-item" id={`tweak-${s.id}`}>
      <div className="sec-text">
        <div className="sec-name">{s.name}<span className="sec-badge badge-neutral" title="Takes effect after signing out and back in (or restarting Explorer)">sign out</span></div>
        <div className="sec-desc">{s.desc}{state === 'other' && ' Another program has already registered its own menu handler here, so GridLock leaves it alone.'}</div>
      </div>
      <span className={`sec-badge ${state === 'on' ? 'badge-ok' : 'badge-neutral'}`} style={{ minWidth: 58, justifyContent: 'flex-end' }} aria-hidden>{text}</span>
      <Switch label={`${s.name}: ${text}`} checked={state === 'on'} disabled={busy || (state !== 'on' && state !== 'off')} onChange={(n) => void toggle(n)} />
    </div>
  );
}

function UltimateRow() {
  const s = SPECIAL[1];
  const [st, setSt] = useState<{ desktop: boolean; has_battery: boolean | null; active: boolean } | undefined>();
  const [busy, setBusy] = useState(false);
  const load = () => invoke<{ ok: boolean; desktop: boolean; has_battery: boolean | null; active: boolean }>('ultimate_status').then((r) => { if (r?.ok) setSt(r); });
  useEffect(() => { void load(); }, []);
  const toggle = async (on: boolean) => {
    setBusy(true);
    const res = await invoke<Res>('ultimate_set', { on });
    await load();
    setBusy(false);
    report(res, on ? 'Ultimate Performance active' : 'Ultimate Performance removed');
  };
  // Laptops never get the switch; an unknown battery state is treated the same.
  const blocked = st !== undefined && !st.desktop && !st.active;
  const text = busy ? 'saving' : !st ? '…' : st.active ? 'on' : blocked ? (st.has_battery ? 'laptop' : 'unknown') : 'off';
  return (
    <div className="sec-item" id={`tweak-${s.id}`}>
      <div className="sec-text">
        <div className="sec-name">{s.name}</div>
        <div className="sec-desc">
          {s.desc}
          {blocked && (st?.has_battery
            ? ' This PC has a battery, so the switch is disabled.'
            : ' Windows couldn’t tell whether this PC has a battery, so the switch is disabled.')}
        </div>
      </div>
      <span className={`sec-badge ${st?.active ? 'badge-ok' : 'badge-neutral'}`} style={{ minWidth: 58, justifyContent: 'flex-end' }} aria-hidden>{text}</span>
      <Switch label={`${s.name}: ${text}`} checked={Boolean(st?.active)} disabled={busy || !st || blocked} onChange={(n) => void toggle(n)} />
    </div>
  );
}

/** Safety net before applying tweaks: a real System Restore point (admin). */
export function RestorePointCard() {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const create = async () => {
    setBusy(true);
    setNote(null);
    const res = await invoke<Res & { created?: boolean; throttled?: boolean }>('tweak_restore_point');
    setBusy(false);
    if (res?.needs_admin) {
      setNote(res.error ?? 'Needs administrator rights.');
      showNotif(res.error ?? 'Needs administrator rights', '✕');
      return;
    }
    if (res?.ok) setNote(res.msg ?? null);
    report(res, 'Restore point created', 'RESTORE');
  };
  return (
    <div className="sec-item" id="tweak-tw-restorepoint">
      <span className="app-icon" aria-hidden><History size={16} strokeWidth={1.75} /></span>
      <div className="sec-text">
        <div className="sec-name">Create a System Restore point first</div>
        <div className="sec-desc">
          {note ?? 'A Windows snapshot you can roll back to with System Restore if anything goes wrong — on top of GridLock’s own per-setting Undo. Needs administrator rights; Windows allows one new point per 24 hours.'}
        </div>
      </div>
      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void create()}>
        {!busy && <History aria-hidden strokeWidth={1.75} />}{busy ? 'Creating…' : 'Create restore point'}
      </button>
    </div>
  );
}

const APPS: { id: string; name: string; desc: string }[] = [
  { id: 'brave', name: 'Brave Browser', desc: 'Built on the same engine as Chrome, but blocks ads and trackers out of the box.' },
  { id: 'mullvad', name: 'Mullvad VPN', desc: 'A privacy-first VPN. You get a random account number instead of handing over an email address, and it is a flat monthly fee. Works with the kill switch in GridLock’s VPN Manager.' },
  { id: 'bitwarden', name: 'Bitwarden', desc: 'Password manager. Your vault is encrypted so that only you can read it — not even Bitwarden can.' },
  { id: 'signal', name: 'Signal', desc: 'Private messenger. Messages are scrambled so only you and the person you are texting can read them.' },
  { id: 'simplewall', name: 'simplewall', desc: 'A small firewall that lets you see which programs are talking to the internet, and block the ones you don’t want phoning home.' },
  { id: 'shutup10', name: 'O&O ShutUp10++', desc: 'A free tool that gathers every Windows privacy setting into one list so you can review and change them in bulk.' },
  { id: 'steam', name: 'Steam', desc: 'Valve’s game platform and store.' },
  { id: 'spotify', name: 'Spotify', desc: 'Music streaming. Note: Spotify’s installer refuses to run elevated — if the install fails, run it from a non-admin session.' },
];

function AppRow({ a }: { a: { id: string; name: string; desc: string } }) {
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
      <AppIcon id={a.id} />
      <div className="sec-text"><div className="sec-name">{a.name}</div><div className="sec-desc">{a.desc}</div></div>
      <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => void install()} aria-label={`Install ${a.name}`}>
        {!busy && <Download aria-hidden strokeWidth={1.75} />}{busy ? 'Installing…' : 'Install'}
      </button>
    </div>
  );
}

const TIERS: Record<Exclude<Tab, 'apps'>, { name: string; sub: string; data: RegTweak[] }> = {
  safe: { name: 'Safe', sub: 'Looks, privacy and clean-up. Nothing here can break anything.', data: SAFE },
  advanced: { name: 'Advanced', sub: 'Privacy and update settings that genuinely change how Windows behaves.', data: ADVANCED },
  caution: { name: 'Caution', sub: 'Each of these gives something up. Read the description before flipping one.', data: CAUTION },
};

function tabOf(id: string | null): Tab | null {
  if (!id) return null;
  if (id === 'tw-restorepoint') return 'safe';
  for (const t of ['safe', 'advanced', 'caution'] as const) if (TIERS[t].data.some((d) => d.id === id)) return t;
  return ACTIONS.find((a) => a.id === id)?.tab ?? SPECIAL.find((s) => s.id === id)?.tab ?? null;
}

const FOCUSABLE = ['tw-restorepoint', ...ACTIONS.map((a) => a.id), ...SPECIAL.map((s) => s.id)];

function TierCard({ tab }: { tab: Exclude<Tab, 'apps'> }) {
  useRowFocus(FOCUSABLE);
  const special = SPECIAL.filter((s) => s.tab === tab);
  const actions = ACTIONS.filter((a) => a.tab === tab);
  const n = TIERS[tab].data.length + special.length + actions.length;
  const Icon = tab === 'caution' ? TriangleAlert : tab === 'advanced' ? SlidersHorizontal : ShieldCheck;
  return (
    <div className="card">
      <div className="card-title"><Icon aria-hidden strokeWidth={1.75} />{TIERS[tab].name}<span className="meta">{n} {n === 1 ? 'setting' : 'settings'}</span></div>
      <div className="opt-card-sub">{TIERS[tab].sub}</div>
      <TweakRows key={tab} tweaks={TIERS[tab].data} auditTag="TWEAK" />
      {special.map((s) => (s.id === 'tw-classicmenu' ? <ClassicMenuRow key={s.id} /> : <UltimateRow key={s.id} />))}
      {actions.map((a) => <ActionRow key={a.id} a={a} />)}
    </div>
  );
}

export function SystemTweaks() {
  const [tab, setTab] = useState<Tab>(() => tabOf(pendingTweak()) ?? 'safe');

  return (
    <>
      <div className="page-header">
        <div className="page-title">System Tweaks</div>
        <div className="page-sub">Hand-picked Windows settings sorted by risk. Every switch is a real change, and every one can be undone.</div>
      </div>

      <div className="alert alert-info">
        <span className="alert-icon"><ShieldCheck size={16} strokeWidth={1.75} aria-hidden /></span>
        <div>
          <b>Safe with anti-cheat.</b> Nothing here touches Secure Boot, TPM, memory integrity or system drivers — these are ordinary
          Windows settings that Easy Anti-Cheat, BattlEye, Vanguard and Ricochet are fine with.
        </div>
      </div>

      <Seg<Tab>
        label="Risk tier"
        value={tab}
        onChange={setTab}
        options={[
          { id: 'safe', label: 'Safe', icon: ShieldCheck },
          { id: 'advanced', label: 'Advanced', icon: SlidersHorizontal },
          { id: 'caution', label: 'Caution', icon: TriangleAlert },
          { id: 'apps', label: 'App installer', icon: Download },
        ]}
      />

      {tab !== 'apps' && (
        <>
          <div className="card"><RestorePointCard /></div>
          <TierCard key={tab} tab={tab} />
        </>
      )}
      {tab === 'apps' && (
        <div className="card">
          <div className="card-title"><Download aria-hidden strokeWidth={1.75} />App installer<span className="meta">{APPS.length} apps</span></div>
          <div className="opt-card-sub">
            Installed with <code>winget</code>, the package manager built into Windows — straight from the official source, no bundled extras.
            The full catalog of 150+ apps is in DeBloater → App installer.
          </div>
          {APPS.map((a) => <AppRow key={a.id} a={a} />)}
        </div>
      )}
    </>
  );
}
