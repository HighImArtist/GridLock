// Repair catalog + the module-level job that runs them. Shared by the Repair
// tab and the Diagnose tab's "Fix" buttons, so a fix started from a finding
// shows up (and blocks a second run) in the Repair tab too. The backend only
// accepts these ids (troubleshoot.rs `repair_cmd`); nothing here composes a
// command line.
import {
  Brush, FileSearch, Globe, HardDrive, Images, LayoutGrid, Printer, RefreshCw, ShoppingBag, Trash2, Volume2, Wifi, Wrench,
  type LucideIcon,
} from 'lucide-react';
import { invoke } from '../../ipc';
import { showNotif } from '../../ui/notify';
import { addAudit } from '../../ui/audit';
import { showConfirm } from '../../ui/confirm';
import { createStore } from '../../ui/jobs';

export interface RepairResult { ok: boolean; label?: string; output?: string; error?: string; needs_admin?: boolean }

export interface Repair {
  id: string;
  label: string;
  desc: string;
  mins: string;
  icon: LucideIcon;
  admin: boolean;
  group: 'windows' | 'fixes';
  confirm?: string;
}

export const REPAIRS: Repair[] = [
  { id: 'dism_check', group: 'windows', admin: true, icon: FileSearch, label: 'DISM CheckHealth', mins: 'seconds', desc: 'A quick look at whether Windows has already flagged its own files as damaged. Changes nothing.' },
  { id: 'dism_scan', group: 'windows', admin: true, icon: FileSearch, label: 'DISM ScanHealth', mins: '2–10 min', desc: 'A thorough check of Windows\' own store of system files. Reports what it finds but repairs nothing.' },
  { id: 'dism_restore', group: 'windows', admin: true, icon: Wrench, label: 'DISM RestoreHealth', mins: '10–30 min', desc: 'Downloads fresh, clean copies of damaged Windows files from Microsoft and puts them back. If SFC could not fix something, run this first, then SFC again.', confirm: 'This downloads clean copies of Windows files from Microsoft to repair the damaged ones. Safe to run, but it can take 10-30 minutes and needs an internet connection.' },
  { id: 'sfc', group: 'windows', admin: true, icon: Wrench, label: 'SFC /scannow', mins: '5–20 min', desc: 'Checks every core Windows file against a known-good copy and repairs any that have been damaged or replaced. The first thing to try when Windows is misbehaving.', confirm: 'This checks and repairs all of Windows\' core files. It is safe to run, but it takes 5-20 minutes and you should not interrupt it once it starts.' },
  { id: 'chkdsk', group: 'windows', admin: true, icon: HardDrive, label: 'CHKDSK C: /scan', mins: '2–15 min', desc: 'Checks your C: drive for errors. Safe to run while you carry on working - it does not lock the drive or need a restart.' },
  { id: 'dism_cleanup', group: 'windows', admin: true, icon: Brush, label: 'Component cleanup', mins: '5–20 min', desc: 'DISM StartComponentCleanup: removes superseded copies of updated Windows components, freeing space in WinSxS. Fixes some update errors (0x800F0988).', confirm: 'This removes old, replaced versions of Windows components. Safe, but updates installed before it runs can no longer be uninstalled. Takes 5-20 minutes.' },
  { id: 'wu_reset', group: 'windows', admin: true, icon: RefreshCw, label: 'Windows Update reset', mins: '~1 min', desc: 'Clears out Windows Update\'s downloaded files and restarts it. Fixes updates that are stuck, failing or repeatedly downloading.', confirm: 'This clears out Windows Update and restarts it. Any updates that were part-way downloaded will start downloading again.' },
  { id: 'temp_clean', group: 'fixes', admin: false, icon: Trash2, label: 'Clear temp files', mins: '~1 min', desc: 'Deletes temporary files older than a day from your temp folder and Windows\\Temp (the latter needs admin). Files in use are skipped; reports the space freed.' },
  { id: 'net_reset', group: 'fixes', admin: true, icon: Wifi, label: 'Network stack reset', mins: 'seconds', desc: 'Rebuilds all of Windows\' networking settings from scratch. The usual fix when you have no internet after a VPN or proxy has messed things up.', confirm: 'This rebuilds your networking settings. Your connection will drop for a moment, and you should restart afterwards to finish the job. VPN or proxy software may need setting up again.' },
  { id: 'dns_renew', group: 'fixes', admin: true, icon: Globe, label: 'Flush DNS and renew IP', mins: 'seconds', desc: 'Clears cached website addresses and asks your router for a fresh IP address. Fixes sites that will not load or "DNS server not responding".' },
  { id: 'audio_restart', group: 'fixes', admin: true, icon: Volume2, label: 'Restart audio services', mins: 'seconds', desc: 'Restarts Windows Audio and Audio Endpoint Builder. Fixes no sound, crackling or a device that vanished, without a reboot.' },
  { id: 'spooler_reset', group: 'fixes', admin: true, icon: Printer, label: 'Reset print spooler', mins: 'seconds', desc: 'Stops the print spooler, clears stuck print jobs, and starts it again. Fixes a print queue that will not clear.', confirm: 'This cancels every print job waiting in the queue, including ones that have not printed yet.' },
  { id: 'store_reset', group: 'fixes', admin: false, icon: ShoppingBag, label: 'Microsoft Store cache reset', mins: '~30 sec', desc: 'Runs WSReset to clear the Microsoft Store cache. Fixes Store apps that will not download, update or open. The Store opens when it is done.' },
  { id: 'icon_cache', group: 'fixes', admin: false, icon: Images, label: 'Rebuild icon and thumbnail cache', mins: 'seconds', desc: 'Deletes the icon and thumbnail caches so Windows rebuilds them. Fixes blank, wrong or outdated icons and thumbnails.', confirm: 'Explorer (taskbar, desktop and open folder windows) will close and restart. Save anything in open File Explorer windows first.' },
  { id: 'shell_reregister', group: 'fixes', admin: false, icon: LayoutGrid, label: 'Re-register Start menu', mins: 'seconds', desc: 'Re-registers the Start menu and shell packages for your account only, from their installed copies. Fixes a Start menu or Action Center that will not open.', confirm: 'Re-registers the Start menu and shell experience packages for your user account. The Start menu may flicker or restart.' },
];

