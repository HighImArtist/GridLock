# ============================================================================
# build-msi.ps1 - one-shot GridLock release build (works from a fresh clone)
# ----------------------------------------------------------------------------
#   powershell -ExecutionPolicy Bypass -File .\build-msi.ps1            # build + sign
#   powershell -ExecutionPolicy Bypass -File .\build-msi.ps1 -NoSign    # build only
#   ... -FastLink   link with Rust's bundled rust-lld instead of MSVC link.exe
#                 (faster links; opt-in until it's proven on more machines)
#
# Steps:
#   1. npm ci (only if node_modules doesn't match package-lock.json).
#   2. Ensure a sidecar file exists at binaries/gridlock-svc-<host triple>.exe.
#      tauri.conf.json `externalBin` points there and tauri-build's build.rs
#      fails (ResourcePathNotFound) if it is missing - even when building the
#      sidecar itself. binaries/ is gitignored, so a fresh clone gets an empty
#      placeholder first to break that chicken-and-egg.
#   3. Build gridlock-svc FROM SOURCE (cargo --locked) and stage the real exe over
#      the placeholder, so the MSI can never ship a stale or placeholder service.
#   4. `tauri build --no-bundle` (Vite + Cargo --locked) -> GridLock.exe.
#   5. If signing: sign GridLock.exe + the staged gridlock-svc.exe BEFORE bundling.
#   6. `tauri bundle` -> MSI; if signing, sign the MSI (sign.ps1).
#   7. Print the MSI path + SHA-256.
#
# Local-only: never publishes. npm/npx are called as *.cmd so Windows
# PowerShell 5.1 passes `--` through to the Tauri CLI unchanged.
# ============================================================================
param([switch]$NoSign, [switch]$FastLink)

$ErrorActionPreference = 'Stop'
$root   = $PSScriptRoot
$tauri  = Join-Path $root 'src-tauri'
$binDir = Join-Path $tauri 'binaries'

# Native commands don't throw on failure in PS 5.1, even under 'Stop'.
function Invoke-Native([string]$what, [scriptblock]$cmd) {
  & $cmd
  if ($LASTEXITCODE -ne 0) { throw "$what failed (exit $LASTEXITCODE)" }
}

