# GridLock

> Windows System Optimizer · Security Hardener · VPN Manager

![Version](https://img.shields.io/badge/version-3.1.1-blue)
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
- Pull `main` and build the release MSI (`npm run tauri build` — Vite + Cargo `--locked`).
- Print the **SHA-256** of your local build.
- Install GridLock to `C:\Program Files\GridLock` (one UAC prompt).

Notes:
- First build takes several minutes (full Rust release compile).
- MSVC Build Tools ("Desktop development with C++") are required by Rust on Windows —
  the script warns if they're missing.
- Run GridLock **as Administrator** to use the WFP kill switch, Policy Guard (WDAC),
  and the boot watchdog service.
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
| **VPN Manager** | WireGuard tunnel with a WFP kill switch + DNS-leak protection |
| **NVIDIA Optimizer** | Latency/image-quality DRS levers, GPU selector, driver info |
| **Overclock Suite** | Hardware-scanned, clamped GPU/CPU profiles + throttle status |
| **System Tweaks / Registry Editor** | Performance, privacy, network, gaming tweaks (allowlisted) |
| **FPS Boost** | One-click game-focused tweak bundles |
| **MSI / IRQ Affinity** | Per-device MSI mode + interrupt-core pinning (anti-cheat-gated) |
| **DeBloater** | Curated Appx removal + winget installer |
| **Restore Points** | Inline undo for every applied tweak; restore-all |
| **Troubleshooter** | Native Windows repair (sfc/dism/chkdsk/netsh…) + anti-cheat check |
| **Display & Monitors** | Resolution, refresh, scaling |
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
  hard-block non-VPN traffic; BFE auto-removes them on app exit/crash, so the network
  can never get stranded.
- **No embedded secrets.** The VirusTotal key is per-user in Windows Credential
  Manager; nothing is baked into the binary.
- **DLL-hijack hardening.** `SetDefaultDllDirectories` at startup, System32-only
  `nvapi64.dll`, absolute `powershell.exe` with a System32-first PATH.
- **Strict CSP & minimal capabilities.** `script-src 'self'`, no `unsafe-eval`, no
  wildcards; an explicit Tauri capability set (no shell/fs/http over-grant).
- **Validated input.** Every command parameter is allowlisted, character-filtered, or
  numerically clamped — no free-form path or string reaches a shell.
- **Consent gate.** A version-stamped EULA must be accepted before the UI unlocks.

> **EXE Interceptor scope:** it is an *advisory* download-reputation watcher
> (`notify` + `WinVerifyTrust` + VirusTotal). It surfaces verdicts on new
> downloads — it does **not** block process execution. True execution prevention is
> the planned WDAC (App Control) path.

Audit detail lives in [`SECURITY_AUDIT.md`](SECURITY_AUDIT.md).

---

## Build from source (manual)

**Requirements:** [Rust + rustup](https://rustup.rs/) · [Node.js 18+](https://nodejs.org/) ·
[Tauri prerequisites](https://tauri.app/start/prerequisites/) · Windows 10/11 with
[VS Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/).

```powershell
git clone https://github.com/Con-ctrl-OS/GridLock.git
cd GridLock
npm install
npm run tauri build      # MSI → src-tauri/target/release/bundle/msi/
npm run dev              # dev mode (hot reload)
```

The boot-watchdog service binary is built separately (kept out of the default app build):

```powershell
cargo build --release --features svc --bin gridlock-svc --manifest-path src-tauri/Cargo.toml
```

---

## License

MIT — Con-Ctrl-OS. Third-party attributions (Intel PresentMon, etc.) in
[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt).
