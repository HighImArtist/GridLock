# GridLock — security

Fixes and this file: Claude Opus 5.5, 2026-12-04.

## Reporting a problem

Please report a vulnerability privately through a GitHub security advisory
on this repository, not in a public issue.

## Review of 1.0.0 (2026-12-04)

An internal review of the privileged paths found 14 issues. All are
addressed in the code; one (4) can only be narrowed without new Windows
filtering code, and its limit is stated in the app. Every fix has a
regression test where it can run on Linux; Windows-only code is
type-checked and clippy-clean for `x86_64-pc-windows-gnu` and its pure
logic is tested on Linux. **Nothing has run on Windows yet** (see the list
at the end).

| # | Severity | Finding | Fix | State |
|---|---|---|---|---|
| 1 | High | Windows: the elevated helper ran PowerShell with the user's environment (`HKCU\Environment`: `SystemRoot`, `PATH`, `PSModulePath`, .NET profiler variables) and called tools by bare name. | Every child process gets a rebuilt environment (`winenv`): values only from `GetSystemWindowsDirectoryW`, `GetSystemDirectoryW` and shell known folders; elevated children get an admin-only temp folder. PowerShell: absolute path, `-NoProfile`, a prologue that pins the module path to System32 / Program Files and defines `$sys32` / `$win`; script values only as `GL_*` variables. One-tool repairs (powercfg, sfc, DISM, chkdsk, ipconfig, netsh) run as System32 programs without PowerShell; scripts call `net.exe`, `ipconfig.exe`, `WSReset.exe`, `explorer.exe` by absolute path. Helper and service rebuild their own environment first thing; the Linux helper does the same (fixed `PATH`, C locale). | Fixed; needs a Windows runtime check |
| 2 | Medium | Windows: VPN import read a user-writable `pending.conf` by path after a separate link check, and deleted it by path as admin. | `vpn-import` carries the config's SHA-256 (visible in the consent prompt). The UI writes `import\<sha256>.conf` and holds it open without write/delete sharing; the helper opens it once without following a final reparse point, checks by handle that it is a plain single-link file at exactly that path, reads from that handle and compares the digest. The helper never deletes; validation errors give line numbers, never content. | Fixed; needs a Windows runtime check |
| 3 | Medium | One generic consent prompt for every request. | Linux: one polkit action per request kind, picked by pkexec from the first argument (`exec.argv1`), each with its own message plus the exact command line; no catch-all action; `auth_admin` everywhere. Windows: requests that lower protection or move traffic (undo everything, kill switch off, VPN import/up/down/switch/forget, block-untunneled off, watchdog disarm, Policy Guard disarm/audit, Defender booster off) get a second confirmation in the elevated helper's own window (Cancel by default; a config being imported shows its servers). | Fixed; Windows dialog needs a runtime check |
| 4 | Medium | Windows: WireGuard's "Block untunneled traffic" is open during a location change, a block on/off restart, and whenever the tunnel is down. | WireGuard's filters exist only while a tunnel service runs, and a second tunnel can't start under the first one's block, so the gap can't be closed without GridLock's own WFP filters (not ported). Narrowed: the new config is validated before the old tunnel stops; every answer states the gap, a target tunnel without the block, and "NO TUNNEL IS UP" when both fail; the VPN page says the switch blocks only while connected. | Partly: documented limit |
| 5 | Low | Linux: kill switch could be armed for a tunnel named like a real interface or `lo`. | Import and arm refuse `lo` and any existing interface that isn't WireGuard. | Fixed |
| 6 | Low | Linux: forwarded traffic (VMs, containers, hotspot) was not blocked. | The kill-switch table has a `forward` chain (policy drop): out only through the tunnel, replies in only from it. | Fixed |
| 7 | Low | Kill-switch status came from GridLock's own record. | New `killswitch-status` request: Linux asks the kernel (`nft list table`) and reports (and clears) a record whose table is gone; Windows reads the running tunnel's admin-only config. The helper's own decisions use the kernel's answer. The passive indicator is labelled as GridLock's record, with a Check button. | Fixed (live check on request) |
| 8 | Low | Windows: `pending.conf` with the private key could stay on disk. | The UI removes the handoff file on every path (drop guard), plus the old fixed-name file. | Fixed |
| 9 | Low | Rollback checked the target, not the value (nftables text went to `nft -f` as root). | nftables: only one `table <family> <name> { … }` block, no command words, variables or comments. sysfs/sysctl: one short token line. Windows registry: known types, at most 4 KiB. Same rules for new writes, rollback and the watchdog replay. | Fixed |
| 10 | Low | Windows registry deny-list missed escalation/persistence values. | Added: UAC prompt/admin-approval values, Session Manager boot-execute / rename / DLL-search values and its Environment / KnownDLLs / AppCertDlls keys, print monitors, network and security providers, SafeBoot, WinSock2, time providers, class filters, ServiceDll-style values, Winlogon extras, Group Policy scripts, the PowerShell policy key, a custom Windows Update server. `PromptOnSecureDesktop` stays writable: the catalog offers it as a "caution" switch with a plain warning. | Fixed |
| 11 | Low | Per-user store fell back to `/tmp/gridlock`; link check and open were separate. | No fallback (no home folder = no per-user store); store, lock and temp file opened in one step without following a link; per-user folder 0700, files 0600. | Fixed |
| 12 | Low | Windows trust decisions used `%ProgramFiles%` or skipped a path check. | Known folders everywhere (Policy Guard, quarantine, Radeon Software). `gridlock-svc install` registers only a binary directly in `Program Files\GridLock` and refuses when a `GridLockSvc` for another binary exists; the app trusts the service only when its `ImagePath` is this install. The helper itself still runs from wherever UAC starts it (the UI only starts the Program Files copy). | Fixed, except a self-check in the helper |
| 13 | Low | Windows: helper answer matched by timestamp. | The UI passes a nonce; the helper writes `helper\answer-<nonce>.json` (new file, nonce inside) and prunes its own old answers; the UI takes only its own. | Fixed |
| 14 | Info | Lever arguments with `:` `,` `+` refused before UAC; interface names could start with `-`; docs suggested a fixed `/tmp` sim folder. | The command line accepts `[A-Za-z0-9._,:+-]` per argument (the helper still applies the per-position grammar); interface names can't start with `-`; docs use `mktemp -d`. `install.sh` copying from a user-writable build folder is normal for a source install (a package should build in a clean place). | Fixed |

