# ============================================================================
# build-msi.ps1 — one-shot GridLock release build
# ----------------------------------------------------------------------------
# Rebuilds the gridlock-svc boot-watchdog sidecar FROM SOURCE (so the MSI can
# never ship a stale service), stages it where Tauri's externalBin expects it,
# then runs `tauri build`, signs the result, and prints the artifact SHA-256.
#
#   pwsh ./build-msi.ps1            # build + sign
#   pwsh ./build-msi.ps1 -NoSign    # build only
#
# Install/relaunch is left to the existing per-change workflow (this script
# never publishes — local-only, matching the project's release policy).
# ============================================================================
param([switch]$NoSign)

$ErrorActionPreference = 'Stop'
$root   = $PSScriptRoot
$triple = 'x86_64-pc-windows-msvc'

Write-Host '[1/3] Building gridlock-svc sidecar (release)...' -ForegroundColor Cyan
cargo build --release --manifest-path "$root/src-tauri/Cargo.toml" --features svc --bin gridlock-svc
if ($LASTEXITCODE -ne 0) { throw 'gridlock-svc build failed' }

$binDir = Join-Path $root 'src-tauri/binaries'
New-Item -ItemType Directory -Force $binDir | Out-Null
Copy-Item "$root/src-tauri/target/release/gridlock-svc.exe" `
          (Join-Path $binDir "gridlock-svc-$triple.exe") -Force
Write-Host "      staged binaries/gridlock-svc-$triple.exe" -ForegroundColor DarkGray

Write-Host '[2/3] tauri build (bundles app + svc sidecar + PresentMon)...' -ForegroundColor Cyan
npm run tauri build
if ($LASTEXITCODE -ne 0) { throw 'tauri build failed' }

$msi = Get-ChildItem "$root/src-tauri/target/release/bundle/msi/*.msi" |
       Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msi) { throw 'no MSI produced' }

if (-not $NoSign) {
  Write-Host '[3/3] Signing (sign.ps1)...' -ForegroundColor Cyan
  & "$root/sign.ps1"
} else {
  Write-Host '[3/3] Skipped signing (-NoSign).' -ForegroundColor DarkGray
}

$hash = (Get-FileHash $msi.FullName -Algorithm SHA256).Hash
Write-Host ''
Write-Host "MSI:    $($msi.FullName)" -ForegroundColor Green
Write-Host "Size:   $([math]::Round($msi.Length/1MB,2)) MB" -ForegroundColor Green
Write-Host "SHA256: $hash" -ForegroundColor Green
