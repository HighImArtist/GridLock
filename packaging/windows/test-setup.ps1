<#
Tests GridLock-Setup-x86_64.exe on a clean Windows machine (the GitHub runner,
which has no graphics card and no Visual C++ Redistributable of its own beyond
what Visual Studio brought): silent install, files, shortcuts, Settings > Apps
entry, no runtime DLL needed, the read-only report, the real window, silent
removal. Throws on the first failure.

  powershell -NoProfile -ExecutionPolicy Bypass -File test-setup.ps1 -Setup GridLock-Setup-x86_64.exe [-Shots shots]
#>
param([Parameter(Mandatory)][string]$Setup, [string]$Shots = 'shots')
$ErrorActionPreference = 'Stop'

$dir = Join-Path $env:ProgramFiles 'GridLock'
$exe = Join-Path $dir 'gridlock.exe'
$uninstaller = Join-Path $dir 'Uninstall GridLock.exe'
$startMenu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\GridLock.lnk'
$desktop = Join-Path $env:PUBLIC 'Desktop\GridLock.lnk'
$key = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\GridLock'
New-Item -ItemType Directory -Force $Shots | Out-Null

function Wait-Until([scriptblock]$cond, [int]$seconds, [string]$what) {
    $end = (Get-Date).AddSeconds($seconds)
    while (-not (& $cond)) {
        if ((Get-Date) -gt $end) { throw "timed out: $what" }
        Start-Sleep -Milliseconds 500
    }
}

# 1. Silent install
$p = Start-Process -FilePath (Resolve-Path $Setup) -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "setup exit code $($p.ExitCode)" }
foreach ($f in 'gridlock.exe', 'gridlock-helper.exe', 'gridlock-svc.exe', 'PresentMon-x64.exe', 'LICENSE', 'THIRD-PARTY-NOTICES.txt', 'Uninstall GridLock.exe') {
    if (-not (Test-Path (Join-Path $dir $f))) { throw "$f not installed" }
}
foreach ($l in $startMenu, $desktop) { if (-not (Test-Path $l)) { throw "no shortcut $l" } }
$reg = Get-ItemProperty $key
"installed: $($reg.DisplayName) $($reg.DisplayVersion) in $($reg.InstallLocation)"
if ($reg.DisplayName -ne 'GridLock' -or -not $reg.QuietUninstallString) { throw 'Settings > Apps entry incomplete' }

# 2. No Visual C++ runtime DLL needed (1.2.0 needed VCRUNTIME140.dll and did not start without it)
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -property installationPath
$dumpbin = Get-ChildItem "$vs\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" | Select-Object -First 1
foreach ($f in 'gridlock.exe', 'gridlock-helper.exe', 'gridlock-svc.exe') {
    $deps = & $dumpbin.FullName /nologo /dependents (Join-Path $dir $f) | Where-Object { $_ -match '\.dll\s*$' } | ForEach-Object { $_.Trim() }
    $bad = $deps | Where-Object { $_ -match '^(vcruntime|msvcp|api-ms-win-crt-)' }
    "$f needs: $($deps -join ', ')"
    if ($bad) { throw "$f still needs $($bad -join ', ')" }
}

# 3. The read-only report from the installed program
$probe = Join-Path $Shots 'probe.json'
$p = Start-Process $exe -ArgumentList '--probe' -Wait -PassThru -RedirectStandardOutput $probe
if ($p.ExitCode -ne 0 -or (Get-Item $probe).Length -eq 0) { throw "probe failed ($($p.ExitCode))" }

# 4. The real window, on a machine without a graphics card (1.2.0 could not open it here)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$app = Start-Process $exe -PassThru
$win = $null
try {
    Wait-Until { $app.Refresh(); $app.HasExited -or ($app.MainWindowTitle -like 'GridLock*') } 60 'GridLock window'
    if ($app.HasExited) { throw "gridlock.exe exited with $($app.ExitCode) instead of opening its window" }
    $win = $app.MainWindowTitle
    Start-Sleep -Seconds 8
    $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
    $bmp.Save((Join-Path (Resolve-Path $Shots) 'setup-window.png'))
    $app.Refresh()
    if ($app.HasExited) { throw "gridlock.exe closed after opening (exit $($app.ExitCode))" }
    "window open: '$win', still running after 8 s"
} finally {
    if (-not $app.HasExited) { Stop-Process -Id $app.Id -Force; $app.WaitForExit(10000) | Out-Null }
}

# 5. Silent removal (the uninstaller hands over to a copy of itself, so wait for the result)
$p = Start-Process $uninstaller -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "uninstaller exit code $($p.ExitCode)" }
Wait-Until { -not (Test-Path $exe) -and -not (Test-Path $key) } 60 'removal'
foreach ($l in $startMenu, $desktop) { if (Test-Path $l) { throw "shortcut left behind: $l" } }
Wait-Until { -not (Test-Path $dir) } 30 'install folder removed'
'setup test passed: install, no runtime DLL, report, window, removal'
