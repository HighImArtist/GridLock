# PRE RELEASE - GridLock First version!

> Windows System Optimizer, Security Hardener & VPN Manager

![Version](https://img.shields.io/badge/version-2.1.0-blue)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-informational)
![License](https://img.shields.io/badge/license-MIT-green)

---

## Install (one command)

Open **PowerShell as Administrator** and run:

```powershell
irm https://raw.githubusercontent.com/Con-Ctrl-OS/gridlock/main/install.ps1 | iex
```

The installer will:
- Verify it's running as Administrator
- Install WireGuard (if not present)
- Download and SHA256-verify the GridLock MSI
- Apply a hardened Windows security baseline
- Install GridLock to your system tray

---

## Features

| Module | Description |
|---|---|
| **Dashboard** | Live CPU, RAM, GPU metrics |
| **System Monitor** | Process table, real-time performance |
| **Security Center** | Defender status, audit log, hardening score |
| **EXE Interceptor** | FileSystemWatcher — blocks unsigned executables |
| **VPN Manager** | WireGuard tunnel, WFP kill switch, DNS leak protection |
| **Overclock Suite** | Hardware-scanned safe OC profiles |
| **Registry Editor** | Performance, Privacy, Network, Gaming tweaks |
| **NVIDIA Optimizer** | Latency, image quality, driver management |
| **Troubleshooter** | Windows repair commands |
| **AI Assistant** | Claude AI with system context (bring your own API key) |
| **System Tray** | Minimizes to tray, always available |

---

## Build from Source

**Requirements:**
- [Rust + rustup](https://rustup.rs/)
- [Node.js 18+](https://nodejs.org/)
- [Tauri CLI](https://tauri.app/v1/guides/getting-started/prerequisites)
- Windows 10/11 with [VS Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)

```powershell
git clone https://github.com/Con-Ctrl-OS/gridlock
cd gridlock
npm install
npm run build
# Installer output: src-tauri/target/release/bundle/msi/
```

**Dev mode:**
```powershell
npm run dev
```

---

## Security Architecture

- **WFP Kill Switch** — Windows Filtering Platform hard-blocks all non-VPN traffic when tunnel drops (not netsh — WFP operates at kernel level)
- **WireGuard Config Sanitizer** — strips null bytes, path traversal sequences, shell metacharacters, and Unicode homoglyphs before parsing any `.conf` import
- **Registry Allowlist** — only `HKCU:\` and specific `HKLM:\` paths can be written; all others rejected at the Rust layer
- **SHA256-pinned installer** — payload hash verified before execution
- **CSP** — Content Security Policy restricts connections to `api.anthropic.com` only
- **API Key storage** — stored in `localStorage`, never transmitted except to Anthropic

---

## License

MIT — Con-Ctrl-OS
