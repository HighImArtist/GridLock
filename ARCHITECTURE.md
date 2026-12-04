# GridLock — architecture

GridLock is one Rust codebase for **Linux and Windows**, UI included. It
replaces the earlier Tauri v2 + React app (Windows only), whose features it
ports module by module.

What is done and what isn't: [STATUS.md](STATUS.md).

## Crates

| Crate | What it is | OS code |
|---|---|---|
| `gridlock-core` | The tweak model, the one apply/verify/rollback engine, the snapshot store, the helper protocol, WireGuard config validation, the kill-switch plan, the boot-watchdog brain. | none |
| `gridlock-gpu` | GPU detection, live telemetry, capability report and GPU tweaks. NVIDIA through NVML (`nvml-wrapper`, `nvidia-smi` fallback); AMD through amdgpu sysfs/hwmon on Linux; DXGI detection on Windows. | small, `cfg`-gated |
| `gridlock-platform` | The OS layer behind one facade, `Platform`: `SystemIo` implementations, tweak catalogs, posture checks, VPN, helper client, and `handle_request` (the privileged side). | `linux/`, `windows/` |
| `gridlock-app` | The window (egui), plus `--probe` (read-only JSON report) and `--sim <dir>`. Binary: `gridlock`. Runs unprivileged. | fonts, DLL hardening |
| `gridlock-helper` | The only code that runs as root / Administrator. One request per run. | elevation check |
| `gridlock-svc` | The Windows boot-watchdog service (LocalSystem, auto-start). Armed only by reboot-to-revert levers (MSI mode). The Linux build only prints that no service is needed. | Windows only |

The Windows catalog (`wincat`), registry policy (`winreg_policy`) and a
simulated Windows (`winsim`) are compiled on every OS, so the Windows tweak
logic is unit-tested on Linux. Only the thin Win32 layer in
`gridlock-platform/src/windows/` is Windows-only.

## UI framework: egui / eframe 0.37

Chosen by the previous agent and kept after review:

- **Pure Rust, one binary, no webview.** Meets "UI written fully in Rust";
  no Node, no WebView2 runtime, no HTML/JS attack surface.
- **Runs the same on Windows, X11 and Wayland** (winit + glow/OpenGL), no
  native toolkit to install. The release binary is small.
- **Testable headless.** `egui_kittest` drives the real UI code offscreen
  (wgpu) and queries it through the AccessKit tree, so the switch → preview
  → apply → restore flow is a normal `cargo test` and never opens a window.
- **Accessibility.** AccessKit gives screen-reader support on Windows and
  Linux (AT-SPI).
- **Immediate mode fits a "state is text" console** (DESIGN.md): every frame
  shows the last scan; nothing repaints unless state changed (1 s tick for
  live numbers).

Considered and not chosen: Slint (separate markup language, licence terms to
manage), iced (less mature accessibility and headless testing), GTK4-rs (C
toolkit, weak Windows story), Tauri/Dioxus-web (a webview, i.e. not a Rust UI).
Trade-off accepted: egui looks less "native" than a platform toolkit;
DESIGN.md's custom graphite theme is applied instead (`theme.rs`,
`widgets.rs`).

## The safety model (carried over from the legacy app)

Every system change goes through **one** engine (`gridlock_core::engine`):

1. **Re-derive** the plan from the live system — a tweak only says what end
   state it wants (`Tweak::desired`); nothing cached is trusted.
2. **Allowlist** every target (`SystemIo::check`): Linux — a fixed list of
   sysctl keys and sysfs attribute patterns, symlinks out of `/sys` refused;
   Windows — the legacy registry allowlist plus deny-list (VBS/HVCI, Secure
   Boot, CI, LSA, Defender, anti-cheat services, service start types,
   Run keys, Winlogon/AppInit hijacks).
3. **Snapshot before write.** All originals in one atomic store write
   (temp + fsync + rename, file lock). First write wins. `None` = "did not
   exist" → restore deletes. A corrupt store blocks changes. No backup → no
   change.
4. **Write and read back** every target. Any failure undoes everything this
   apply wrote, newest first, and reports exactly what (if anything) is left.
