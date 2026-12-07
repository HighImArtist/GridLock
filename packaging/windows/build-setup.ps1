<#
Builds GridLock-Setup-x86_64.exe with NSIS from a folder that already holds
gridlock.exe, gridlock-helper.exe, gridlock-svc.exe, PresentMon-x64.exe,
LICENSE and THIRD-PARTY-NOTICES.txt. Installs NSIS (Chocolatey) when missing.

  pwsh packaging/windows/build-setup.ps1 -Stage gridlock-windows-x86_64 -Version 1.2.1 -Out GridLock-Setup-x86_64.exe
#>
param([Parameter(Mandatory)][string]$Stage, [Parameter(Mandatory)][string]$Version, [string]$Out = 'GridLock-Setup-x86_64.exe')
$ErrorActionPreference = 'Stop'
$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) { $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
if (-not (Test-Path $makensis)) {
    choco install nsis --yes --no-progress | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'could not install NSIS' }
}
$outPath = [IO.Path]::GetFullPath($Out)
& $makensis /V2 "/DVERSION=$Version" "/DSRC=$((Resolve-Path $Stage).Path)" "/DOUT=$outPath" (Join-Path $PSScriptRoot 'gridlock.nsi')
if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
"built $outPath ($((Get-Item $outPath).Length) bytes)"
