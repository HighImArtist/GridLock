# CDP verification for Phase 3: EXE/MSI Interceptor (in-process notify watcher
# + WinVerifyTrust + TOCTOU deny-write lock). Confirms: panel mounts, watcher
# arms/disarms via the new commands, a dropped unsigned .exe and a copied
# signed .exe are both intercepted and verdicts flow to the audit/event bus.
$ErrorActionPreference = 'Stop'
$exe = 'C:\Users\User\gridlock\src-tauri\target\release\GridLock.exe'
$dl  = Join-Path $env:USERPROFILE 'Downloads'
$unsignedFile = Join-Path $dl 'gridlock_cdp_unsigned.exe'
$signedFile   = Join-Path $dl 'gridlock_cdp_signed.exe'
Remove-Item $unsignedFile, $signedFile -Force -ErrorAction SilentlyContinue

Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9222'
Start-Process $exe
Start-Sleep -Seconds 9

$t  = (Invoke-RestMethod 'http://localhost:9222/json') | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
$ws = $t.webSocketDebuggerUrl
function Eval($expr) {
  $c = New-Object System.Net.WebSockets.ClientWebSocket; $ct = [System.Threading.CancellationToken]::None
  $c.ConnectAsync([Uri]$ws, $ct).Wait()
  $m = @{ id = 1; method = 'Runtime.evaluate'; params = @{ expression = $expr; returnByValue = $true; awaitPromise = $true } } | ConvertTo-Json -Compress -Depth 6
  $b = [System.Text.Encoding]::UTF8.GetBytes($m); $c.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait()
  $buf = New-Object byte[] 65536; $seg = [ArraySegment[byte]]::new($buf)
  $r = $c.ReceiveAsync($seg, $ct); $r.Wait()
  $resp = [System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Result.Count); $c.Dispose()
  return ($resp | ConvertFrom-Json).result.result.value
}

Write-Output '== EXE INTERCEPTOR (Phase 3) =='
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=exe]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'EXE Interceptor') { break } }
Write-Output ("title             => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output ("status (initial)  => " + (Eval 'document.getElementById("exe-status")?.textContent'))
Write-Output ("watch dirs        => " + (Eval 'document.getElementById("exe-dirs")?.textContent'))
Write-Output ("toggle label      => " + (Eval 'document.getElementById("exe-toggle")?.textContent'))

# Arm the watcher.
[void](Eval 'document.getElementById("exe-toggle")?.click()')
for ($i=0; $i -lt 15; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.getElementById("exe-status")?.textContent') -eq 'ARMED') { break } }
Write-Output ("status (armed)    => " + (Eval 'document.getElementById("exe-status")?.textContent'))
Write-Output ("armed event       => " + (Eval '/INTERCEPTOR ARMED/.test(document.getElementById("exe-events")?.textContent||"")'))

# Drop test binaries: a REAL unsigned PE (our own freshly built exe — exercises
# the TRUST_E_NOSIGNATURE path) and a copy of a signed vendor exe.
Write-Output '-- dropping test files into Downloads --'
Copy-Item $exe $unsignedFile
$signedSrc = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
if (Test-Path $signedSrc) { Copy-Item $signedSrc $signedFile }

# Wait for both verdicts (lock retry + WinVerifyTrust + VT can take ~10-30s).
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
  Start-Sleep -Seconds 2
  $txt = Eval 'document.getElementById("exe-events")?.textContent||""'
  $haveU = $txt -match 'gridlock_cdp_unsigned\.exe'
  $haveS = (-not (Test-Path $signedFile)) -or ($txt -match 'gridlock_cdp_signed\.exe')
  if ($haveU -and $haveS) { break }
}
Write-Output ("unsigned caught   => " + (Eval '/EXE INTERCEPTED/.test(document.getElementById("exe-events")?.textContent||"") && /gridlock_cdp_unsigned\.exe/.test(document.getElementById("exe-events")?.textContent||"")'))
Write-Output ("unsigned verdict  => " + (Eval '(function(){var r=[...document.querySelectorAll("#exe-events .audit-row")].find(x=>/unsigned\.exe/.test(x.textContent));return r?r.textContent.trim().replace(/\s+/g," "):"(none)"})()'))
if (Test-Path $signedFile) {
  Write-Output ("signed caught     => " + (Eval '/gridlock_cdp_signed\.exe/.test(document.getElementById("exe-events")?.textContent||"")'))
  Write-Output ("signed verdict    => " + (Eval '(function(){var r=[...document.querySelectorAll("#exe-events .audit-row")].find(x=>/signed\.exe/.test(x.textContent)&&!/unsigned/.test(x.textContent));return r?r.textContent.trim().replace(/\s+/g," "):"(none)"})()'))
}

# Cross-panel propagation: dashboard event list shows the intercept too.
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=dashboard]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'Dashboard') { break } }
Write-Output ("on dashboard too  => " + (Eval '/INTERCEPTED/.test(document.getElementById("d-events")?.textContent||"")'))

# Disarm.
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=exe]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'EXE Interceptor') { break } }
[void](Eval 'document.getElementById("exe-toggle")?.click()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.getElementById("exe-status")?.textContent') -eq 'OFF') { break } }
Write-Output ("status (disarmed) => " + (Eval 'document.getElementById("exe-status")?.textContent'))

$ramMB = [math]::Round(((Get-Process GridLock -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 1)
Write-Output ("idle RAM (MB)     => " + $ramMB)

# Console capture
$c = New-Object System.Net.WebSockets.ClientWebSocket; $ct = [System.Threading.CancellationToken]::None
$c.ConnectAsync([Uri]$ws, $ct).Wait()
function Send($o) { $b = [System.Text.Encoding]::UTF8.GetBytes(($o | ConvertTo-Json -Compress -Depth 6)); $c.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait() }
Send @{ id = 1; method = 'Runtime.enable' }; Send @{ id = 2; method = 'Log.enable' }; Send @{ id = 3; method = 'Page.enable' }
Send @{ id = 4; method = 'Page.reload'; params = @{ ignoreCache = $true } }
$deadline = (Get-Date).AddSeconds(6); $errs = @(); $buf = New-Object byte[] 65536
while ((Get-Date) -lt $deadline) {
  $seg = [ArraySegment[byte]]::new($buf); $r = $c.ReceiveAsync($seg, $ct)
  try { if (-not $r.Wait(1500)) { continue } } catch { continue }
  $o = [System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Result.Count) | ConvertFrom-Json
  if ($o.method -eq 'Runtime.exceptionThrown') { $errs += 'EXC: ' + $o.params.exceptionDetails.exception.description }
  elseif ($o.method -eq 'Log.entryAdded' -and $o.params.entry.level -eq 'error') { $errs += 'ERR: ' + $o.params.entry.text }
}
$c.Dispose()
if ($errs.Count -eq 0) { Write-Output 'console           => CLEAN (0 errors)' }
else { Write-Output ("console           => " + $errs.Count + ' errors:'); $errs | Select-Object -Unique -First 10 | ForEach-Object { Write-Output ("   " + $_) } }

Remove-Item $unsignedFile, $signedFile -Force -ErrorAction SilentlyContinue
Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
