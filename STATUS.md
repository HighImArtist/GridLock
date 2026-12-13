# GridLock — status

Updated 2026-12-13 (version 1.3.0; earlier: security review fixes of 2026-12-04: [SECURITY.md](SECURITY.md)).
Architecture and safety model: [ARCHITECTURE.md](ARCHITECTURE.md). Live
tests on the development PC: [TESTLOG.md](TESTLOG.md).

**Legend:** done = implemented, wired into the UI and covered by tests;
deviation = done, but it works differently from the legacy app (reason given);
dropped = no meaning on that OS (reason given).
"Tested" means automated tests on Linux (fake system roots, a simulated
Windows `winsim`, offscreen UI tests) and, since 1.2, a live run of every
switch, lever and action on two throwaway machines: an Ubuntu 26.04 virtual
machine and a Windows Server 2025 machine (see "New in 1.2" and
[TESTLOG.md](TESTLOG.md)). **Nothing has run on AMD hardware, and nobody has
used the Windows interface by hand on a real PC.**

## New in 1.3.0 (2026-12-13)

- **Windows: remove any installed program.** DeBloater → App manager →
  Installed programs lists every program in Settings > Apps (the machine's 64-
  and 32-bit Uninstall keys and the user's), read straight from the registry, so
  winget is no longer needed. Remove starts the program's own uninstaller as
  Settings does (Windows Installer programs with `msiexec /x {code}`), asks for
  admin rights for whole-PC programs only, waits for the uninstaller and any copy
  it hands off to, then checks that the entry is gone. Never listed: Visual C++,
  .NET, DirectX and App runtimes, Edge and WebView2, WSL, WireGuard, PowerShell,
  the NVIDIA/AMD graphics driver, GridLock itself, Windows components and updates.
  Replaces 1.1.1's winget removal, which only knew GridLock's own catalog.
- **Updates over HTTPS** (new Updates page, banner on every page). Checked at
  start and every six hours unless switched off. Releases carry a signed
  `gridlock-update.json` (Ed25519, key only in the release workflow; public key
  in `packaging/update-public-key.txt`). Windows: the Setup is downloaded, locked,
  checked and started with `/S /RELAUNCH`; GridLock closes and the Setup starts it
  again. Linux: the helper takes only the version number, downloads and checks the
  archive itself and installs the same files as install.sh.
- `gridlock --version`.
- Releases before 1.3.0 have no updater: update those once by hand (Setup.exe or
  the install command).

## Fixed in 1.2.1 (2026-12-07)

- **Windows: GridLock did not start on a normal PC.** 1.2.0's programs needed
  `VCRUNTIME140.dll` (Visual C++ Redistributable), which Windows does not ship; the
  test runners had it, so the release tests passed. The C runtime is now linked into
  every .exe (checked: no runtime DLL in the import table).
- **Windows: no window without OpenGL** (virtual machines, remote desktop, the basic
  display driver). The window now draws through Direct3D 12 (wgpu), which falls back
  to Windows' own software renderer.
- **New: `GridLock-Setup-x86_64.exe`**, a normal Windows installer (NSIS): Program
  Files, Start menu and desktop shortcuts, Settings > Apps entry, silent `/S`.
  Tested on a clean Windows Server 2025 runner without a graphics card: install,
  window, report, removal.

## New in 1.2 (2026-12-06)

| Feature | Linux | Windows |
|---|---|---|
| Click a row's text for a plain explanation ("In plain words", "Good for", "Keep in mind", and for switches what changes on this PC and how to undo it) | done: 208 explanations cover every switch, lever, action, NVIDIA setting and game option; a test fails when one is missing | done, same test on the Windows catalog |
| NVIDIA driver update (Troubleshooter → Drivers) | done: shows the driver in use, what the distribution offers and NVIDIA's newest; "Update" upgrades the installed driver packages with apt and nothing else. Never NVIDIA's `.run` installer. A real upgrade ran in the VM | done: NVIDIA's newest for the card, downloaded from NVIDIA, opened only when Windows trusts the signature and the signer is NVIDIA Corporation. Download, check and installer start ran on real Windows |
| Live test of everything (`tests/live_all.rs`, `tests/live_jobs.rs`, `tools/live/`) | 17 switches, 2 levers, 28 action checks in the VM; all pass or are refused for a stated reason (hardware a VM does not have) | 86 switches, 3 to 5 levers, 54 action checks. All pass except one switch that is refused (AMD-only) and the hour-long Defender full scan, which was not run |

Bugs the live runs found, all fixed in 1.2:

- Linux: connecting a VPN failed on Ubuntu 24.10 and newer. AppArmor lets
  `wg-quick` read configs only in `/etc/wireguard`; GridLock keeps them in
  `/etc/gridlock/vpn`. The config is now handed over as a marked copy in
  `/etc/wireguard` while the tunnel is up.
- Linux: undoing the CAKE upload shaper failed on an interface that had
  `pfifo_fast` before.
- Linux: an app installed with Flatpak for one account could not be removed
  (the helper runs as root and looked only at system-wide apps).
- Linux: lists longer than 40 lines were cut, so most apt packages showed as
  not installed, and long firmware and service lists were incomplete.
- Linux: "Restart networking" only knew NetworkManager; it now restarts
  systemd-networkd where that runs instead.
- Both: two marks in the latency chart's legend showed as empty boxes on a
  system without a symbol font. They are plain characters now, and a test
  checks every character in GridLock's own text against the fonts it brings
  along.
- Linux: the latency page showed "Link -1 Mbps" for an adapter that reports
  no speed.
- Windows: the telemetry-tasks action switched off every task in two folders
  although it names two, and failed on one Windows protects. It now touches
  the two named tasks and says which one Windows keeps on.
- Windows: installing a driver update that is no longer offered answered
  "Done".
- Windows: the network reset reported failure for one setting Windows often
  refuses, and a repair made of several tools looked only at the last one.
- Windows: without a working graphics driver GridLock closed without a
  word. It now shows a message that says why.

Released as 1.2.0 on 2026-12-06.

## New in 1.1 (2026-12-06)

Sources for every claim: [EVIDENCE.md](EVIDENCE.md).

| Feature | Linux | Windows |
|---|---|---|
| Evidence labels on Game FPS Boost; "Boost everything" limited to switches with evidence | done, tested | done, tested under wine |
| Game Profiles page | done: Steam (native, snap, Flatpak) and Heroic (native, Flatpak), four options per game; tested on fixture files and read-only on this PC | done: per-game fullscreen optimizations and graphics card; registry round trip tested under wine |
| Gaming readiness checks, install GameMode or MangoHud | done; GameMode install and its group step run as root on Ubuntu 24.04 (GitHub runner) and by hand on Ubuntu 26.04 | not applicable |
| Desktop switches | 4 KDE Plasma switches, tested on fake settings files | 6 added registry switches, policy-checked |

1.1.2 (2026-12-06): GameMode 1.8 and newer only lets members of the group
`gamemode` change the processor's speed setting, and the apt install can
leave that group uncreated. GridLock reported GameMode as installed anyway.
The check is now a warning in that state, the Install button also creates the
group and adds the account, and Game Profiles has an "Add me" button for PCs
where GameMode is already installed.

1.1.1 (2026-12-06): DeBloater on Windows removes an installed catalog
program through `winget uninstall` (exact id; runtimes, Edge, WSL and
WireGuard excluded). Tested on a real Windows Server 2025 machine: install
Notepad++ through GridLock, listed, removed, gone. That first run of the unit
tests on real Windows also found and fixed a case-sensitive match in the
anti-cheat service detection.

Deviation: "Boost everything" no longer turns on the switches without a
measured gain (10 on Windows, swappiness on Linux). They remain as single
switches in their own section.

Not done in 1.1: no new overclocking levers (nothing further had evidence
behind it), no frame cap, no gamescope options, and the Windows kill switch
is still WireGuard's own.

## Feature parity with the legacy app (README modules + the extra pages)

The 18-panel layout, sidebar groups and command palette (Ctrl+K) are the
legacy ones.

| Legacy module | Linux | Windows | Notes |
|---|---|---|---|
| Dashboard | done | done | Specs, live CPU/RAM/GPU strip with history, protection summary, recent events. |
| System Monitor | done | done | Grouped process table, filter, sort, pause, kill with protected-process gate. |
| Security Center | done | done | Posture checks + hardening score; hardening switches (Linux 8, Windows legacy set); Windows: Defender quick/full scan with ETA progress, Protection boosters (switches, recommended set, strict ones confirm their caveat, passive-mode warning), Reputation page; GridLock protections (kill switch, interceptor, VirusTotal BYOK, "no updater"); audit log. Linux: ClamAV instead of Defender. |
| EXE Interceptor | done | done | Legacy layered verdict, quarantine, VirusTotal (4/min, key in Credential Manager / Secret Service). Watches with `notify` like the legacy app (ReadDirectoryChangesW / inotify): a new file is checked about a second after it settles, with a 2 s poll underneath in case the watcher can't start. Manual scan: Browse and scan… (system file dialog), a typed path, drag and drop, or a recent download. |
| VPN Manager | done | deviation | Connection card (state, tunnel, live down/up, ping), locations ranked by ICMP ping with country/label, connect / disconnect / reconnect / change location (one consent prompt, old tunnel restored if the new one fails), import (bound to the config's SHA-256), forget. Kill switch: Linux = GridLock's nftables switch (resolve-before-block, endpoint pinning, forwarded traffic included, re-armed on a location change, live check against the kernel). Windows = WireGuard's own "Block untunneled traffic" per tunnel (design decision), not the legacy WFP session: it blocks only while its tunnel runs, so not while disconnected and not for the short moment of a location change or restart (stated in the app; SECURITY.md #4). |
| NVIDIA Optimizer | deviation | done | Windows: NVAPI DRS global-profile levers (7 settings incl. OpenGL-only group), one-click perf set, GPU selector (per-app DirectX GPU preference), driver info, before/after FPS proof. Linux: the same levers as keys of a GridLock application profile in `~/.nv/nvidia-application-profiles-rc` (OpenGL driver keys; no PowerMizer or pre-rendered-frames key exists); GPU selector is PRIME guidance (Linux picks the GPU per launch). |
| AMD Optimizer | done | done | Windows (design decision): read-only detection and telemetry, Ryzen core parking (power plan), Radeon ULPS toggle, capability-gated. Linux: amdgpu performance level, power profile, power cap, X3D cache mode, EPP; OverDrive read-only (needs a kernel parameter GridLock won't set). |
| Overclock Suite | done | done | Hardware-scanned, clamped NVIDIA profiles (core/memory offsets, power limit, fixed fan), throttle status, CPU tune levers, FPS proof. Out-of-range input is refused, never clamped silently. |
| System Tweaks / Registry Editor (Kernel Settings on Linux) | done | done | Windows: the legacy registry catalog (75 rows, generated verbatim) in its tiers, allowlist + deny-list. Linux: 15 runtime tweaks (power profile, governor, max_map_count, split-lock, swappiness, I/O schedulers, BBR, sysctl hardening). |
| FPS Boost | done | done | "Boost everything" / "Revert all"; Windows leaves dual-CCD X3D settings alone; Linux "Gaming" bundle. One consent prompt per bundle, one restore point per tweak. FPS proof card. |
| MSI / IRQ Affinity | deviation | done | Windows: per-device MSI mode (boot disk refused, anti-cheat gate) arming the boot watchdog; IRQ core pinning. Linux: `/proc/irq/*/smp_affinity_list` levers only; MSI is already the kernel default. |
| DeBloater | deviation | done | Windows: curated Appx removal + winget installer. Linux: curated Flatpak/Snap/APT removal and Flatpak installer (the distro-package equivalent). |
| Restore Points | done | done | Inline undo for every change, restore-all, per-bundle restore, boot-watchdog card; Windows System Restore point action. |
| Troubleshooter | done | done | Diagnose (findings with fixes, incl. Windows Settings pages), repairs (sfc/dism/chkdsk/netsh/… on Windows; journal, fwupd, … on Linux), drivers (Windows Update driver search, Device Manager / Optional updates links) and firmware, Windows troubleshooter packs, anti-cheat check. |
| Display & Monitors | deviation | done | Windows: legacy Win32 code (mode, primary, topology, HDR, gamma). Linux: kscreen-doctor / wlr-randr / xrandr; KDE has no clone or gamma, wlroots exposes modes only. Every layout change reverts after 15 s unless kept. |
| Theme Builder | done | done | Live accent recolor + desktop guide. |
| Network & Latency | deviation | done | Bufferbloat test with phases, grades, timeline, history (on disk, not localStorage), suggestions with levers (Windows: DO cap, QoS throttle as an action pair, TCP autotuning cap, Wi-Fi power; Linux: CAKE shaper sized from the last test, Wi-Fi power save), router guide, myths. |
| Game path test | deviation | deviation | A/B session (ABBA rounds, 2–5 pairs) with comparison and settings diff. Server detection: Windows needs GridLock elevated (ETW capture); Linux sees connected UDP sockets only, no packet rates. |
| Before/after FPS proof | deviation | done | Windows: PresentMon capture with the legacy app's PresentMon 1.10.0, bundled by the release (official file, SHA-256 pinned in the workflow and checked again before it runs). Linux: reads the MangoHud log the user starts with the log key (GridLock can't hook a running game). |
| Boot watchdog | n/a | done | `gridlock-svc`: LocalSystem service, armed only by reboot-to-revert levers (MSI mode). Locks its ProgramData folders before trusting the marker, commits once a user reaches the console desktop, replays the undo writes after the failed-boot threshold. Linux needs none: admin changes there are runtime state. |
| Simulation / dry run | done | done | `--sim <dir>`, `--probe` read-only report. |

### Deviations not tied to one page

- Admin changes on Windows: one UAC prompt per change, no always-on
  service (design decision); the watchdog service is installed only from
  Program Files. Requests that lower protection or move VPN traffic are
  confirmed a second time in the helper's own window.
- Admin changes on Linux: one polkit action per request kind, so the
  password prompt names the request.
- File picker: the system dialog (`rfd`: Explorer's on Windows, the desktop
  portal's on Linux) for Browse and scan and the GPU preference; captures
  still take a program name, as in the legacy app.

### Dropped on Linux (no meaning there)

- Windows registry tweaks (Game DVR/Bar/Mode, fullscreen optimizations,
  HAGS, MMCSS, Power Throttling, visual effects, telemetry policies): no
  central equivalent; Linux telemetry is per-distro and opt-in.
- Windows services / scheduled tasks, Appx, winget, WDAC Policy Guard,
  Defender boosters, Malwarebytes, Windows troubleshooter packs, System
  Restore: Windows components. Linux equivalents are listed above where
  they exist (ClamAV, Flatpak/Snap/APT, journal/fwupd repairs).
- MSI mode: MSI/MSI-X is already the kernel default; only IRQ placement is
  offered.
- Per-app GPU preference store: Linux chooses the GPU per launch (PRIME).
- WFP: the Linux kill switch is nftables.
- Boot watchdog: nothing GridLock changes on Linux survives a reboot.

## Live tests on this PC

See [TESTLOG.md](TESTLOG.md). Done: the power-profile round trip through
the engine, and a read-only report of every Linux tweak's live state and
refusals. Root-level round trips (`tools/live-linux-root.sh`, 2026-12-04
15:36): 10 tweaks/bundle and 4 helper refusals, all passed, every value
verified back at its original.

## Verification

See the final section of TESTLOG.md for the last full run (build, tests,
clippy on both targets, advisory check).

## Security review (2026-12-04)

14 findings, all addressed; Windows kill-switch gap (#4) narrowed and
documented rather than closed. Details, tests and the Windows checks still
to do: [SECURITY.md](SECURITY.md).

## Untested

- NVIDIA's installer running to the end on a PC with an NVIDIA card (the
  test machines have none; it was started and seen running).
- The Linux NVIDIA update on a PC with the driver loaded (the VM upgrade
  moved real packages, but no kernel module was in use).
- Windows: "Block untunneled traffic" with a tunnel up (it would cut the
  test machine off), the `gridlock-svc` boot watchdog across a real
  restart, NVAPI levers, display changes, the latency test (the test
  machine's address was rate-limited), the UAC helper's own
  confirmation window (the live run talks to the helper code in-process as
  administrator), the Defender full scan.
- The Windows window on a graphics card, used by hand (on the test machine
  it opened on Mesa's software renderer).
- Linux: power profile, CPU governor, I/O scheduler, IRQ and GPU levers are
  refused in the VM (no such hardware there); they were tested on this PC in
  1.0 (TESTLOG.md). KDE switches were checked with KDE's own config reader,
  not on a running Plasma session.
- AMD on real hardware (sysfs levers are tested on fake sysfs only).
- MangoHud captures.

## Dependencies (exact pins)

eframe / egui_kittest 0.37.0, nvml-wrapper 0.13.0, sysinfo 0.40.3,
windows 0.62.2, serde 1.0.229, serde_json 1.0.154, thiserror 2.0.21,
tempfile 3.27.0, sha2 0.10.9, ring 0.17.14 (Ed25519 check of updates; was already in the tree through rustls), ureq 3.5.2, zbus 5.19.0, libc 0.2.191,
notify 8.2.2 (EXE Interceptor watch), rfd 0.17.2 (file dialog; xdg-portal
backend on Linux). Bundled with the Windows release: Intel PresentMon 1.10.0.
Toolchain pinned in `rust-toolchain.toml`.
