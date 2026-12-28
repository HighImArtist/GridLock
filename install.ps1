<#
GridLock installer for Windows (x64).

  irm https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.ps1 | iex
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.ps1))) -Uninstall

Where the files come from: next to this script (an unpacked release; double-click
install.cmd), otherwise the latest GitHub release ($env:GRIDLOCK_VERSION or -Version
v1.0.0 pins one), checked against that release's SHA256SUMS before anything is installed.

Installs into Program Files\GridLock (the only place the app accepts its helper and boot
watchdog from) and adds a Start menu shortcut. Asks for admin rights once (UAC).
Uninstall keeps ProgramData\GridLock (restore points, tunnels): restore everything from
the app first.
#>
param([switch]$Uninstall, [string]$Version = $env:GRIDLOCK_VERSION, [switch]$Pause)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Run as a file (install.cmd, -File) or as text (irm | iex, scriptblock)? Under iex the
# automatic paths can name the caller's script, so trust them only when they name this one.
$AsFile = [bool]($PSCommandPath -and (Split-Path -Leaf $PSCommandPath) -eq 'install.ps1')

function Invoke-GridLockSetup {
    $repo = 'HighImArtist/GridLock'
    $asset = 'gridlock-windows-x86_64.zip'
    $rawUrl = "https://raw.githubusercontent.com/$repo/main/install.ps1"
    $exes = 'gridlock.exe', 'gridlock-helper.exe', 'gridlock-svc.exe'
    if (-not $env:ProgramFiles -or -not $env:ProgramData) { throw 'ProgramFiles or ProgramData is not set.' }
    $dir = Join-Path $env:ProgramFiles 'GridLock'
    $shortcut = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\GridLock.lnk'

    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Only 64-bit Windows builds are published.' }

    $principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        $flags = '-Pause'
        if ($Uninstall) { $flags += ' -Uninstall' }
        if ($Version) { $flags += " -Version '$Version'" }
        if ($AsFile) {
            $cmd = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" $flags"
        } else {
            $cmd = "-NoProfile -ExecutionPolicy Bypass -Command `"& ([scriptblock]::Create((irm '$rawUrl'))) $flags`""
        }
        Write-Host 'GridLock installs into Program Files, so Windows asks for admin rights. Approve the prompt.'
        $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $cmd -Verb RunAs -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "the installer window reported an error (exit code $($p.ExitCode))." }
        return 'skip-pause'
    }

    if (Get-Process -Name gridlock -ErrorAction SilentlyContinue) {
        throw 'GridLock is running. Close it, then run this again.'
    }
    $svc = Get-Service -Name GridLockSvc -ErrorAction SilentlyContinue

    if ($Uninstall) {
        if ($svc) {
            if ($svc.Status -ne 'Stopped') { Stop-Service -Name GridLockSvc -Force }
            $svcExe = Join-Path $dir 'gridlock-svc.exe'
            if (Test-Path $svcExe) { & $svcExe uninstall | Out-Null }
        }
        if (Test-Path $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
        Remove-Item -LiteralPath $shortcut -Force -ErrorAction SilentlyContinue
        Write-Host 'GridLock removed. Restore points and tunnels in ProgramData\GridLock were kept.'
        return
    }

    $src = $null
    $tmp = $null
    if ($AsFile -and -not ($exes | Where-Object { -not (Test-Path (Join-Path $PSScriptRoot $_)) })) {
        $src = $PSScriptRoot
    } else {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $base = if ($Version) { "https://github.com/$repo/releases/download/$Version" } else { "https://github.com/$repo/releases/latest/download" }
        $tmp = Join-Path ([IO.Path]::GetTempPath()) ('gridlock-' + [guid]::NewGuid())
        New-Item -ItemType Directory -Path $tmp | Out-Null
        $zip = Join-Path $tmp $asset
        $sums = Join-Path $tmp 'SHA256SUMS'
        Write-Host "Downloading GridLock ($(if ($Version) { $Version } else { 'latest release' }))..."
        Invoke-WebRequest -Uri "$base/$asset" -OutFile $zip -UseBasicParsing
        Invoke-WebRequest -Uri "$base/SHA256SUMS" -OutFile $sums -UseBasicParsing
        $line = Get-Content -LiteralPath $sums | Where-Object { $_ -match ('\s\*?' + [regex]::Escape($asset) + '$') } | Select-Object -First 1
        if (-not $line) { throw "SHA256SUMS has no entry for ${asset}: nothing was installed." }
        $want = ($line -split '\s+')[0].ToLowerInvariant()
        $got = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($want -ne $got) { throw "checksum check failed for ${asset}: nothing was installed." }
        Expand-Archive -LiteralPath $zip -DestinationPath $tmp
        $src = Join-Path $tmp 'gridlock-windows-x86_64'
    }

    try {
        foreach ($f in $exes) {
            if (-not (Test-Path (Join-Path $src $f))) { throw "missing $f in $src" }
        }
        # A registered boot watchdog keeps its registration; only its file is replaced.
        if ($svc -and $svc.Status -ne 'Stopped') { Stop-Service -Name GridLockSvc -Force }
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        # PresentMon (Intel, MIT) powers the before/after FPS proof; the release bundles it.
        foreach ($f in $exes + 'PresentMon-x64.exe', 'LICENSE', 'THIRD-PARTY-NOTICES.txt') {
            $from = Join-Path $src $f
            if (Test-Path $from) { Copy-Item -LiteralPath $from -Destination $dir -Force }
        }
        $shell = New-Object -ComObject WScript.Shell
        $lnk = $shell.CreateShortcut($shortcut)
        $lnk.TargetPath = Join-Path $dir 'gridlock.exe'
        $lnk.WorkingDirectory = $dir
        $lnk.Description = 'GridLock: system optimizer, security hardening and VPN manager'
        $lnk.Save()
    } finally {
        if ($tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    }
    Write-Host "GridLock installed in $dir. Start it from the Start menu."
}

$failed = $false
$result = $null
try {
    $result = Invoke-GridLockSetup
} catch {
    $failed = $true
    Write-Host "GridLock setup: $($_.Exception.Message)" -ForegroundColor Red
}
if ($Pause -and $result -ne 'skip-pause') { Read-Host 'Press Enter to close' | Out-Null }
# Only a script run as a file sets an exit code; under `irm | iex` exiting would close the console.
if ($failed -and $AsFile) { exit 1 }