## Added in 1.2.0 (2026-12-06, Claude Fable 5.2)

- **NVIDIA driver look-up.** Only when "Check NVIDIA" or the install is
  pressed. GridLock fetches NVIDIA's public list of cards and asks for the
  newest driver with the card's two ids and the id of the operating system.
  Nothing else is sent. HTTPS only.
- **NVIDIA download (Windows).** The address comes from NVIDIA's answer and
  is fetched only when it is `https://<name>.download.nvidia.com/…​.exe`
  with a plain path. The file is opened so nobody can write to it, Windows
  has to trust its Authenticode signature and the signer's organisation has
  to be `NVIDIA Corporation`; otherwise it is deleted and not opened. Checked
  on real Windows: NVIDIA's file passes, a copy with changed bytes is refused
  (`Tampered`), a program signed by someone else is refused. NVIDIA's
  installer asks for administrator rights itself; GridLock's helper is not
  involved.
- **NVIDIA update (Linux).** The helper runs `apt-get update` and
  `apt-get install --only-upgrade --no-remove` for the installed packages
  built from NVIDIA's driver source (names read from dpkg, checked against a
  safe character set, never from the request). `--no-remove` makes apt stop
  instead of taking a package away. NVIDIA's `.run` file is never downloaded
  or run.
- **VPN config copy.** While a tunnel is up, its config is also in
  `/etc/wireguard/<name>.conf` (0600, first line a GridLock marker), because
  AppArmor allows `wg-quick` no other place. A file there without the marker
  is never overwritten or deleted, and a tunnel can't be imported under its
  name.

## Added in 1.3.0 (2026-12-13, Claude Opus 5.5)

- **Updater.** Fetches `gridlock-update.json` and its `.sig` from the newest
  GitHub release over HTTPS only (redirects included). The signature (Ed25519)
  must match the public key compiled in (`packaging/update-public-key.txt`); the
  manifest must name product `gridlock`, a plain `x.y.z` version newer than the
  running one, plain file names and SHA-256 values. The download must have
  exactly the signed size and SHA-256. The private key exists only as the
  repository secret `GRIDLOCK_UPDATE_KEY` and in one offline copy kept by the
  owner; whoever holds it can ship code to every GridLock that updates.
  Downgrades are refused (only newer versions pass).
- **Windows install.** The Setup is saved to `%LOCALAPPDATA%\GridLock\updates`,
  reopened with a lock that stops writes and renames, hashed again through that
  handle and started while the lock is held, so a program running as the user
  can't swap it before Windows' admin prompt.
- **Linux install.** `linux.update.install` takes only a version number
  (checked newer than the helper's own). The helper fetches and checks
  everything itself, unpacks in a fresh `/var/lib/gridlock/update` (0700) and
  replaces each file by rename; a failed download, signature or checksum
  changes nothing.
- **Program removal (Windows).** The UI names a program only by a hash of its
  registry location; the entry is re-read and checked before anything runs.
  Commands from the machine keys (admin-writable) are started with an admin
  request; commands from the user's own key run as the user only, so an entry a
  user-level program wrote can't gain admin rights through GridLock.

## Needs a check on real Windows

1. Finding 1: set `SystemRoot`, `PSModulePath` and `COR_PROFILER` in
   `HKCU\Environment` (test VM), plant a module exporting
   `Get-ScheduledTask` in `Documents\WindowsPowerShell\Modules`, run an
   admin action, and confirm none of them is used. Also confirm Windows
   PowerShell 5.1 and the repairs (sfc output decoding, DISM, chkdsk,
   netsh, net.exe, WSReset, Appx, Defender, NetQos, ScheduledTasks cmdlets)
   work with the rebuilt environment, and that `ProgramData\GridLock\helper\tmp`
   is created admin-only.
2. Finding 2: the handoff file can't be replaced, renamed or redirected
   while the UI holds it; a junction or hard link is refused; the file is
   gone after every outcome (success, cancel at UAC, cancel in the
   confirmation, validation error).
3. Finding 3: the helper (now a GUI-subsystem program started with
   `SW_SHOWNORMAL`) shows its confirmation in front, with no console
   window, and a normal-rights program can't click it (UIPI).
4. Finding 4: how long the gap is during `vpn-switch` and a block restart
   with WireGuard for Windows.
5. Finding 12: `gridlock-svc install` from and outside Program Files, and
   the `ImagePath` comparison (`REG_EXPAND_SZ` decoding).
6. Finding 13: answers per nonce, pruning, and the ProgramData DACLs as a
   real elevated helper sets them.

On Linux, still untested through real pkexec/polkit (needs the helper
installed system-wide): that pkexec picks each per-request action by
`exec.argv1` and shows `$(command_line)`, and the kill switch's forward
chain with Docker/libvirt running.

Fixes and this file: Claude Opus 5.5, 2026-12-04.
