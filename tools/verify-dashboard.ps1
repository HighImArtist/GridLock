# CDP verification for the Dashboard (Phase 2: real Recent Security Events + honest tiles).
# Confirms the events list is real (not the old fabricated entries), the
# System-at-a-Glance tags reflect live Windows Security, the posture tile is real,
# and that an event raised elsewhere propagates into the dashboard via the bus.
$ErrorActionPreference = 'Stop'
$exe = 'C:\Users\User\gridlock\src-tauri\target\release\GridLock.exe'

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

# Dashboard is the default panel; give applySecurity() a moment to resolve.
Start-Sleep -Seconds 3
Write-Output '== DASHBOARD (Phase 2) =='
Write-Output ("title             => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output '-- System at a Glance (real Windows Security) --'
Write-Output ("defender          => " + (Eval 'document.getElementById("g-defender")?.textContent'))
Write-Output ("firewall          => " + (Eval 'document.getElementById("g-firewall")?.textContent'))
Write-Output ("tamper            => " + (Eval 'document.getElementById("g-tamper")?.textContent'))
Write-Output ("uac               => " + (Eval 'document.getElementById("g-uac")?.textContent'))
Write-Output ("posture tile      => " + (Eval 'document.getElementById("d-sec")?.textContent'))
Write-Output ("posture sub       => " + (Eval 'document.getElementById("d-sec-sub")?.textContent'))
Write-Output '-- Recent Security Events (real, from audit bus) --'
Write-Output ("event rows        => " + (Eval 'document.querySelectorAll("#d-events .sec-item").length'))
Write-Output ("first event       => " + (Eval 'document.querySelector("#d-events .sec-name")?.textContent'))
Write-Output ("has fake strings  => " + (Eval '/UAC Bypass Attempt|DNS Leak Detected|setup\.exe/.test(document.getElementById("d-events")?.textContent||"")'))

# Live propagation: run a Full Security Audit on the Security tab, then return to
# the Dashboard and confirm the new SECURITY SCAN event flows in via the shared bus.
Write-Output '-- live event propagation --'
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=security]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'Security Center') { break } }
[void](Eval 'document.getElementById("sec-scan-btn")?.click()')
for ($i=0; $i -lt 30; $i++) { Start-Sleep -Milliseconds 500; if ((Eval 'document.getElementById("sec-score")?.textContent') -match '\d') { break } }
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=dashboard]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'Dashboard') { break } }
Start-Sleep -Milliseconds 500
Write-Output ("scan event present=> " + (Eval '/SECURITY SCAN/.test(document.getElementById("d-events")?.textContent||"")'))
Write-Output ("event rows now    => " + (Eval 'document.querySelectorAll("#d-events .sec-item").length'))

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

Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
