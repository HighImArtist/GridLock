#requires -Version 5.1
<#
  sign.ps1 - Authenticode-sign GridLock artifacts (MSI, GridLock.exe,
  gridlock-svc.exe) with a code-signing certificate. build-msi.ps1 calls it for
  both exes BEFORE bundling and for the MSI after.

    .\sign.ps1                         # newest MSI in target\release\bundle\msi
    .\sign.ps1 -Path a.exe, b.exe      # explicit files (alias: -MsiPath)

  Real cert later : set $env:GRIDLOCK_CERT_THUMBPRINT to your OV/EV cert's
                    SHA-1 thumbprint (the one-line swap) and re-run. Done.
  Self-signed now : with no thumbprint set, this creates (once) a local
                    self-signed code-signing cert, trusts it for THIS user
                    only, and signs with it. Valid for local installs;
                    SmartScreen still warns off-machine (expected, deferred).

  SECURITY WARNING (self-signed mode): the cert is added to the CurrentUser
  *Trusted Root* and *Trusted Publishers* stores, and its private key sits in
  CurrentUser\My. Any process running as this user can use that key to sign
  code that this user's Windows will then treat as trusted. Only use self-signed
  mode on a dev machine you control; remove the cert (certmgr.msc -> search
  "GridLock Self-Signed") when done. Prefer a real OV/EV cert via
  GRIDLOCK_CERT_THUMBPRINT. Windows shows a confirmation dialog for the Root add.

  Local-only by design - never uploads or publishes. tauri.conf.json keeps
  certificateThumbprint=null so signing happens here (keeps thumbprints out of
  source).
#>
[CmdletBinding()]
param(
  [Alias('MsiPath')] [string[]] $Path,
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
  Write-Warning ("Self-signed mode: adding CN=$Subject to CurrentUser Trusted Root + " +
    "Trusted Publishers. Anything signed with its key will be trusted for this user. " +
    "Dev machines only; set GRIDLOCK_CERT_THUMBPRINT to use a real certificate.")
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
$targets  = if ($Path) { $Path | ForEach-Object { (Resolve-Path $_).Path } } else { @(Resolve-Msi) }

if (-not $Thumbprint) {
  $cert = Get-OrCreateSelfSigned -Subject $Subject
  $Thumbprint = $cert.Thumbprint
  Write-Host "Using self-signed thumbprint: $Thumbprint"
} else {
  Write-Host "Using provided thumbprint: $Thumbprint"
}

foreach ($file in $targets) {
  $signArgs = @('sign','/fd','sha256','/sha1',$Thumbprint,'/td','sha256','/tr',$TimestampUrl,$file)
  Write-Host "signtool $($signArgs -join ' ')"
  & $signtool @signArgs
  if ($LASTEXITCODE -ne 0) { throw "signtool sign failed ($LASTEXITCODE): $file" }

  & $signtool verify /pa /v $file
  if ($LASTEXITCODE -ne 0) { throw "signtool verify failed ($LASTEXITCODE): $file" }

  Write-Host "Signed and verified: $file"
}
