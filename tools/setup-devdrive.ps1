# ============================================================================
# setup-devdrive.ps1 - put the GridLock checkout on a Windows Dev Drive
# ----------------------------------------------------------------------------
# A Dev Drive is a ReFS volume Windows tunes for source code and build output:
# faster file operations, and Microsoft Defender scans it in "performance
# mode". Microsoft quotes up to ~30% faster builds.
#
# This creates the Dev Drive as a virtual disk FILE (a dynamically expanding
# .vhdx: it only takes the space actually used), so no partition is touched:
#   1. create the .vhdx (diskpart) and attach it
#   2. initialise it (GPT), one partition, format it as a Dev Drive (ReFS)
#   3. register a startup task that re-attaches it after every reboot (Windows
#      doesn't remount a .vhdx on its own)
#   4. clone GridLock onto it AS YOU (not as admin, so git doesn't later refuse
#      the folder as owned by someone else)
# Steps 1-3 need administrator rights: one UAC prompt, after you type YES.
#
# Usage (normal, non-admin PowerShell):
#   powershell -ExecutionPolicy Bypass -File .\tools\setup-devdrive.ps1 -DryRun
#   powershell -ExecutionPolicy Bypass -File .\tools\setup-devdrive.ps1
#     -SizeGB 64              maximum size (min 50, the Dev Drive minimum)
#     -VhdPath C:\Dev\gl.vhdx where the virtual disk file lives
#     -DriveLetter G          letter for the Dev Drive (default: first free from Z down)
#     -CloneTo G:\GridLock    where to clone the repo
#   Undo:
#     ... -Remove             detach it and remove the startup task (keeps the file)
#     ... -Remove -DeleteDisk also delete the .vhdx and everything on it
#
# Requires Windows 11 22H2 (build 22621) or newer.
# ============================================================================
param(
  [string]$VhdPath = "$env:SystemDrive\DevDrive\GridLock-DevDrive.vhdx",
  [ValidateRange(50, 4096)][int]$SizeGB = 64,
  [string]$DriveLetter = '',
  [string]$CloneTo = '',
  [switch]$DryRun,
  [switch]$Remove,
  [switch]$DeleteDisk,
  # Internal: the elevated half of the script.
  [ValidateSet('', 'Disk', 'Detach')][string]$Phase = '',
  [string]$StatusFile = ''
)

$ErrorActionPreference = 'Stop'
$TaskName = 'GridLock Dev Drive attach'
$System32 = [Environment]::GetFolderPath('System')
$PowerShellExe = [IO.Path]::Combine($System32, 'WindowsPowerShell', 'v1.0', 'powershell.exe')

function Say([string]$m, [string]$c = 'Gray') { Write-Host "  $m" -ForegroundColor $c }
function Fail([string]$m) { Write-Host "  [x] $m" -ForegroundColor Red; exit 1 }
function Write-Status([string]$line) {
  if ($StatusFile) { Add-Content -LiteralPath $StatusFile -Value $line -Encoding UTF8 }
  Write-Host $line
}

# ---------------------------------------------------------------------------
# Elevated half: disk work only. Reports through $StatusFile ("OK" / "ERR ...").
# ---------------------------------------------------------------------------
if ($Phase -eq 'Disk') {
  $created = $false
  try {
    if (Test-Path -LiteralPath $VhdPath) { throw "$VhdPath already exists - not overwriting it." }
    New-Item -ItemType Directory -Force (Split-Path $VhdPath -Parent) | Out-Null
    $dp = Join-Path $env:TEMP 'gridlock-devdrive.diskpart.txt'
    Set-Content -LiteralPath $dp -Encoding ASCII -Value "create vdisk file=`"$VhdPath`" maximum=$($SizeGB * 1024) type=expandable"
    $out = & ([IO.Path]::Combine($System32, 'diskpart.exe')) /s $dp
    Remove-Item -LiteralPath $dp -ErrorAction SilentlyContinue
    if (-not (Test-Path -LiteralPath $VhdPath)) { throw "diskpart couldn't create the virtual disk: $(($out | Select-Object -Last 3) -join ' ')" }
    $created = $true
    $disk = Mount-DiskImage -ImagePath $VhdPath -PassThru | Get-Disk
    Initialize-Disk -Number $disk.Number -PartitionStyle GPT
    New-Partition -DiskNumber $disk.Number -UseMaximumSize -DriveLetter $DriveLetter | Out-Null
    Format-Volume -DriveLetter $DriveLetter -DevDrive -FileSystem ReFS -NewFileSystemLabel 'DevDrive' -Confirm:$false | Out-Null
    # Re-attach after every reboot, as SYSTEM, before anyone signs in.
    $img = $VhdPath -replace "'", "''"
    $action = New-ScheduledTaskAction -Execute $PowerShellExe -Argument "-NoProfile -NonInteractive -Command `"Mount-DiskImage -ImagePath '$img' -ErrorAction SilentlyContinue`""
    $trigger = New-ScheduledTaskTrigger -AtStartup
    $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
    Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Principal $principal -Force | Out-Null
    Write-Status 'OK'
    exit 0
  } catch {
    $msg = $_.Exception.Message
    if ($created) {
      # Leave nothing half-made behind.
      Dismount-DiskImage -ImagePath $VhdPath -ErrorAction SilentlyContinue | Out-Null
      Remove-Item -LiteralPath $VhdPath -Force -ErrorAction SilentlyContinue
    }
    Write-Status "ERR $msg"
    exit 1
  }
}

