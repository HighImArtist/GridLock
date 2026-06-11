# CDP verification for the Security Center panel (Phase B).
# Launches the release build with the WebView2 remote-debugging port, drives the
# UI over the DevTools Protocol, runs a live scan_security audit, and prints a
# concise PASS/FAIL summary. ASCII-only probe strings (PS 5.1 mangles non-ASCII).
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
  $c = New-Object System.Net.WebSockets.ClientWebSocket
  $ct = [System.Threading.CancellationToken]::None
  $c.ConnectAsync([Uri]$ws, $ct).Wait()
  $m = @{ id = 1; method = 'Runtime.evaluate'; params = @{ expression = $expr; returnByValue = $true; awaitPromise = $true } } | ConvertTo-Json -Compress -Depth 6
  $b = [System.Text.Encoding]::UTF8.GetBytes($m)
  $c.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait()
  $buf = New-Object byte[] 65536
  $seg = [ArraySegment[byte]]::new($buf)
  $r = $c.ReceiveAsync($seg, $ct); $r.Wait()
  $resp = [System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Result.Count)
  $c.Dispose()
  return ($resp | ConvertFrom-Json).result.result.value
}

Write-Output ("default panel     => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=security]");if(n){n.click();return "clicked"}return "nav missing"})()')
for ($i = 0; $i -lt 10; $i++) {
  Start-Sleep -Milliseconds 400
  $cur = Eval 'document.querySelector("#main-viewport .page-title")?.textContent'
  if ($cur -eq 'Security Center') { break }
}

Write-Output '== SECURITY CENTER =='
Write-Output ("title             => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))

# Live Windows Security card auto-loads on init via get_security_status; poll
# until the real-time badge leaves its placeholder.
for ($i = 0; $i -lt 20; $i++) {
  Start-Sleep -Milliseconds 400
  $rt = Eval 'document.getElementById("ws-realtime")?.textContent'
  if ($rt -and $rt -ne (([char]0x2026).ToString())) { break }
}
Write-Output '-- live Windows Security (get_security_status) --'
Write-Output ("realtime          => " + (Eval 'document.getElementById("ws-realtime")?.textContent'))
Write-Output ("cloud/NIS         => " + (Eval 'document.getElementById("ws-cloud")?.textContent'))
Write-Output ("tamper            => " + (Eval 'document.getElementById("ws-tamper")?.textContent'))
Write-Output ("firewall          => " + (Eval 'document.getElementById("ws-firewall")?.textContent'))
Write-Output ("memory integrity  => " + (Eval 'document.getElementById("ws-memory")?.textContent'))
Write-Output ("uac               => " + (Eval 'document.getElementById("ws-uac")?.textContent'))
Write-Output ("sig age           => " + (Eval 'document.getElementById("ws-sig")?.textContent'))
Write-Output ("last quick scan   => " + (Eval 'document.getElementById("ws-scan")?.textContent'))
Write-Output ("threats           => " + (Eval 'document.getElementById("ws-threats")?.textContent'))
Write-Output ("threat detail     => " + (Eval 'document.getElementById("ws-threats-desc")?.textContent'))
Write-Output ("PLANNED modules   => " + (Eval 'document.querySelectorAll(".badge-neutral").length'))
Write-Output ("scan btn present  => " + (Eval '!!document.getElementById("sec-scan-btn")'))
Write-Output ("VT key input GONE => " + (Eval '!document.getElementById("vt-apikey")'))
Write-Output ("url input present => " + (Eval '!!document.getElementById("url-input")'))

Write-Output '-- Microsoft Defender scan (ETA progress bar) --'
Write-Output ("quick btn present => " + (Eval '!!document.getElementById("def-quick")'))
Write-Output ("full btn present  => " + (Eval '!!document.getElementById("def-full")'))
# Kick a real quick scan; defender_eta is async so the bar + countdown must appear
# and the window must stay responsive (eval keeps returning) while it runs.
[void](Eval 'document.getElementById("def-quick").click()')
for ($i = 0; $i -lt 20; $i++) {
  Start-Sleep -Milliseconds 400
  $vis = Eval '(function(){var p=document.getElementById("def-progress");return p?getComputedStyle(p).display:""})()'
  if ($vis -eq 'block') { break }
}
Start-Sleep -Milliseconds 800  # let the ETA timer tick
Write-Output ("progress visible  => " + (Eval '(function(){var p=document.getElementById("def-progress");return p?getComputedStyle(p).display:"none"})()'))
Write-Output ("def status        => " + (Eval 'document.getElementById("def-status")?.textContent'))
Write-Output ("def ETA           => " + (Eval 'document.getElementById("def-eta")?.textContent'))
Write-Output ("def bar width     => " + (Eval 'document.getElementById("def-bar")?.style.width'))
Write-Output ("quick btn disabled=> " + (Eval 'document.getElementById("def-quick")?.disabled'))
Write-Output ("responsive mid-scan=> " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))

# Trigger the live audit; scan_security runs several PowerShell probes, so poll
# until the score tile populates (max ~12s).
[void](Eval 'document.getElementById("sec-scan-btn").click()')
for ($i = 0; $i -lt 30; $i++) {
  Start-Sleep -Milliseconds 500
  $sc = Eval 'document.getElementById("sec-score")?.textContent'
  if ($sc -match '\d') { break }
}
Write-Output ("score             => " + (Eval 'document.getElementById("sec-score")?.textContent'))
Write-Output ("defender badge    => " + (Eval 'document.getElementById("sec-defender")?.textContent'))
Write-Output ("firewall badge    => " + (Eval 'document.getElementById("sec-firewall")?.textContent'))
Write-Output ("smb1 badge        => " + (Eval 'document.getElementById("sec-smb1")?.textContent'))
Write-Output ("uac badge         => " + (Eval 'document.getElementById("sec-uac")?.textContent'))
Write-Output ("audit rows        => " + (Eval 'document.querySelectorAll("#audit-log-list .audit-row").length'))

# Console error capture (reload, collect exceptions / error-level logs).
$c = New-Object System.Net.WebSockets.ClientWebSocket
$ct = [System.Threading.CancellationToken]::None
$c.ConnectAsync([Uri]$ws, $ct).Wait()
function Send($o) { $b = [System.Text.Encoding]::UTF8.GetBytes(($o | ConvertTo-Json -Compress -Depth 6)); $c.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait() }
Send @{ id = 1; method = 'Runtime.enable' }
Send @{ id = 2; method = 'Log.enable' }
Send @{ id = 3; method = 'Page.enable' }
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