5. **Rollback replays the store through the allowlist again** — the store is
   data, not authority.

**Fail closed.** A tweak that can't verify its precondition returns a
`Refusal` (unsupported / managed by something else / couldn't verify /
not allowed) and the UI shows why. Examples: the CPU governor refuses when
power-profiles-daemon, tuned, TLP or auto-cpufreq owns the CPU; the nftables
inbound firewall refuses when ufw or firewalld is active; BBR refuses when
the module isn't loaded (GridLock never loads kernel modules).

**Usermode only.** No kernel drivers, no kernel parameters, no module loading.

**No secrets in code.** Nothing is embedded; WireGuard private keys live only
in the root/admin-only config folder.

## Privilege split

The UI always runs as the signed-in user.

| | Linux | Windows |
|---|---|---|
| Per-user changes (power profile; every `HKCU` value) | in-process, per-user store `~/.local/state/gridlock/snapshots.json` (folder 0700, files 0600; no home = no store, never a `/tmp` fallback) | in-process, `<LocalAppData known folder>\GridLock\snapshots.json` |
| Admin changes | `pkexec /usr/libexec/gridlock/gridlock-helper <request>`; one polkit action per request kind (`io.github.highimartist.gridlock.<verb>`, picked by `exec.argv1`, message names the request), all `auth_admin` (asks every time) | `ShellExecuteEx runas` of `Program Files\GridLock\gridlock-helper.exe` (path from the shell's known folder, not `%ProgramFiles%`); sensitive requests confirmed again in the helper's own window |
| Admin store | `/var/lib/gridlock/snapshots.json` | `C:\ProgramData\GridLock\snapshots.json` (drive from the Windows directory, not `%ProgramData%`) |
| Helper answer | one JSON line on stdout | `ProgramData\GridLock\helper\answer-<nonce>.json`, a new file per request carrying the nonce the UI passed (`--nonce`) |

Requests (`gridlock_core::protocol`) carry **identifiers only**
(`apply-tweak linux.vm.swappiness`, `vpn-up home`), validated to
`[A-Za-z0-9._-]` (a lever argument to `[A-Za-z0-9._,:+-]`); the helper
looks the tweak up in its own catalog and re-derives every path and value.
It never accepts a path or a value, never honours `GRIDLOCK_SIM_ROOT`, and
refuses user-level tweaks. `vpn-import` carries the SHA-256 of the
approved config; the helper refuses any other text. Both helpers replace
their environment first thing in `main`.

Windows specifics:
- `C:\ProgramData\GridLock` is created by the helper with a protected DACL
  (SYSTEM + Administrators full, Users read; `vpn\` admin-only files). A
  folder that already exists must be owned by SYSTEM/Administrators and not
  be a reparse point, or the helper refuses (a squatted folder is never
  adopted).
- `SetDefaultDllDirectories(SYSTEM32)` first thing in the app and helper;
  `nvml.dll` / `nvidia-smi.exe` from `GetSystemDirectoryW`.
- Every child process (`clean_command`, `sys_command`, PowerShell) gets a
  rebuilt environment (`winenv`): values from `GetSystemWindowsDirectoryW`,
  `GetSystemDirectoryW` and known folders only; elevated children use
  `ProgramData\GridLock\helper\tmp` (admin-only) as temp. PowerShell runs
  with `-NoProfile` and a prologue that pins the module path to System32 /
  Program Files; scripts call tools as `$sys32\tool.exe`; one-tool repairs
  run without PowerShell (`winscripts`).
- VPN import: the UI holds `%LOCALAPPDATA%\GridLock\import\<sha256>.conf`
  open without write/delete sharing; the helper reads it once by handle
  (no final reparse point, one link, final path checked) and never deletes
  it; the UI does (`winhandoff`).
- Privilege follows the hive: an elevated helper started with *another*
  admin's credentials would write that admin's `HKCU`, so `HKCU` never goes
  through the helper.

No Linux service: every Linux admin tweak is runtime state (sysfs, sysctl,
nftables) that a reboot resets, so a bad change can't survive a reboot.

## Boot watchdog (Windows)

A lever that only takes effect after a reboot (MSI mode) arms the watchdog
before it writes: `gridlock_core::watchdog` stores the undo writes, a
failed-boot threshold and the current boot id in
`ProgramData\GridLock\watchdog\pending.json`. `gridlock-svc` runs at every
boot as LocalSystem:

1. (Re)create the ProgramData folders with the protected DACL; if that
   fails, do nothing (a marker a standard user could write is never
   replayed as SYSTEM).
2. `on_boot(boot id)`: not armed → exit; same boot → exit; otherwise count
   the boot.
3. Watch for a signed-in console session (`WTSQuerySessionInformationW`,
   every 3 s, about 5 minutes). Desktop reached → commit (disarm).
4. Threshold reached without a desktop → replay the undo writes through
   the same allowlisted Windows IO the helper uses, verify, disarm. A
   replay problem leaves the marker for a person and is logged in
   `ProgramData\GridLock\watchdog.log`.

The app installs the service only when it runs from Program Files.

## VPN

Configs are validated (keys, no PostUp/PreUp script hooks, endpoint
syntax) and stored readable by root/Administrators only. The UI keeps the
key-free part (endpoint host for the ping ranking, country, label, and on
Windows whether WireGuard blocks untunneled traffic) in
`vpn-locations.json` in the user's data folder. `vpn-switch from to` moves
the tunnel in one helper run and restores the old tunnel if the new one
fails; with the Linux kill switch armed it re-arms for the new tunnel first,
so traffic stays blocked outside a tunnel during the move.

| | Linux | Windows |
|---|---|---|
| Tunnel | `wg-quick` | WireGuard for Windows tunnel service (`/installtunnelservice`) |
| Kill switch | GridLock's nftables table: only the tunnel, the VPN endpoints (resolved before blocking, configs pinned to those addresses), loopback and DHCP, for local and forwarded traffic; tunnel names of real interfaces refused; survives an app crash, cleared by reboot; `killswitch-status` asks the kernel | WireGuard's own "Block untunneled traffic": `vpn-block <name> on|off` makes the same AllowedIPs edit as WireGuard's checkbox (`/0` ⇄ two `/1` halves; one peer, full-route configs only) and restarts a running tunnel. Blocks only while the tunnel runs (not while disconnected, not during a location change or restart) |

## Per-user data

`latency.json` (last result + history), `gamepath-session.json`,
`vpn-locations.json`, `ProofRun/` (captures and reports) live in the user's
data folder (`%LOCALAPPDATA%\GridLock`, `~/.local/share/gridlock`), or in
the simulation root under `--sim`. None of them holds a secret; the
VirusTotal key is in Credential Manager / the Secret Service keyring.

## GPUs

| | Linux | Windows |
|---|---|---|
| NVIDIA | NVML (`libnvidia-ml.so.1`): detection, telemetry, power limit (clamped to the driver's min/max). `nvidia-smi` fallback for read-only data. | Same NVML API (`System32\nvml.dll`), DXGI for detection. |
| AMD | amdgpu sysfs + hwmon: telemetry, `power_dpm_force_performance_level`, `pp_power_profile_mode`, `power1_cap` (clamped to `power1_cap_max`); OverDrive detected read-only (needs a kernel parameter GridLock won't set). | DXGI detection; tuning reported as not supported (no maintained ADLX binding). |
| Intel / other | sysfs detection | DXGI detection |

## Simulation and testing

- `gridlock --sim <dir>` (or `GRIDLOCK_SIM_ROOT`): every read and write
  happens inside `<dir>`; admin requests run in-process through the same
  `handle_request` the helper uses. Linux: a fake `/proc`, `/sys`, nftables
  and power-profile store. Windows: a JSON-backed registry/power-plan store.
- `gridlock --probe`: read-only JSON of everything the UI would show.
- Tests use `FakeIo` (injected read/write failures, writes that don't stick,
  denied targets) and temp-dir roots. Nothing in the test suite touches the
  real system.
