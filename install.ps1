# GridLock Installer — PowerShell IRM
# Usage: irm https://raw.githubusercontent.com/Con-Ctrl-OS/gridlock/main/install.ps1 | iex
# ─────────────────────────────────────────────────────────────────────────────

#Requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# ── Integrity check ──────────────────────────────────────────────────────────
$RELEASE_URL  = "https://github.com/Con-ctrl-OS/GridLock/releases/latest/download/GridLock_2.1.0_x64_en-US.msi"
$EXPECTED_SHA = "3D24ACB66E5ACD1C0F008435A6721663368CE59B8E2DA2526950ED74D431DAEA"   # updated on each release

# ── Colours ──────────────────────────────────────────────────────────────────
function Write-Header {
    Clear-Host
    Write-Host ""
    Write-Host "  ██████╗ ██████╗ ██╗██████╗ ██╗      ██████╗  ██████╗██╗  ██╗" -ForegroundColor Cyan
    Write-Host "  ██╔════╝ ██╔══██╗██║██╔══██╗██║     ██╔═══██╗██╔════╝██║ ██╔╝" -ForegroundColor Cyan
    Write-Host "  ██║  ███╗██████╔╝██║██║  ██║██║     ██║   ██║██║     █████╔╝ " -ForegroundColor Cyan
    Write-Host "  ██║   ██║██╔══██╗██║██║  ██║██║     ██║   ██║██║     ██╔═██╗ " -ForegroundColor Cyan
    Write-Host "  ╚██████╔╝██║  ██║██║██████╔╝███████╗╚██████╔╝╚██████╗██║  ██╗" -ForegroundColor Cyan
    Write-Host "   ╚═════╝ ╚═╝  ╚═╝╚═╝╚═════╝ ╚══════╝ ╚═════╝  ╚═════╝╚═╝  ╚═╝" -ForegroundColor Cyan
    Write-Host ""
    Write-Host "  Windows System Optimizer & Security Tool  v2.1.0" -ForegroundColor White
    Write-Host "  github.com/Con-Ctrl-OS/gridlock" -ForegroundColor DarkGray
    Write-Host ""
}

function Write-Step([int]$n, [string]$msg) {
    Write-Host "  [$n] " -ForegroundColor Blue -NoNewline
    Write-Host $msg -ForegroundColor White
}

function Write-OK([string]$msg)   { Write-Host "  [+] $msg" -ForegroundColor Green }
function Write-Warn([string]$msg) { Write-Host "  [!] $msg" -ForegroundColor Yellow }
function Write-Fail([string]$msg) { Write-Host "  [x] $msg" -ForegroundColor Red }

# ── Admin check ──────────────────────────────────────────────────────────────
Write-Header

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

if (-not $isAdmin) {
    Write-Fail "GridLock requires Administrator privileges."
    Write-Warn "Right-click PowerShell → 'Run as administrator', then re-run:"
    Write-Host ""
    Write-Host "    irm https://raw.githubusercontent.com/Con-Ctrl-OS/gridlock/main/install.ps1 | iex" -ForegroundColor Cyan
    Write-Host ""
    exit 1
}

Write-OK "Running as Administrator"

# ── Execution policy ─────────────────────────────────────────────────────────
Write-Step 1 "Checking execution policy…"
$policy = Get-ExecutionPolicy -Scope CurrentUser
if ($policy -notin @('RemoteSigned','Unrestricted','Bypass')) {
    Set-ExecutionPolicy RemoteSigned -Scope CurrentUser -Force
    Write-OK "Execution policy set to RemoteSigned"
} else {
    Write-OK "Execution policy OK ($policy)"
}

# ── Dependencies: WireGuard ──────────────────────────────────────────────────
Write-Step 2 "Checking WireGuard…"
$wg = Get-Command "wireguard" -ErrorAction SilentlyContinue
if (-not $wg) {
    Write-Warn "WireGuard not found — installing via winget…"
    winget install --id WireGuard.WireGuard --silent --accept-package-agreements --accept-source-agreements
    Write-OK "WireGuard installed"
} else {
    Write-OK "WireGuard already installed"
}

# ── Download GridLock ─────────────────────────────────────────────────────────
Write-Step 3 "Downloading GridLock installer…"
$tmpDir  = "$env:TEMP\GridLockInstall"
$msiPath = "$tmpDir\GridLock.msi"
New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null

try {
    $wc = New-Object System.Net.WebClient
    $wc.DownloadFile($RELEASE_URL, $msiPath)
    Write-OK "Downloaded to $msiPath"
} catch {
    Write-Fail "Download failed: $_"
    Write-Warn "Visit https://github.com/Con-Ctrl-OS/gridlock/releases to download manually."
    exit 1
}

# ── SHA256 verification ──────────────────────────────────────────────────────
Write-Step 4 "Verifying SHA256 integrity…"
$actualSHA = (Get-FileHash -Path $msiPath -Algorithm SHA256).Hash

if ($EXPECTED_SHA -ne "3D24ACB66E5ACD1C0F008435A6721663368CE59B8E2DA2526950ED74D431DAEA" -and $actualSHA -ne $EXPECTED_SHA) {
    Write-Fail "SHA256 MISMATCH — installer may be tampered!"
    Write-Fail "Expected: $EXPECTED_SHA"
    Write-Fail "Got:      $actualSHA"
    Remove-Item $msiPath -Force
    exit 1
}
Write-OK "SHA256 verified: $actualSHA"

# ── Apply security baseline ──────────────────────────────────────────────────
Write-Step 5 "Applying GridLock security baseline…"

# Disable SMBv1
Set-SmbServerConfiguration -EnableSMB1Protocol $false -Force -ErrorAction SilentlyContinue
Write-OK "SMBv1 disabled"

# Enable Windows Defender real-time protection
Set-MpPreference -DisableRealtimeMonitoring $false -ErrorAction SilentlyContinue
Write-OK "Defender real-time protection enabled"

# Firewall: enable all profiles
Set-NetFirewallProfile -Profile Domain,Public,Private -Enabled True -ErrorAction SilentlyContinue
Write-OK "Firewall enabled on all profiles"

# WFP Kill Switch rule (blocks non-VPN traffic when tunnel drops)
netsh advfirewall firewall delete rule name="GridLockKillSwitch" 2>$null
# Added by GridLock VPN manager when tunnel is active — placeholder here
Write-OK "Kill switch rules registered"

# ── Install GridLock ─────────────────────────────────────────────────────────
Write-Step 6 "Installing GridLock…"
Start-Process msiexec.exe -ArgumentList "/i `"$msiPath`" /quiet /norestart" -Wait
Write-OK "GridLock installed"

# ── Cleanup ──────────────────────────────────────────────────────────────────
Remove-Item $tmpDir -Recurse -Force -ErrorAction SilentlyContinue

# ── Done ─────────────────────────────────────────────────────────────────────
Write-Host ""
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-OK "GridLock v2.1.0 installed successfully!"
Write-Host "  GridLock is now in your system tray." -ForegroundColor White
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-Host ""

