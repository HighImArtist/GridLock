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
  if ($p.ExitCode -ne 0) { throw "msiexec failed ($($p.ExitCode))" }

  # Verify the installed binary: signature present + requireAdministrator manifest.
  $installed = "C:\Program Files\GridLock\GridLock.exe"
  Say "installed exe exists=$(Test-Path $installed)"
  if (Test-Path $installed) {
    $sig = Get-AuthenticodeSignature $installed
    Say "installed exe signature=$($sig.Status) signer=$($sig.SignerCertificate.Subject) ts=$($sig.TimeStamperCertificate.Subject)"
    $man = (Select-String -Path $installed -Pattern 'requireAdministrator' -SimpleMatch -ErrorAction SilentlyContinue | Select-Object -First 1)
    Say "installed exe requireAdministrator=$([bool]$man)"
  }
  $msiSig = Get-AuthenticodeSignature $Msi
  Say "msi signature=$($msiSig.Status) ts=$($msiSig.TimeStamperCertificate.Subject)"
  Say "DONE-OK"
}
catch {
  Say "ERROR: $($_.Exception.Message)"
}
finally {
  Stop-Transcript | Out-Null
}
