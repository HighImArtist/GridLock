#Requires -Version 5.1
# DEV-ONLY quick redeploy: copies the freshly built GridLock.exe (and gridlock-svc.exe
# if built; the GridLockSvc service is stopped/restarted around the copy) over an
# EXISTING MSI install, bypassing the MSI. Use it only to iterate on a dev box;
# real installs go through install.ps1 / build-msi.ps1.
# Run elevated from the repo root after `npm run tauri build` / build-msi.ps1 -NoSign.
$ErrorActionPreference = 'Stop'

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) { throw 'install_local.ps1 must run as Administrator (it writes to Program Files).' }

$rel = Join-Path $PSScriptRoot 'src-tauri\target\release'
$dst = Join-Path $env:ProgramFiles 'GridLock'
if (-not (Test-Path (Join-Path $dst 'GridLock.exe'))) { throw "No existing install at $dst - install the MSI first (install.ps1)." }
if (-not (Test-Path (Join-Path $rel 'GridLock.exe'))) { throw "No build at $rel\GridLock.exe - build first." }

Get-Process GridLock -ErrorAction SilentlyContinue | Stop-Process -Force
$svc = Get-Service GridLockSvc -ErrorAction SilentlyContinue
$svcExe = Join-Path $rel 'gridlock-svc.exe'
$svcWasRunning = $svc -and $svc.Status -eq 'Running'
if ($svcWasRunning) { Stop-Service GridLockSvc -Force; $svc.WaitForStatus('Stopped', '00:00:15') }
Start-Sleep -Milliseconds 400

try {
  Copy-Item (Join-Path $rel 'GridLock.exe') (Join-Path $dst 'GridLock.exe') -Force
  if ((Test-Path $svcExe) -and (Get-Item $svcExe).Length -gt 4096) {
    Copy-Item $svcExe (Join-Path $dst 'gridlock-svc.exe') -Force
  } else {
    Write-Warning 'gridlock-svc.exe not built (or placeholder) - service binary left unchanged.'
  }
}
finally {
  if ($svcWasRunning) { Start-Service GridLockSvc }
}
Get-ChildItem $dst -Filter *.exe | ForEach-Object { "OK $($_.Name) size=$($_.Length) time=$($_.LastWriteTime)" }
