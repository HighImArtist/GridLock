# CDP verification for the System Monitor panel (Phase 1 overhaul).
# Checks the specs strip, the four live SVG sparklines (points populate + animate),
# headline metric values, the process tree, console cleanliness, and idle RAM.
# ASCII-only probe strings (PS 5.1 mangles non-ASCII in .ps1).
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
  $buf = New-Object byte[] 65536; $seg = [ArraySegment[byte]]::new($buf)
  $r = $c.ReceiveAsync($seg, $ct); $r.Wait()
  $resp = [System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Result.Count)
  $c.Dispose()
  return ($resp | ConvertFrom-Json).result.result.value
}

Write-Output ("default panel     => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=sysmon]");if(n){n.click();return "clicked"}return "nav missing"})()')
for ($i = 0; $i -lt 10; $i++) {
  Start-Sleep -Milliseconds 400
  if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'System Monitor') { break }
}
Start-Sleep -Seconds 3  # let specs resolve + several metric frames land

Write-Output '== SYSTEM MONITOR (Phase 1) =='
Write-Output ("title             => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output '-- specs strip (get_hardware_info) --'
Write-Output ("cpu name          => " + (Eval 'document.getElementById("sm-cpu-name")?.textContent'))
Write-Output ("gpu name          => " + (Eval 'document.getElementById("sm-gpu-name")?.textContent'))
Write-Output ("ram               => " + (Eval 'document.getElementById("sm-ram-name")?.textContent'))
Write-Output ("os                => " + (Eval 'document.getElementById("sm-os")?.textContent'))
Write-Output ("uptime            => " + (Eval 'document.getElementById("sm-uptime")?.textContent'))
Write-Output '-- live stat values --'
Write-Output ("cpu value         => " + (Eval 'document.getElementById("sm-cpu-v")?.textContent'))
Write-Output ("ram value         => " + (Eval 'document.getElementById("sm-ram-v")?.textContent'))
Write-Output ("gpu value         => " + (Eval 'document.getElementById("sm-gpu-v")?.textContent'))
Write-Output ("gpu temp value    => " + (Eval 'document.getElementById("sm-gtemp-v")?.textContent'))
Write-Output '-- sparklines (SVG) --'
Write-Output ("spark count       => " + (Eval 'document.querySelectorAll(".sm-spark").length'))
Write-Output ("cpu polyline pts  => " + (Eval '(document.getElementById("sm-cpu-l")?.getAttribute("points")||"").split(" ").length'))
# Confirm the rAF loop is animating: sample the points string twice ~600ms apart.
$p1 = Eval 'document.getElementById("sm-cpu-l")?.getAttribute("points")'
Start-Sleep -Milliseconds 600
$p2 = Eval 'document.getElementById("sm-cpu-l")?.getAttribute("points")'
Write-Output ("spark animating   => " + ($(if ($p1 -ne $p2) { "YES (points changing)" } else { "NO (static)" })))
Write-Output '-- process tree --'
Write-Output ("process rows      => " + (Eval 'document.querySelectorAll("#proc-tbody tr").length'))
Write-Output ("groups w/children => " + (Eval 'document.querySelectorAll(".proc-toggle").length'))

# Idle RAM of the running app (working set across all GridLock processes).
$ramMB = [math]::Round(((Get-Process GridLock -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 1)
Write-Output ("idle RAM (MB)     => " + $ramMB)

# Console error capture.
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
