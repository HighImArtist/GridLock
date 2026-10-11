# ============================================================================
# inventory.ps1 — READ-ONLY snapshot of this PC's apps and tweaks, so GridLock
# features can be planned around what you actually use.
# ----------------------------------------------------------------------------
#   powershell -ExecutionPolicy Bypass -File .\tools\inventory.ps1
#
# Writes gridlock-inventory.txt to your Desktop. It changes NOTHING, sends
# NOTHING anywhere, and collects no personal files, browsing data, accounts or
# keys — only program names/versions/publishers, startup entries, running
# program names, a few customization-tool folders and basic hardware info.
# Read the file before sharing it.
# ============================================================================
$ErrorActionPreference = 'SilentlyContinue'
$out = Join-Path ([Environment]::GetFolderPath('Desktop')) 'gridlock-inventory.txt'
$lines = New-Object System.Collections.Generic.List[string]
function Section([string]$t) { $lines.Add(''); $lines.Add("=== $t ==="); }

Section 'System'
$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$lines.Add("OS: $($os.Caption) $($os.Version) build $($os.BuildNumber)")
$lines.Add("CPU: $($cpu.Name)")
Get-CimInstance Win32_VideoController | ForEach-Object { $lines.Add("GPU: $($_.Name) driver $($_.DriverVersion)") }
$lines.Add("RAM: {0:N0} GB" -f ((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB))
Get-NetAdapter -Physical | Where-Object Status -eq 'Up' | ForEach-Object { $lines.Add("NIC: $($_.InterfaceDescription) ($($_.MediaType), $($_.LinkSpeed))") }

Section 'Installed programs (name | version | publisher)'
$keys = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
Get-ItemProperty $keys | Where-Object { $_.DisplayName -and -not $_.SystemComponent } |
  Sort-Object DisplayName -Unique |
  ForEach-Object { $lines.Add("$($_.DisplayName) | $($_.DisplayVersion) | $($_.Publisher)") }

Section 'Store / Appx apps (non-framework)'
Get-AppxPackage | Where-Object { -not $_.IsFramework -and $_.SignatureKind -ne 'System' } |
  Sort-Object Name | ForEach-Object { $lines.Add("$($_.Name) $($_.Version)") }

Section 'winget packages'
if (Get-Command winget -ErrorAction SilentlyContinue) {
  winget list --accept-source-agreements 2>$null | ForEach-Object { $lines.Add($_) }
} else { $lines.Add('winget not available') }

Section 'Startup entries (name | command, user-profile paths shortened)'
Get-CimInstance Win32_StartupCommand | ForEach-Object {
  $cmd = $_.Command -replace [regex]::Escape($env:USERPROFILE), '%USERPROFILE%'
  $lines.Add("$($_.Name) | $cmd")
}

Section 'Running programs (unique names)'
Get-Process | Select-Object -ExpandProperty ProcessName -Unique | Sort-Object | ForEach-Object { $lines.Add($_) }

Section 'Customization tool folders present'
$probe = @(
  "$env:ProgramFiles\Windhawk", "$env:ProgramFiles\Rainmeter", "$env:ProgramFiles\StartAllBack",
  "$env:ProgramFiles\Stardock", "$env:ProgramFiles\ExplorerPatcher", "$env:LOCALAPPDATA\Programs\Flow Launcher",
  "$env:ProgramFiles\PowerToys", "$env:LOCALAPPDATA\Microsoft\PowerToys", "$env:ProgramFiles\Nilesoft Shell",
  "$env:ProgramFiles\TranslucentTB", "$env:LOCALAPPDATA\Programs\Lively Wallpaper", "${env:ProgramFiles(x86)}\Steam\steamapps\common\wallpaper_engine",
  "$env:ProgramFiles\RoundedTB", "$env:ProgramFiles\Open-Shell", "$env:APPDATA\yasb", "$env:USERPROFILE\.glzr"
)
foreach ($p in $probe) { if (Test-Path $p) { $lines.Add(($p -replace [regex]::Escape($env:USERPROFILE), '%USERPROFILE%')) } }

Section 'Power plan'
powercfg /getactivescheme | ForEach-Object { $lines.Add($_) }

$lines | Set-Content -Path $out -Encoding UTF8
Write-Host "Saved: $out" -ForegroundColor Green
Write-Host "Read it first, then paste it to Claude (or attach the file)." -ForegroundColor DarkGray
