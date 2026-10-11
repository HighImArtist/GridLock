# GridLock

> Windows System Optimizer · Security Hardener · VPN Manager

![Version](https://img.shields.io/badge/version-3.1.3-blue)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-informational)
![License](https://img.shields.io/badge/license-MIT-green)

GridLock is a Tauri v2 desktop app — a **native Rust backend** with a **React 18 +
TypeScript** frontend. It tunes Windows for gaming/performance, hardens security, and
manages a WireGuard VPN with a kernel-level kill switch. Every system change it makes
is **reversible** (Restore Points) and **fail-closed** (it refuses risky actions it
can't verify are safe).

> **Private project.** This repo ships **no binary releases**. Collaborators build the
> MSI locally from `main`. See [Install](#install).

---

## Install (collaborators — build from source)

```powershell
git clone https://github.com/Con-ctrl-OS/GridLock.git
cd GridLock
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

The script will:
- Check/install the toolchain (git, Node.js LTS, Rust, pinned via `rust-toolchain.toml`) using winget.
- Refuse to build if your checkout has uncommitted changes or has diverged from `origin`,
  then fast-forward `main` (or clone it into `%USERPROFILE%\GridLock`).
- `npm ci`, then run [`build-msi.ps1`](build-msi.ps1) `-NoSign`: builds the `gridlock-svc`
  boot-watchdog sidecar from source, then the app (Vite + Cargo `--locked`) and the MSI.
- Print the **SHA-256** of your local build.
- Install GridLock to `C:\Program Files\GridLock` (one UAC prompt; an msiexec
  "reboot required" result is reported, not treated as a failure).

Faster builds (all optional):

| Option | What it does |
|---|---|
| `.\install.ps1 -DefenderExclusion` | Asks Microsoft Defender to skip the build output and Rust toolchain folders (asks for YES, one UAC prompt). Undo: `-RemoveDefenderExclusion`. |
| `.\install.ps1 -FastLink` | Links with Rust's bundled `rust-lld` instead of MSVC `link.exe`. |
| `.\tools\setup-devdrive.ps1` | Windows 11 22H2+: creates a Dev Drive (ReFS virtual disk, re-attached at startup) and clones GridLock onto it. Try `-DryRun` first; undo with `-Remove`. |

Notes:
- First build takes several minutes (full Rust release compile); `npm ci` is skipped
  when `package-lock.json` hasn't changed since the last install.
- MSVC Build Tools ("Desktop development with C++") are required by Rust on Windows —
  the script warns if they're missing.
- GridLock starts **without** admin (per-user tweaks work as-is). For the WFP kill
  switch, Policy Guard (WDAC), HKLM tweaks and the boot watchdog service, use its
  one-click **Restart as Administrator**.
- The VirusTotal scanner is **bring-your-own-key**: enter your key in
  **Security Center → VirusTotal** (stored in Windows Credential Manager, never in the
  binary). Without a key, file/URL scans show "unavailable" — everything else works.

---

## Modules

| Module | What it does |
|---|---|
| **Dashboard** | Live CPU / RAM / GPU metrics + recent security events |
| **System Monitor** | Real-time process tree, sparkline performance graphs |
| **Security Center** | Defender/firewall status, hardening score, VirusTotal (BYOK) |
| **EXE Interceptor** | Download-reputation notifier (Authenticode + VirusTotal) — *advisory* |
| **VPN Manager** | WireGuard tunnel with a WFP kill switch (blocks all non-tunnel traffic, DNS included) |
| **NVIDIA Optimizer** | Latency/image-quality DRS levers, GPU selector, driver info |
| **AMD Optimizer** | Ryzen core-parking (power plan) + Radeon ULPS toggle, capability-gated |
| **Overclock Suite** | Hardware-scanned, clamped GPU/CPU profiles + throttle status |
| **System Tweaks / Registry Editor** | Performance, privacy, network, gaming tweaks (allowlisted) |
| **FPS Boost** | One-click game-focused tweak bundles |
| **MSI / IRQ Affinity** | Per-device MSI mode + interrupt-core pinning (anti-cheat-gated) |
| **DeBloater** | Curated Appx removal + winget installer |
| **Restore Points** | Inline undo for every applied tweak; restore-all |
| **Troubleshooter** | Native Windows repair (sfc/dism/chkdsk/netsh…) + anti-cheat check |
| **Display & Monitors** | Resolution/refresh mode, primary display, topology, HDR, gamma |
| **Theme Builder** | Live accent recolor + desktop-customization guide |

---

## Security architecture

GridLock runs with admin rights, so it is built to be *auditable and safe by
construction*. The load-bearing guarantees:

- **Usermode only — zero kernel drivers.** Nothing to test-sign; smaller attack surface.
- **Registry allowlist + deny-list.** Only `HKCU\` and a small set of vetted `HKLM\`
  prefixes are writable; VBS/HVCI, Secure Boot, Code Integrity, and anti-cheat service
  keys are **permanently blocked** even if otherwise allowlisted.
- **Reversible by design.** Every mutation captures the original value to a restore
  manifest (`C:\ProgramData\GridLock`) *before* writing — first-write-wins.
- **Boot-failure watchdog.** Reboot-to-revert levers arm a `gridlock-svc` LocalSystem
  service that auto-rolls-back the change if Windows fails to reach the desktop.
- **Fail-closed gating.** Anti-cheat and host-capability probes that error are treated
  as "blocked/unknown", never "safe" — risky levers stay off when in doubt.
- **WFP kill switch (fail-safe).** Windows Filtering Platform dynamic-session filters
  hard-block all traffic outside the WireGuard tunnel (only loopback, the VPN endpoint
  and DHCP are permitted), so plain-text DNS can't leak around the tunnel either; BFE
  auto-removes the filters on app exit/crash, so the network can never get stranded.
- **No embedded secrets.** The VirusTotal key is per-user in Windows Credential
  Manager; nothing is baked into the binary.
- **DLL-hijack hardening.** `SetDefaultDllDirectories` at startup, System32-only
  `nvapi64.dll`, absolute `powershell.exe` with a System32-first PATH.
- **Strict CSP & minimal capabilities.** `script-src 'self'`, no `unsafe-eval`, no
  wildcards; an explicit Tauri capability set (no shell/fs/http over-grant).
- **Validated input.** Every command parameter is allowlisted, character-filtered, or
  numerically clamped — no free-form path or string reaches a shell.
- **Consent gate (currently disabled).** A version-stamped EULA gate exists
  (`eula.rs` + `EulaGate.tsx`) but is deliberately switched off for now; the UI
  does not require acceptance.

> **EXE Interceptor scope:** it is an *advisory* download-reputation watcher
> (`notify` + `WinVerifyTrust` + VirusTotal). It surfaces verdicts on new
> downloads — it does **not** block process execution. True execution prevention is
> the planned WDAC (App Control) path.

---

## Build from source (manual)

**Requirements:** [Rust + rustup](https://rustup.rs/) · [Node.js 18+](https://nodejs.org/) ·
[Tauri prerequisites](https://tauri.app/start/prerequisites/) · Windows 10/11 with
[VS Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/).

```powershell
git clone https://github.com/Con-ctrl-OS/GridLock.git
cd GridLock
powershell -ExecutionPolicy Bypass -File .\build-msi.ps1          # MSI → src-tauri/target/release/bundle/msi/
powershell -ExecutionPolicy Bypass -File .\build-msi.ps1 -NoSign  # same, unsigned
npm run tauri dev        # dev mode (Vite hot reload on http://localhost:1420)
```

`build-msi.ps1` runs `npm ci` if needed, builds the `gridlock-svc` boot-watchdog sidecar
from source (Cargo `--locked`) and stages it as `src-tauri/binaries/gridlock-svc-<host-triple>.exe`
(that folder is gitignored — a plain `npm run tauri build`/`tauri dev` on a fresh clone fails
until the sidecar exists, so run `build-msi.ps1` once first), builds the app with
`tauri build` (Cargo `--locked`), and bundles the MSI. Unless `-NoSign` is given it signs
`GridLock.exe` and `gridlock-svc.exe` before bundling and the MSI afterwards via
[`sign.ps1`](sign.ps1) (`GRIDLOCK_CERT_THUMBPRINT`, or a local self-signed cert — see the
warning in that script).

---

## License

MIT — Con-Ctrl-OS. Third-party attributions (Intel PresentMon, etc.) in
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt).
