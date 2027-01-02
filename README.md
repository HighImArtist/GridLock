# GridLock

> System optimizer · Security hardener · VPN manager, for Linux and Windows

[![Latest release](https://img.shields.io/github/v/release/HighImArtist/GridLock?label=version)](https://github.com/HighImArtist/GridLock/releases/latest)
![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-informational)
![Language](https://img.shields.io/badge/language-Rust-orange)
![License](https://img.shields.io/badge/license-MIT-green)

GridLock tunes a PC for gaming and performance, hardens its security and runs a
WireGuard VPN with a kill switch, on Linux and Windows, NVIDIA and AMD. It is
written fully in Rust, interface included: one native binary (egui), no web
view, no Node.

It changes system settings, so it is built to be safe first: every change can be
undone, and anything it can't verify as safe, it refuses. Click the text of any
switch or button and it explains, in plain words, what it does, what it is good
for and what to keep in mind.

<p align="center"><img src="docs/hero.webp" alt="GridLock" width="100%"></p>

<table>
  <tr>
    <td width="50%" align="center"><a href="docs/fps-boost.webp"><img src="docs/fps-boost.webp" alt="Game boost: every switch says what tests show for it"></a><br><sub>Game boost: every switch says what tests show for it</sub></td>
    <td width="50%" align="center"><a href="docs/vpn.webp"><img src="docs/vpn.webp" alt="VPN: tunnels, locations and the kill switch"></a><br><sub>VPN: tunnels, locations and the kill switch</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="docs/dashboard.webp"><img src="docs/dashboard.webp" alt="Overview"></a><br><sub>Overview</sub></td>
    <td width="50%" align="center"><a href="docs/displays.webp"><img src="docs/displays.webp" alt="Screens"></a><br><sub>Screens</sub></td>
  </tr>
</table>

<p align="center"><sub>Pictures made in simulation mode, on a made-up PC.</sub></p>

## Modules

| Module | What it does |
|---|---|
| **Overview** | Live CPU, RAM and GPU metrics, protection summary, hardening score, recent events |
| **What's running** | Grouped process table with filter, sort and a protected-process gate on kill |
| **Protection** | Posture checks, hardening switches, hardening score; Defender scans on Windows, ClamAV on Linux |
| **Download safety** | Watches new downloads, layered verdict and quarantine, optional VirusTotal (your own key, kept in the OS credential store) |
| **VPN** | WireGuard tunnels, ping-ranked locations, kill switch (nftables on Linux; on Windows WireGuard's block-untunneled, which only blocks while the tunnel is connected) |
| **NVIDIA** | Latency and image-quality levers, GPU selector, driver info, before/after FPS proof |
| **AMD** | Linux: amdgpu performance level, power profile and cap, X3D cache mode, EPP. Windows: detection, Ryzen core parking, ULPS |
| **Clocks and fans** | Hardware-scanned, clamped GPU profiles and throttle status; out-of-range input is refused, never silently clamped |
| **Switches** | Windows: allowlisted registry catalog, plus a Speed tab on the Registry page with a one-click "Make Windows snappy" (instant right-click menu, no menu and hover delays, no animations, faster folders). Linux: runtime tweaks (power profile, swappiness, split-lock, I/O scheduler, sysctl hardening, ...) and KDE Plasma desktop switches |
| **Game boost** | Every switch labelled with what tests show for it ([EVIDENCE.md](EVIDENCE.md)); "Boost everything" turns on only the ones with evidence, one restore point per tweak |
| **My games** | Settings bound to one game. Linux: Steam and Heroic games with per-game GameMode, MangoHud, NVIDIA Smooth Motion and threaded OpenGL, plus gaming readiness checks. Windows: per-game graphics card and fullscreen optimizations |
| **Interrupts** | Windows: per-device MSI mode (anti-cheat gated) and interrupt pinning. Linux: IRQ affinity |
| **Apps** | Windows: curated Appx removal, winget installer, and removal of any program in Settings > Apps with its own uninstaller (runtimes, Edge, WSL, WireGuard, the graphics driver and GridLock itself are protected). Linux: curated Flatpak, Snap and APT |
| **Undo** | Undo for every change, per bundle or everything at once |
| **Fix problems** | Diagnose and repair: sfc, DISM, chkdsk, netsh on Windows; journal, failed units, firmware on Linux. NVIDIA driver updates: on Windows NVIDIA's newest driver, downloaded from NVIDIA and signature-checked before its installer opens; on Linux the driver packages of your distribution |
| **Screens** | Resolution, refresh rate, primary display, HDR; layout changes revert after 15 s unless kept |
| **Connection** | Bufferbloat test with grades and history, suggested fixes, A/B game-path test |
| **Colours** | A colour for each part, or one for all of it |
| **Updates** | Checks GitHub for a new version over HTTPS (at start and every six hours, can be switched off) and installs it in one click, only when its signature matches GridLock's release key |

## How it stays safe

- **Usermode only.** No kernel drivers.
- **Unprivileged interface.** The app runs as you. Admin changes go through a
  separate helper that asks for your password every time (polkit on Linux, UAC
  on Windows) and accepts identifiers only, never a path or a value. The
  Linux prompt names the request; on Windows, requests that lower protection
  (kill switch off, undo everything, VPN changes) are confirmed a second
  time in the helper's own window.
- **Reversible by design.** The original value is saved before every write and
  read back after it. Every change can be undone.
- **Nothing survives a bad boot.** On Linux every admin change is runtime state
  that a reboot resets. On Windows, a watchdog service rolls back a
  reboot-to-revert change if the system fails to reach the desktop.
- **Fail-closed.** If a check errors, or anti-cheat can't be ruled out, the risky
  option stays off. Settings owned by another tool (such as power-profiles-daemon)
  are left alone.
- **Hard limits.** Secure Boot, Code Integrity and anti-cheat settings are never
  touched. Inputs are allowlisted or clamped; nothing free-form reaches a shell.
- **No embedded secrets.** API keys live in the OS credential store.
- **Signed updates.** Every release carries `gridlock-update.json`, signed with
  an Ed25519 key that only the release workflow holds. GridLock installs an
  update only when that signature matches the public key built into it and
  the download has the size and SHA-256 the signed file names. The update
  check is the only network request GridLock makes by itself; it goes to
  github.com and can be switched off on the Updates page.
- **Hardened process start.** On Windows DLLs load from System32 only, and
  every program GridLock starts runs by absolute path with a rebuilt
  environment, never the one your account can edit. The Linux helper does
  the same.

Design and reasons: [ARCHITECTURE.md](ARCHITECTURE.md).

## Install

**Linux** (x86_64; asks for your sudo password once):

```sh
curl -fsSL https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.sh | sh
```

**Windows** (x64, Windows 10 or 11): download
[GridLock-Setup-x86_64.exe](https://github.com/HighImArtist/GridLock/releases/latest/download/GridLock-Setup-x86_64.exe)
and run it. It asks for admin rights once, installs into `Program Files\GridLock`, adds
Start menu and desktop shortcuts, and can be removed from Settings > Apps. Windows
SmartScreen may warn because the file is not code-signed: click **More info → Run anyway**.

Or in PowerShell (asks for admin rights once):

```powershell
irm https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.ps1 | iex
```

Or download the file for your system from
[Releases](https://github.com/HighImArtist/GridLock/releases/latest), unpack it and run
`./install.sh` (Linux) or double-click `install.cmd` (Windows). Both installers check
the download against the release's `SHA256SUMS` before installing anything.

| | Linux | Windows |
|---|---|---|
| App | `/usr/bin/gridlock` | `Program Files\GridLock\gridlock.exe`, Start menu shortcut (Setup.exe: also a desktop shortcut) |
| Admin helper | `/usr/libexec/gridlock/gridlock-helper`, run through polkit | `gridlock-helper.exe` next to the app, run through UAC |
| Boot watchdog | not needed | `gridlock-svc.exe`, registered only when a change needs it |

To remove it:

```sh
curl -fsSL https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.sh | sh -s -- --uninstall
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.ps1))) -Uninstall
```

Uninstalling keeps your restore points (`/var/lib/gridlock`, `ProgramData\GridLock`),
so undo your changes from **Undo** in the app first. Without the helper
the app still runs: monitoring, checks and per-user changes work, and admin
changes say why they are unavailable.

The Windows build is tested by the release workflow on a clean Windows runner,
but not yet on a real PC.

## Build from source

Rust is pinned in `rust-toolchain.toml`.

```sh
cargo build --release -p gridlock-app -p gridlock-helper    # add -p gridlock-svc on Windows
./install.sh                                                  # installs this build (Linux)
```

On Windows, build with the MSVC toolchain and put `gridlock.exe`,
`gridlock-helper.exe` and `gridlock-svc.exe` together with `install.ps1` in one
folder, then run `install.ps1` there. Releases are built by
`.github/workflows/release.yml` when a `v*` tag is pushed. Details for Linux:
[packaging/linux/README.md](packaging/linux/README.md).

Try it without touching your system:

```sh
gridlock --probe                   # read-only report of what GridLock sees
gridlock --sim "$(mktemp -d)"      # every read and write stays inside that new folder
```

## Status

- **Tested on Linux:** 300 automated tests, and every switch, lever and action
  run for real in a throwaway Ubuntu 26.04 virtual machine through the installed
  helper and polkit: applied, checked with the system's own tools, undone,
  checked again. That includes a WireGuard tunnel with the kill switch, the
  firewall tried from outside, and a real NVIDIA driver package upgrade.
- **Tested on Windows:** the same on a real Windows Server 2025 machine: 86
  switches, up to 5 levers and 53 action checks (sfc, DISM and CHKDSK included), a
  WireGuard tunnel, the file scanner and quarantine with Microsoft Defender, and
  the NVIDIA update from download to the installer starting. The machine has no
  graphics card, so the window itself ran there only on a software renderer.
- **Security review:** 14 findings fixed or narrowed, see [SECURITY.md](SECURITY.md).
- **Not yet tested:** AMD hardware, NVIDIA's installer finishing on a PC with an
  NVIDIA card, display changes, and the Windows interface used by hand on a
  real PC.

## License

MIT, see [LICENSE](LICENSE). Third-party attributions are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).