if ($Phase -eq 'Detach') {
  try {
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $VhdPath) {
      Dismount-DiskImage -ImagePath $VhdPath -ErrorAction SilentlyContinue | Out-Null
      if ($DeleteDisk) { Remove-Item -LiteralPath $VhdPath -Force }
    }
    Write-Status 'OK'
    exit 0
  } catch {
    Write-Status "ERR $($_.Exception.Message)"
    exit 1
  }
}

# ---------------------------------------------------------------------------
# Normal half: checks, plan, confirmation, then the elevated step, then clone.
# ---------------------------------------------------------------------------
function Invoke-Elevated([string[]]$phaseArgs) {
  $status = Join-Path $env:TEMP ("gridlock-devdrive-" + [guid]::NewGuid().ToString('N') + '.txt')
  $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"") + $phaseArgs + @('-StatusFile', "`"$status`"")
  try {
    $p = Start-Process $PowerShellExe -ArgumentList $argList -Verb RunAs -Wait -PassThru -WindowStyle Hidden
  } catch {
    Fail 'The administrator prompt was declined - nothing was changed.'
  }
  $lines = @(if (Test-Path -LiteralPath $status) { Get-Content -LiteralPath $status })
  Remove-Item -LiteralPath $status -ErrorAction SilentlyContinue
  $last = $lines | Select-Object -Last 1
  if ($p.ExitCode -ne 0 -or $last -ne 'OK') {
    $why = if ($last -like 'ERR *') { $last.Substring(4) } else { "exit code $($p.ExitCode)" }
    Fail "The administrator step failed: $why"
  }
}

# A local drive path (no UNC: a share can't host an attached Dev Drive).
if ($VhdPath -notmatch '^[A-Za-z]:\\.+\.vhdx$' -or $VhdPath.Contains('"')) {
  Fail "-VhdPath must be a full local path ending in .vhdx, like C:\DevDrive\GridLock.vhdx (got: $VhdPath)"
}

if ($Remove) {
  Say "This detaches the Dev Drive at $VhdPath and removes the startup task." 'Yellow'
  if ($DeleteDisk) { Say 'It also DELETES the virtual disk file and everything on it.' 'Red' }
  if ($DryRun) { Say 'Dry run: nothing changed.'; exit 0 }
  if ((Read-Host '  Type YES to continue') -cne 'YES') { Say 'Cancelled.'; exit 0 }
  $a = @('-Phase', 'Detach', '-VhdPath', "`"$VhdPath`"")
  if ($DeleteDisk) { $a += '-DeleteDisk' }
  Invoke-Elevated $a
  Say '[+] Done.' 'Green'
  exit 0
}

# Windows 11 22H2+ and a Format-Volume that knows -DevDrive.
$problems = @()
$build = [Environment]::OSVersion.Version.Build
if ($build -lt 22621) { $problems += "Dev Drive needs Windows 11 22H2 (build 22621) or newer; this is build $build." }
$fv = Get-Command Format-Volume -ErrorAction SilentlyContinue
if (-not $fv -or -not $fv.Parameters.ContainsKey('DevDrive')) { $problems += "This Windows' Format-Volume has no -DevDrive option (needs Windows 11 22H2 with current updates)." }

