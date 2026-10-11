# GridLock Collaborator Installer — clone, build from source, install
# The repo is PRIVATE and has no GitHub Releases, so this builds the MSI
# locally from the current `main` instead of downloading anything.
#
# Usage (collaborators with repo access):
#   git clone https://github.com/Con-ctrl-OS/GridLock.git
#   cd GridLock
#   powershell -ExecutionPolicy Bypass -File .\install.ps1
#   … -FastLink   link with Rust's bundled rust-lld (faster builds; opt-in)
#   … -DefenderExclusion        ask Microsoft Defender to skip scanning the build
#                               folders (much faster Rust builds; asks first, UAC)
#   … -RemoveDefenderExclusion  undo that, then exit
# (Or run it from anywhere — it clones into %USERPROFILE%\GridLock if you
#  aren't already inside a checkout.)
# ─────────────────────────────────────────────────────────────────────────────

#Requires -Version 5.1
param([switch]$FastLink, [switch]$DefenderExclusion, [switch]$RemoveDefenderExclusion)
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
# Native commands (git/npm/msiexec) don't throw on failure in PS 5.1 even under
# 'Stop', so every one is followed by an explicit $LASTEXITCODE check.
function Assert-Exit([string]$what) {
    if ($LASTEXITCODE -ne 0) { Write-Fail "$what failed (exit $LASTEXITCODE) — see output above"; exit 1 }
}

# Refuse to build a tree that isn't exactly a clean, up-to-date main: local edits
# or a diverged branch would produce an MSI that doesn't match any commit.
function Assert-CleanTree([string]$dir) {
    $dirty = git -C $dir status --porcelain --untracked-files=no
    Assert-Exit 'git status'
    if ($dirty) {
        Write-Fail "Uncommitted changes in $dir — refusing to build an MSI that matches no commit."
        Write-Host  "      Commit/stash them (git stash) or build manually with .\build-msi.ps1." -ForegroundColor DarkGray
        exit 1
    }
}

function Update-Checkout([string]$dir) {
    Assert-CleanTree $dir
    git -C $dir pull --ff-only
    if ($LASTEXITCODE -ne 0) {
        Write-Fail "git pull --ff-only failed in $dir — the branch has diverged from origin, or the network/credentials failed."
        Write-Host  "      Resolve it manually (git status / git log origin/main..HEAD), then re-run." -ForegroundColor DarkGray
        exit 1
    }
    $ahead = git -C $dir rev-list --count '@{u}..HEAD'
    if ($LASTEXITCODE -ne 0) {
        Write-Fail "Current branch in $dir has no upstream — check out main (git checkout main), then re-run."
        exit 1
    }
    if ([int]$ahead -gt 0) {
        Write-Fail "Local branch is $ahead commit(s) ahead of its upstream — refusing to build unpublished commits."
        exit 1
    }
}

Write-Step 2 "Locating the GridLock source…"
$scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
if (Test-Path (Join-Path $scriptDir 'src-tauri\tauri.conf.json')) {
    $repoDir = $scriptDir
    Write-OK "Running inside a checkout: $repoDir"
    Write-Host "      Pulling latest main…" -ForegroundColor DarkGray
    Update-Checkout $repoDir
} else {
    $repoDir = Join-Path $env:USERPROFILE 'GridLock'
    if (Test-Path (Join-Path $repoDir 'src-tauri\tauri.conf.json')) {
        Write-OK "Existing checkout: $repoDir — pulling latest main…"
        Update-Checkout $repoDir
    } else {
        Write-Warn "Cloning $REPO_URL (private — your git credentials must have access)…"
        git clone $REPO_URL $repoDir
        Assert-Exit 'git clone'
        Write-OK "Cloned to $repoDir"
    }
}
Set-Location $repoDir
$commit = git rev-parse --short HEAD
Assert-Exit 'git rev-parse'
Write-OK "Building commit $commit"

