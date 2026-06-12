# GridLock Collaborator Installer — clone, build from source, install
# The repo is PRIVATE and has no GitHub Releases, so this builds the MSI
# locally from the current `main` instead of downloading anything.
#
# Usage (collaborators with repo access):
#   git clone https://github.com/Con-ctrl-OS/GridLock.git
#   cd GridLock
#   powershell -ExecutionPolicy Bypass -File .\install.ps1
# (Or run it from anywhere — it clones into %USERPROFILE%\GridLock if you
#  aren't already inside a checkout.)
# ─────────────────────────────────────────────────────────────────────────────

#Requires -Version 5.1
$ErrorActionPreference = 'Stop'

$REPO_URL = 'https://github.com/Con-ctrl-OS/GridLock.git'

function Write-Header {
    Write-Host ""
    Write-Host "  ██████╗ ██████╗ ██╗██████╗ ██╗      ██████╗  ██████╗██╗  ██╗" -ForegroundColor Cyan
    Write-Host "  ██╔════╝ ██╔══██╗██║██╔══██╗██║     ██╔═══██╗██╔════╝██║ ██╔╝" -ForegroundColor Cyan
    Write-Host "  ██║  ███╗██████╔╝██║██║  ██║██║     ██║   ██║██║     █████╔╝ " -ForegroundColor Cyan
    Write-Host "  ██║   ██║██╔══██╗██║██║  ██║██║     ██║   ██║██║     ██╔═██╗ " -ForegroundColor Cyan
    Write-Host "  ╚██████╔╝██║  ██║██║██████╔╝███████╗╚██████╔╝╚██████╗██║  ██╗" -ForegroundColor Cyan
    Write-Host "   ╚═════╝ ╚═╝  ╚═╝╚═╝╚═════╝ ╚══════╝ ╚═════╝  ╚═════╝╚═╝  ╚═╝" -ForegroundColor Cyan
    Write-Host ""
    Write-Host "  Windows System Optimizer & Security Tool — build from source" -ForegroundColor White
    Write-Host "  github.com/Con-ctrl-OS/GridLock (private)" -ForegroundColor DarkGray
    Write-Host ""
}

function Write-Step([int]$n, [string]$msg) {
    Write-Host "  [$n] " -ForegroundColor Blue -NoNewline
    Write-Host $msg -ForegroundColor White
}
function Write-OK([string]$msg)   { Write-Host "  [+] $msg" -ForegroundColor Green }
function Write-Warn([string]$msg) { Write-Host "  [!] $msg" -ForegroundColor Yellow }
function Write-Fail([string]$msg) { Write-Host "  [x] $msg" -ForegroundColor Red }

Write-Header

# ── Toolchain checks ─────────────────────────────────────────────────────────
Write-Step 1 "Checking build toolchain (git, Node.js, Rust)…"

function Require-Tool([string]$cmd, [string]$wingetId, [string]$hint) {
    if (Get-Command $cmd -ErrorAction SilentlyContinue) {
        Write-OK "$cmd found"
        return
    }
    Write-Warn "$cmd not found — installing via winget ($wingetId)…"
    winget install --id $wingetId --silent --accept-package-agreements --accept-source-agreements
    # Refresh PATH for the current session so the rest of the script can use it.
    $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' +
                [Environment]::GetEnvironmentVariable('Path','User')
    if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) {
        Write-Fail "$cmd still not available. $hint"
        exit 1
    }
    Write-OK "$cmd installed"
}

Require-Tool 'git'   'Git.Git'             'Install Git manually, then re-run.'
Require-Tool 'node'  'OpenJS.NodeJS.LTS'   'Install Node.js LTS manually, then re-run.'
Require-Tool 'cargo' 'Rustlang.Rustup'     'Open a NEW terminal after rustup finishes (PATH), then re-run.'