# Drive letter: given, or the first free one from Z down to D.
$used = @(Get-PSDrive -PSProvider FileSystem | ForEach-Object { $_.Name.ToUpperInvariant() })
if ($DriveLetter) {
  $DriveLetter = $DriveLetter.TrimEnd(':', '\').ToUpperInvariant()
  if ($DriveLetter -notmatch '^[D-Z]$') { Fail "-DriveLetter must be a single letter D-Z (got: $DriveLetter)" }
  if ($used -contains $DriveLetter) { Fail "Drive $DriveLetter`: is already in use." }
} else {
  $DriveLetter = [char[]](90..68) | ForEach-Object { [string]$_ } | Where-Object { $used -notcontains $_ } | Select-Object -First 1
  if (-not $DriveLetter) { Fail 'No free drive letter between D and Z.' }
}
if (-not $CloneTo) { $CloneTo = "$DriveLetter`:\GridLock" }

# Room on the host drive for the file to grow into (it starts small).
$hostRoot = [IO.Path]::GetPathRoot($VhdPath)
$freeGB = $null
try { $freeGB = [math]::Floor((New-Object IO.DriveInfo $hostRoot).AvailableFreeSpace / 1GB) } catch { }

$repoRoot = Split-Path $PSScriptRoot -Parent
$repoUrl = $null
try { $repoUrl = (& git -C $repoRoot remote get-url origin 2>$null) } catch { }
if (-not $repoUrl) { $repoUrl = 'https://github.com/Con-ctrl-OS/GridLock.git' }

Write-Host ''
Say 'GridLock Dev Drive setup' 'Cyan'
Say "Virtual disk : $VhdPath (grows up to $SizeGB GB$(if ($freeGB -ne $null) { "; $freeGB GB free on $hostRoot" }))"
Say "Dev Drive    : $DriveLetter`: (ReFS, label DevDrive)"
Say "At startup   : scheduled task '$TaskName' re-attaches it"
Say "Clone        : $repoUrl -> $CloneTo"
if ($freeGB -ne $null -and $freeGB -lt 20) { $problems += "Only $freeGB GB free on $hostRoot - keep at least 20 GB for a GridLock build, or pass -VhdPath on another drive." }
if (Test-Path -LiteralPath $VhdPath) { $problems += "$VhdPath already exists. Use it as is, or pick another -VhdPath." }
foreach ($p in $problems) { Say "[!] $p" 'Yellow' }
if ($DryRun) { Say 'Dry run: nothing changed.'; exit 0 }
if ($problems.Count) { Fail 'Fix the points above and run it again.' }

Write-Host ''
Say 'Steps 1-3 run as administrator (one UAC prompt). Your existing checkout is not touched.' 'White'
if ((Read-Host '  Type YES to create the Dev Drive') -cne 'YES') { Say 'Cancelled - nothing changed.'; exit 0 }

Invoke-Elevated @('-Phase', 'Disk', '-VhdPath', "`"$VhdPath`"", '-SizeGB', "$SizeGB", '-DriveLetter', $DriveLetter)
Say "[+] Dev Drive $DriveLetter`: created and set to re-attach at startup." 'Green'

# The new volume can take a moment to show up in this (non-admin) session.
for ($i = 0; $i -lt 20 -and -not (Test-Path "$DriveLetter`:\"); $i++) { Start-Sleep -Milliseconds 500 }
if (-not (Test-Path "$DriveLetter`:\")) { Fail "The Dev Drive was created but $DriveLetter`: isn't visible yet. Sign out and in, then: git clone $repoUrl $CloneTo" }

if (Test-Path -LiteralPath $CloneTo) {
  Say "[!] $CloneTo already exists - not cloning over it." 'Yellow'
} else {
  & git clone $repoUrl $CloneTo
  if ($LASTEXITCODE -ne 0) { Fail "git clone failed - run it yourself: git clone $repoUrl $CloneTo" }
  Say "[+] Cloned to $CloneTo" 'Green'
}

Write-Host ''
Say 'Next:' 'Cyan'
Say "  cd $CloneTo"
Say '  .\install.ps1 -DefenderExclusion -FastLink'
Say 'The first build there starts from scratch (a new target folder). Your old checkout still works; delete it once you are happy.'
Say "Undo: .\tools\setup-devdrive.ps1 -Remove   (add -DeleteDisk to delete the virtual disk too)"