// Repair job state lives at module level so it survives navigating away: an
// SFC/DISM run can take 30 minutes, and the backend has no lock of its own.
export const repairJob = createStore<{ running: boolean; id: string | null; status: string; console: string | null }>({ running: false, id: null, status: '', console: null });

async function runRepair(r: Repair) {
  // Read the store, not a render snapshot: a confirm dialog may have been open
  // while another repair started.
  if (repairJob.get().running) { showNotif('A repair is already running', '⚠'); return; }
  repairJob.set({
    running: true,
    id: r.id,
    status: `Running ${r.label} — expected ${r.mins}. Leave this running; output appears when it finishes.`,
    console: `> ${r.label}\nworking…`,
  });
  addAudit('TROUBLESHOOT', `${r.label} started`, 'info');
  const res = await invoke<RepairResult>('ts_repair', { target: r.id });
  repairJob.set({
    running: false,
    id: null,
    status: '',
    console: `> ${res?.label ?? r.label}\n${res?.output || ''}${res?.error ? `\n[stderr] ${res.error}` : ''}`.trim(),
  });
  if (res?.ok) {
    showNotif(`${res.label ?? r.label}: finished`, '✓');
    addAudit('TROUBLESHOOT', `${res.label ?? r.label} finished`, 'ok');
  } else if (res?.needs_admin) {
    showNotif(res.error || 'Restart GridLock as administrator', '⚠');
  } else {
    showNotif(res?.error || 'Repair failed', '✕');
    addAudit('TROUBLESHOOT', `${r.label}: ${res?.error ?? 'failed'}`, 'warn');
  }
}

/** Run a repair by id, asking first when it has a confirm text. */
export function requestRepair(id: string) {
  const r = REPAIRS.find((x) => x.id === id);
  if (!r) return;
  if (r.confirm) showConfirm(`Run ${r.label}?`, r.confirm, () => void runRepair(r));
  else void runRepair(r);
}