# Tauri on Windows needs the MSVC linker (VS Build Tools "Desktop development with C++").
if (-not (Get-Command 'link.exe' -ErrorAction SilentlyContinue)) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $hasVC = (Test-Path $vswhere) -and (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -latest -property installationPath)
    if (-not $hasVC) {
        Write-Warn "MSVC build tools not detected. If the Rust build fails with a linker error, install:"
        Write-Warn "  winget install Microsoft.VisualStudio.2022.BuildTools  (workload: Desktop development with C++)"
    } else { Write-OK "MSVC build tools found" }
} else { Write-OK "MSVC linker found" }

# ── Locate or clone the repo ─────────────────────────────────────────────────
Write-Step 2 "Locating the GridLock source…"
$scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
if (Test-Path (Join-Path $scriptDir 'src-tauri\tauri.conf.json')) {
    $repoDir = $scriptDir
    Write-OK "Running inside a checkout: $repoDir"
    Write-Host "      Pulling latest main…" -ForegroundColor DarkGray
    git -C $repoDir pull --ff-only
} else {
    $repoDir = Join-Path $env:USERPROFILE 'GridLock'
    if (Test-Path (Join-Path $repoDir 'src-tauri\tauri.conf.json')) {
        Write-OK "Existing checkout: $repoDir — pulling latest main…"
        git -C $repoDir pull --ff-only
    } else {
        Write-Warn "Cloning $REPO_URL (private — your git credentials must have access)…"
        git clone $REPO_URL $repoDir
        Write-OK "Cloned to $repoDir"
    }
}
Set-Location $repoDir
$commit = git rev-parse --short HEAD
Write-OK "Building commit $commit"

# ── Optional: VirusTotal key ─────────────────────────────────────────────────
# The VT scanner key is baked at compile time from src-tauri\.env (gitignored,
# never committed). Without it the app builds and runs fine — the file/URL
# scanner just reports "unavailable".
if (-not (Test-Path 'src-tauri\.env')) {
    Write-Warn "src-tauri\.env not found — building WITHOUT a VirusTotal key."
    Write-Warn "File/URL scanning will show 'unavailable'. To enable: create src-tauri\.env"
    Write-Warn "containing  VT_API_KEY=<key>  and re-run this script."
}

# ── Build ────────────────────────────────────────────────────────────────────
Write-Step 3 "Installing npm dependencies…"
npm install
if ($LASTEXITCODE -ne 0) { Write-Fail "npm install failed"; exit 1 }
Write-OK "npm dependencies ready"

Write-Step 4 "Building GridLock (Vite + Rust release — first build takes several minutes)…"
npm run tauri build
if ($LASTEXITCODE -ne 0) { Write-Fail "Build failed — see output above"; exit 1 }

$msi = Get-ChildItem 'src-tauri\target\release\bundle\msi\*.msi' |
       Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msi) { Write-Fail "Build finished but no MSI was produced"; exit 1 }
$sha = (Get-FileHash -Path $msi.FullName -Algorithm SHA256).Hash
Write-OK "Built $($msi.Name)"
Write-OK "SHA256 (your local build): $sha"

# ── Install ──────────────────────────────────────────────────────────────────
Write-Step 5 "Installing GridLock (UAC prompt)…"
Get-Process GridLock -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
$p = Start-Process msiexec.exe -ArgumentList "/i `"$($msi.FullName)`" /qb /norestart" -Verb RunAs -Wait -PassThru
if ($p.ExitCode -ne 0) { Write-Fail "msiexec exited with code $($p.ExitCode)"; exit 1 }
Write-OK "GridLock installed to C:\Program Files\GridLock"

# ── Done ─────────────────────────────────────────────────────────────────────
Write-Host ""
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-OK "GridLock built from commit $commit and installed."
Write-Host "  Run it from the Start Menu. For the WFP kill switch and" -ForegroundColor White
Write-Host "  Policy Guard, launch GridLock as Administrator." -ForegroundColor White
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-Host ""