Push-Location $root
try {
  # Host triple (what tauri-build looks for when no --target is given).
  $rustcInfo = & rustc -vV
  if ($LASTEXITCODE -ne 0) { throw 'rustc -vV failed - is Rust installed?' }
  $triple = (($rustcInfo | Select-String '^host:\s*(\S+)').Matches[0].Groups[1].Value)
  if (-not $triple) { throw 'could not determine host triple from rustc -vV' }
  $sidecar = Join-Path $binDir "gridlock-svc-$triple.exe"

  # -FastLink: Rust's bundled LLVM linker. Set for this build only (env var,
  # restored in `finally`), so nothing about the machine or repo changes.
  $linkerVar = "CARGO_TARGET_$($triple.ToUpperInvariant().Replace('-', '_'))_LINKER"
  $prevLinker = [Environment]::GetEnvironmentVariable($linkerVar, 'Process')
  if ($FastLink) {
    $sysroot = (& rustc --print sysroot).Trim()
    $lld = Join-Path $sysroot "lib/rustlib/$triple/bin/rust-lld.exe"
    if (Test-Path $lld) {
      [Environment]::SetEnvironmentVariable($linkerVar, 'rust-lld.exe', 'Process')
      Write-Host "      -FastLink: linking with rust-lld ($lld)" -ForegroundColor DarkGray
    } else {
      Write-Host "      -FastLink: rust-lld not found in this toolchain ($lld) - using the default linker" -ForegroundColor Yellow
    }
  }

  # npm ci only when node_modules doesn't match package-lock.json (the stamp
  # install.ps1 writes too). A present-but-stale node_modules is reinstalled.
  $lockHash = (Get-FileHash (Join-Path $root 'package-lock.json') -Algorithm SHA256).Hash
  $stamp = Join-Path $root 'node_modules/.gridlock-lock.sha256'
  if ((Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $lockHash)) {
    Write-Host '[1/6] npm dependencies match package-lock.json - skipping npm ci.' -ForegroundColor DarkGray
  } else {
    Write-Host '[1/6] npm ci (node_modules missing or out of date)...' -ForegroundColor Cyan
    Invoke-Native 'npm ci' { npm.cmd ci }
    Set-Content -Path $stamp -Value $lockHash -NoNewline
  }

  Write-Host "[2/6] Building gridlock-svc sidecar (release, --locked, $triple)..." -ForegroundColor Cyan
  New-Item -ItemType Directory -Force $binDir | Out-Null
  if (-not (Test-Path $sidecar)) {
    # Empty placeholder so tauri-build's externalBin check passes; replaced below.
    New-Item -ItemType File -Force $sidecar | Out-Null
    Write-Host "      created placeholder $sidecar" -ForegroundColor DarkGray
  }
  # `custom-protocol` matches the tauri feature set `tauri build` uses, so the
  # tauri crate is compiled once and reused by step 3.
  Invoke-Native 'gridlock-svc build' {
    cargo build --release --locked --manifest-path "$tauri/Cargo.toml" --features svc,custom-protocol --bin gridlock-svc
  }
  $built = Join-Path $tauri 'target/release/gridlock-svc.exe'
  $bytes = [System.IO.File]::ReadAllBytes($built)
  if ($bytes.Length -lt 4096 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
    throw "gridlock-svc build produced no real PE at $built (placeholder?)"
  }
  Copy-Item $built $sidecar -Force
  Write-Host "      staged binaries/gridlock-svc-$triple.exe ($($bytes.Length) bytes)" -ForegroundColor DarkGray

  Write-Host '[3/6] tauri build --no-bundle (Vite + Cargo --locked)...' -ForegroundColor Cyan
  Invoke-Native 'tauri build' { npx.cmd tauri build --no-bundle '--' --locked }

  $appExe = Join-Path $tauri 'target/release/GridLock.exe'
  if (-not (Test-Path $appExe)) { throw "GridLock.exe not found at $appExe" }

  if (-not $NoSign) {
    Write-Host '[4/6] Signing GridLock.exe + gridlock-svc.exe (sign.ps1)...' -ForegroundColor Cyan
    & (Join-Path $root 'sign.ps1') -Path $appExe, $sidecar
  } else {
    Write-Host '[4/6] Skipped exe signing (-NoSign).' -ForegroundColor DarkGray
  }

  Write-Host '[5/6] tauri bundle (MSI: app + svc sidecar + PresentMon)...' -ForegroundColor Cyan
  Invoke-Native 'tauri bundle' { npx.cmd tauri bundle }

  $msi = Get-ChildItem (Join-Path $tauri 'target/release/bundle/msi/*.msi') |
         Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if (-not $msi) { throw 'no MSI produced' }

  # A repo inside an EFS-encrypted folder produces an encrypted MSI. Windows
  # Installer opens packages as SYSTEM, which can't read the user's EFS files
  # (msiexec 1620 "could not be opened"), and other PCs can't either. Ship it
  # decrypted.
  if ((Get-Item -LiteralPath $msi.FullName).Attributes -band [IO.FileAttributes]::Encrypted) {
    [IO.File]::Decrypt($msi.FullName)
    Write-Host '      The MSI was EFS-encrypted (encrypted folder): decrypted it so Windows Installer and other PCs can open it.' -ForegroundColor DarkGray
  }

  if (-not $NoSign) {
    Write-Host '[6/6] Signing MSI (sign.ps1)...' -ForegroundColor Cyan
    & (Join-Path $root 'sign.ps1') -Path $msi.FullName
  } else {
    Write-Host '[6/6] Skipped MSI signing (-NoSign).' -ForegroundColor DarkGray
  }

  $hash = (Get-FileHash $msi.FullName -Algorithm SHA256).Hash
  Write-Host ''
  Write-Host "MSI:    $($msi.FullName)" -ForegroundColor Green
  Write-Host "Size:   $([math]::Round($msi.Length/1MB,2)) MB" -ForegroundColor Green
  Write-Host "SHA256: $hash" -ForegroundColor Green
}
finally {
  if ($linkerVar) { [Environment]::SetEnvironmentVariable($linkerVar, $prevLinker, 'Process') }
  Pop-Location
}