# -- Optional: Microsoft Defender exclusion for the build folders --------------
# Real-time scanning of every file the Rust compiler writes often makes builds
# 1.5-2x slower. Excluding ONLY the build output and the Rust toolchain folders
# avoids that; nothing else is touched. Opt-in, confirmed, reversible.
function Get-BuildExclusionPaths {
    $roots = @((Get-Item -LiteralPath $repoDir).FullName)
    $it = Get-Item -LiteralPath $repoDir
    # Defender matches the real path: add it too when the checkout is a link.
    if ($it.LinkType -and $it.Target) {
        $t = @($it.Target)[0]
        if (-not [IO.Path]::IsPathRooted($t)) { $t = Join-Path (Split-Path $it.FullName -Parent) $t }
        $roots += $t
    }
    $paths = @($roots | ForEach-Object { Join-Path $_ 'src-tauri\target' })
    $paths += $(if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' })
    $paths += $(if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' })
    $paths | ForEach-Object { $_.TrimEnd('\') } | Select-Object -Unique
}

# Add-/Remove-MpPreference need administrator rights: run just that in an
# elevated Windows PowerShell, then read the list back to confirm it took.
function Set-BuildExclusion([bool]$remove) {
    $paths = @(Get-BuildExclusionPaths)
    $list = ($paths | ForEach-Object { "'" + ($_ -replace "'", "''") + "'" }) -join ','
    $script = @'
$ErrorActionPreference = 'Stop'
$paths = @(__PATHS__)
try {
  __VERB__ -ExclusionPath $paths
  $now = @((Get-MpPreference).ExclusionPath)
  $bad = if (__REMOVE__) { @($paths | Where-Object { $now -contains $_ }) } else { @($paths | Where-Object { $now -notcontains $_ }) }
  if ($bad.Count) { exit 2 } else { exit 0 }
} catch { exit 1 }
'@
    $script = $script.Replace('__PATHS__', $list).Replace('__VERB__', $(if ($remove) { 'Remove-MpPreference' } else { 'Add-MpPreference' })).Replace('__REMOVE__', $(if ($remove) { '$true' } else { '$false' }))
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script))
    $ps = Join-Path ([Environment]::GetFolderPath('System')) 'WindowsPowerShell\v1.0\powershell.exe'
    try {
        $p = Start-Process $ps -ArgumentList "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand $enc" -Verb RunAs -Wait -PassThru -WindowStyle Hidden
    } catch {
        Write-Warn "Defender exclusion skipped: the administrator prompt was declined."
        return
    }
    $what = if ($remove) { 'removed' } else { 'added' }
    switch ($p.ExitCode) {
        0 { Write-OK "Defender exclusions $what for:"; $paths | ForEach-Object { Write-Host "      $_" -ForegroundColor DarkGray } }
        2 { Write-Warn "Defender didn't keep the change (a policy, Tamper Protection or another antivirus manages Defender here)." }
        default { Write-Warn "Couldn't change Defender's exclusions (Defender may be off or replaced by another antivirus). The build continues without it." }
    }
}

if ($RemoveDefenderExclusion) {
    Set-BuildExclusion $true
    Write-Host "      Nothing else was changed. Run install.ps1 again to build." -ForegroundColor DarkGray
    exit 0
}
if ($DefenderExclusion) {
    Write-Warn "-DefenderExclusion: Microsoft Defender will stop scanning these folders:"
    Get-BuildExclusionPaths | ForEach-Object { Write-Host "      $_" -ForegroundColor White }
    Write-Host "      They hold only compiler output and the Rust toolchain. Undo any time with -RemoveDefenderExclusion." -ForegroundColor DarkGray
    $answer = Read-Host "      Type YES to add the exclusion (anything else skips it)"
    if ($answer -ceq 'YES') { Set-BuildExclusion $false } else { Write-Host "      Skipped." -ForegroundColor DarkGray }
}

# ── VirusTotal scanner (bring-your-own-key at RUNTIME) ───────────────────────
# Nothing is baked into the build. After install, enter a free VirusTotal API key
# in GridLock → Security Center (stored in Windows Credential Manager, never on
# disk or in the binary). Until then the file/URL scanner reports "unavailable".

# ── Build ────────────────────────────────────────────────────────────────────
Write-Step 3 "Installing npm dependencies (npm ci — exact package-lock versions)…"
# npm ci wipes and reinstalls node_modules every time. Skip it when
# package-lock.json hasn't changed since the last successful install (the stamp
# lives inside node_modules, so npm ci's wipe also removes it).
$lockHash = (Get-FileHash (Join-Path $repoDir 'package-lock.json') -Algorithm SHA256).Hash
$stamp = Join-Path $repoDir 'node_modules\.gridlock-lock.sha256'
if ((Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $lockHash)) {
    Write-OK "npm dependencies unchanged since the last install — skipping npm ci"
} else {
    npm.cmd ci
    Assert-Exit 'npm ci'
    Set-Content -Path $stamp -Value $lockHash -NoNewline
    Write-OK "npm dependencies ready"
}

Write-Step 4 "Building GridLock via build-msi.ps1 (svc sidecar + Vite + Rust release, --locked — first build takes several minutes)…"
# build-msi.ps1 builds the gridlock-svc sidecar from source first (a fresh clone
# has none), then the app + MSI. -NoSign: a local collaborator build is unsigned.
& (Join-Path $repoDir 'build-msi.ps1') -NoSign -FastLink:$FastLink
if (-not $?) { Write-Fail "Build failed — see output above"; exit 1 }

$msi = Get-ChildItem 'src-tauri\target\release\bundle\msi\*.msi' |
       Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msi) { Write-Fail "Build finished but no MSI was produced"; exit 1 }
$sha = (Get-FileHash -Path $msi.FullName -Algorithm SHA256).Hash
Write-OK "Built $($msi.Name)"
Write-OK "SHA256 (your local build): $sha"

# ── Install ──────────────────────────────────────────────────────────────────
Write-Step 5 "Installing GridLock (UAC prompt)…"
Get-Process GridLock -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
# The Windows Installer service (SYSTEM) opens the package, not this user. It
# can't follow a junction/subst/mapped drive letter that only exists in this
# session, or read a folder whose ACL leaves SYSTEM out or that is EFS-encrypted
# — msiexec then fails with 1620. Install from a copy in %TEMP%, which SYSTEM can
# always read, and keep a verbose log for anything else.
$stage = Join-Path $env:TEMP 'GridLock-install'
New-Item -ItemType Directory -Force $stage | Out-Null
$staged = Join-Path $stage $msi.Name
Copy-Item -LiteralPath $msi.FullName -Destination $staged -Force
# A copy of an EFS-encrypted MSI stays encrypted, and SYSTEM can't read it (1620).
if ((Get-Item -LiteralPath $staged).Attributes -band [IO.FileAttributes]::Encrypted) {
    [IO.File]::Decrypt($staged)
    Write-Host "      The MSI was EFS-encrypted; installing from a decrypted copy." -ForegroundColor DarkGray
}
if ((Get-FileHash -Path $staged -Algorithm SHA256).Hash -ne $sha) { Write-Fail "Copying the MSI to $stage changed it — not installing"; exit 1 }
$log = Join-Path $stage 'install.log'
$p = Start-Process msiexec.exe -ArgumentList "/i `"$staged`" /qb /norestart /L*v `"$log`"" -Verb RunAs -Wait -PassThru
$rebootNeeded = $false
switch ($p.ExitCode) {
    0       { }
    3010    { $rebootNeeded = $true }   # ERROR_SUCCESS_REBOOT_REQUIRED
    1641    { $rebootNeeded = $true }   # ERROR_SUCCESS_REBOOT_INITIATED
    1602    { Write-Fail "The install was cancelled (UAC prompt or installer window closed)."; exit 1 }
    1618    { Write-Fail "Another installation is in progress (Windows Update or another installer). Wait for it to finish, then re-run."; exit 1 }
    default {
        $why = switch ($p.ExitCode) {
            1619 { 'the package could not be found or opened' }
            1620 { 'Windows Installer could not open the package' }
            1603 { 'a fatal error occurred during installation' }
            default { 'see the log' }
        }
        Write-Fail "msiexec exited with code $($p.ExitCode): $why."
        if ((Get-Item -LiteralPath $staged -ErrorAction SilentlyContinue).Attributes -band [IO.FileAttributes]::Encrypted) {
            Write-Host "      The package is still EFS-encrypted, which Windows Installer can't read: run  cipher /d `"$staged`"  and install it again." -ForegroundColor DarkGray
        }
        if (Test-Path $log) {
            Write-Host "      Log: $log — last relevant lines:" -ForegroundColor DarkGray
            Get-Content $log -ErrorAction SilentlyContinue |
                Select-String -Pattern 'Return value 3|error|Error \d+|Note: 1:' |
                Select-Object -Last 8 | ForEach-Object { Write-Host "      $($_.Line)" -ForegroundColor DarkGray }
        }
        exit 1
    }
}
Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
Write-OK "GridLock installed to $env:ProgramFiles\GridLock"
if ($rebootNeeded) { Write-Warn "Windows reports a reboot is required to finish the install (msiexec $($p.ExitCode))." }

# ── Done ─────────────────────────────────────────────────────────────────────
Write-Host ""
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-OK "GridLock built from commit $commit and installed."
Write-Host "  Run it from the Start Menu. For the WFP kill switch, Policy Guard" -ForegroundColor White
Write-Host "  and HKLM tweaks, use GridLock's 'Restart as Administrator'." -ForegroundColor White
Write-Host "  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Cyan
Write-Host ""
