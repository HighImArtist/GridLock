#requires -Version 5.1
<#
  sign.ps1 - sign the GridLock MSI with a code-signing certificate.

  Real cert later : set $env:GRIDLOCK_CERT_THUMBPRINT to your OV/EV cert's
                    SHA-1 thumbprint (the one-line swap) and re-run. Done.
  Self-signed now : with no thumbprint set, this creates (once) a local
                    self-signed code-signing cert, trusts it on THIS machine
                    only, and signs with it. Valid for local installs;
                    SmartScreen still warns off-machine (expected, deferred).

  Local-only by design - never uploads or publishes. Run AFTER `npm run tauri
  build`; tauri.conf.json keeps certificateThumbprint=null so the unsigned MSI
  is signed here as a post-build step (keeps thumbprints out of source).
#>
[CmdletBinding()]
param(
  [string] $MsiPath,
  [string] $Thumbprint   = $env:GRIDLOCK_CERT_THUMBPRINT,
  [string] $TimestampUrl = 'http://timestamp.digicert.com',
  [string] $Subject      = 'GridLock Self-Signed (local trust only)'
)

$ErrorActionPreference = 'Stop'

function Find-SignTool {
  $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if ($cmd) { return $cmd.Source }
  $roots = @("${env:ProgramFiles(x86)}\Windows Kits\10\bin",
             "${env:ProgramFiles}\Windows Kits\10\bin")
  foreach ($root in $roots) {
    if (-not (Test-Path $root)) { continue }
    $hit = Get-ChildItem -Path $root -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
           Where-Object { $_.FullName -match '\\x64\\' } |
           Sort-Object FullName -Descending | Select-Object -First 1
    if ($hit) { return $hit.FullName }
  }
  throw "signtool.exe not found. Install the Windows 10/11 SDK."
}

function Resolve-Msi {
  param([string] $Path)
  if ($Path) { return (Resolve-Path $Path).Path }
  $dir = Join-Path $PSScriptRoot 'src-tauri\target\release\bundle\msi'
  $msi = Get-ChildItem -Path $dir -Filter *.msi -ErrorAction SilentlyContinue |
         Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if (-not $msi) { throw "No MSI found in $dir. Run 'npm run tauri build' first." }
  return $msi.FullName
}

function Get-OrCreateSelfSigned {
  param([string] $Subject)
  $existing = Get-ChildItem Cert:\CurrentUser\My |
              Where-Object { $_.Subject -eq "CN=$Subject" -and $_.NotAfter -gt (Get-Date) } |
              Sort-Object NotAfter -Descending | Select-Object -First 1
  if ($existing) { return $existing }

  Write-Host "Creating self-signed code-signing certificate: CN=$Subject"
  $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=$Subject" `
            -CertStoreLocation Cert:\CurrentUser\My -KeyExportPolicy NonExportable `
            -KeyUsage DigitalSignature -NotAfter (Get-Date).AddYears(5)

  # Local trust only: this user's Trusted Root + Trusted Publishers.
  foreach ($storeName in 'Root','TrustedPublisher') {
    $store = New-Object System.Security.Cryptography.X509Certificates.X509Store($storeName,'CurrentUser')
    $store.Open('ReadWrite'); $store.Add($cert); $store.Close()
  }
  return $cert
}

$signtool = Find-SignTool
$msi      = Resolve-Msi -Path $MsiPath

if (-not $Thumbprint) {
  $cert = Get-OrCreateSelfSigned -Subject $Subject
  $Thumbprint = $cert.Thumbprint
  Write-Host "Using self-signed thumbprint: $Thumbprint"
} else {
  Write-Host "Using provided thumbprint: $Thumbprint"
}

$signArgs = @('sign','/fd','sha256','/sha1',$Thumbprint,'/td','sha256','/tr',$TimestampUrl,$msi)
Write-Host "signtool $($signArgs -join ' ')"
& $signtool @signArgs
if ($LASTEXITCODE -ne 0) { throw "signtool sign failed ($LASTEXITCODE)." }

& $signtool verify /pa /v $msi
if ($LASTEXITCODE -ne 0) { throw "signtool verify failed ($LASTEXITCODE)." }

Write-Host "Signed and verified: $msi"
