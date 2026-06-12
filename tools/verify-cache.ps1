# Smoke check for the caching pass: times first vs second open of the panels
# that previously spawned PowerShell/nvidia-smi on every mount.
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
# Click a panel, poll until $readyExpr is truthy, return elapsed ms.
function TimeOpen($panel, $readyExpr) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  [void](Eval "(function(){var n=document.querySelector('.nav-item[data-panel=$panel]');if(n)n.click();return 1})()")
  for ($i=0; $i -lt 80; $i++) { if (Eval $readyExpr) { break }; Start-Sleep -Milliseconds 100 }
  $sw.Stop(); return [math]::Round($sw.Elapsed.TotalMilliseconds)
}

Write-Output '== CACHE SMOKE =='
$nvReady  = '(function(){var s=document.getElementById("nv-sub");return !!s && s.textContent.indexOf("real system write")===-1})()'
$smReady  = '(function(){var s=document.querySelector(".sm-specs");return !!s && /GeForce|GPU/.test(s.textContent)})()'
Write-Output ("sysmon 1st open (ms) => " + (TimeOpen 'sysmon' $smReady))
[void](TimeOpen 'dashboard' '1')
Write-Output ("sysmon 2nd open (ms) => " + (TimeOpen 'sysmon' $smReady))
Write-Output ("nvidia 1st open (ms) => " + (TimeOpen 'nvidia' $nvReady))
[void](TimeOpen 'dashboard' '1')
Write-Output ("nvidia 2nd open (ms) => " + (TimeOpen 'nvidia' $nvReady))
$ramMB = [math]::Round(((Get-Process GridLock -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 1)
Write-Output ("idle RAM (MB)        => " + $ramMB)
Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
