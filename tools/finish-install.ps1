# GridLock — elevated install step. Installs the freshly-built SIGNED MSI and
# verifies the installed binary. Launched elevated via Start-Process -Verb RunAs
# (normal software install — one UAC prompt). Does NOT modify any certificate
# store; machine-wide trust is a separate, user-approved decision.
# All output is transcripted to -Log so the caller can read the result.
#
#   -Msi <path to .msi>  -Log <log path>
[CmdletBinding()]
param(
  [Parameter(Mandatory)] [string]$Msi,
  [Parameter(Mandatory)] [string]$Log
)
$ErrorActionPreference = 'Stop'
if (Test-Path $Log) { Remove-Item $Log -Force }
Start-Transcript -Path $Log -Force | Out-Null
function Say($m){ Write-Host "  $m" }

$failed = $false
try {
  $elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
  Say "elevated=$elevated"
  if (-not $elevated) { throw "not elevated" }
  if (-not (Test-Path $Msi)) { throw "MSI not found: $Msi" }

  # Stop a running instance, then install (already elevated -> no 2nd UAC).
  Get-Process GridLock -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
  Say "installing $(Split-Path $Msi -Leaf) ..."
  $p = Start-Process msiexec.exe -ArgumentList "/i `"$Msi`" /qb /norestart" -Wait -PassThru
  Say "msiexec exit=$($p.ExitCode)"
  if ($p.ExitCode -eq 3010) { Say "msiexec: success, reboot required" }
  elseif ($p.ExitCode -ne 0) { throw "msiexec failed ($($p.ExitCode))" }

  # Verify the installed binary: signature present + asInvoker manifest. GridLock
  # is asInvoker BY DESIGN (see src-tauri/gridlock.exe.manifest); it elevates on
  # demand via its "Restart as Administrator" flow (relaunch_as_admin).
  $installed = Join-Path $env:ProgramFiles 'GridLock\GridLock.exe'
  Say "installed exe exists=$(Test-Path $installed)"
  if (Test-Path $installed) {
    $sig = Get-AuthenticodeSignature $installed
    Say "installed exe signature=$($sig.Status) signer=$($sig.SignerCertificate.Subject) ts=$($sig.TimeStamperCertificate.Subject)"
    $man = (Select-String -Path $installed -Pattern 'level="asInvoker"' -SimpleMatch -ErrorAction SilentlyContinue | Select-Object -First 1)
    Say "installed exe asInvoker manifest=$([bool]$man)"
    if (-not $man) { throw "installed exe is missing the expected asInvoker manifest" }
  }
  $msiSig = Get-AuthenticodeSignature $Msi
  Say "msi signature=$($msiSig.Status) ts=$($msiSig.TimeStamperCertificate.Subject)"
  Say "DONE-OK"
}
catch {
  Say "ERROR: $($_.Exception.Message)"
  $failed = $true
}
finally {
  Stop-Transcript | Out-Null
}
if ($failed) { exit 1 }
