# CDP verification for Phase 5: module split regression + WFP kill switch UI +
# ExeInterceptor overhaul (Policy Guard card, URL scanner moved in) + NVIDIA tab.
# Non-destructive: does NOT enforce the policy guard, does NOT write registry
# tweaks; kill switch is armed and immediately disarmed (dynamic WFP session).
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
function Nav($panel, $title) {
  [void](Eval "(function(){var n=document.querySelector('.nav-item[data-panel=$panel]');if(n)n.click();return 1})()")
  for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq $title) { break } }
}

Write-Output '== PHASE 5 VERIFY =='

# 1) Regression: dashboard + metrics still alive after the main.rs module split.
Nav 'dashboard' 'Dashboard'
Start-Sleep -Seconds 3
Write-Output ("dashboard title    => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output ("metrics streaming  => " + (Eval '(function(){var e=document.getElementById("d-cpu");return e?e.textContent:"(tile missing)"})()'))

# 2) Security Center: live module rows (WFP + interceptor), no URL scanner here.
Nav 'security' 'Security Center'
Start-Sleep -Seconds 2
Write-Output ("wfp badge          => " + (Eval 'document.getElementById("gl-wfp")?.textContent'))
Write-Output ("wfp button         => " + (Eval 'document.getElementById("gl-wfp-btn")?.textContent'))
Write-Output ("interceptor badge  => " + (Eval 'document.getElementById("gl-int")?.textContent'))
Write-Output ("url scanner moved  => " + (Eval 'document.getElementById("url-input")===null'))

# 3) Kill switch arm + disarm (WFP dynamic session; needs admin to actually arm).
[void](Eval 'document.getElementById("gl-wfp-btn")?.click()')
Start-Sleep -Seconds 3
Write-Output ("wfp after arm      => " + (Eval 'document.getElementById("gl-wfp")?.textContent'))
$armed = (Eval 'document.getElementById("gl-wfp")?.textContent') -eq 'ARMED'
if ($armed) {
  Write-Output ("wfp desc           => " + (Eval 'document.getElementById("gl-wfp-desc")?.textContent'))
  [void](Eval 'document.getElementById("gl-wfp-btn")?.click()')
  Start-Sleep -Seconds 2
  Write-Output ("wfp after disarm   => " + (Eval 'document.getElementById("gl-wfp")?.textContent'))
} else {
  Write-Output 'wfp arm            => not armed (expected without admin) — check notify text above'
}

# 4) EXE Interceptor overhaul: Policy Guard card + URL scanner present.
Nav 'exe' 'EXE Interceptor'
Start-Sleep -Seconds 2
Write-Output ("pg badge           => " + (Eval 'document.getElementById("pg-status")?.textContent'))
Write-Output ("pg buttons         => " + (Eval '["pg-audit","pg-enforce","pg-disarm"].map(i=>{var b=document.getElementById(i);return b?(b.disabled?"off":"on"):"MISSING"}).join("/")'))
Write-Output ("url scanner here   => " + (Eval 'document.getElementById("url-input")!==null'))
[void](Eval '(function(){var i=document.getElementById("url-input");if(i)i.value="https://example.com";document.getElementById("url-scan-btn")?.click();return 1})()')
Start-Sleep -Seconds 14
Write-Output ("url scan result    => " + (Eval '(document.getElementById("url-result")?.textContent||"").trim().replace(/\s+/g," ").slice(0,120)'))

# 5) NVIDIA tab: subtabs, driver query, GPU list.
Nav 'nvidia' 'NVIDIA Optimizer'
Start-Sleep -Seconds 4
Write-Output ("nv subtitle        => " + (Eval 'document.getElementById("nv-sub")?.textContent'))
Write-Output ("nv tabs            => " + (Eval 'document.querySelectorAll("#nv-tabs [data-tab]").length'))
[void](Eval '(function(){document.querySelector("#nv-tabs [data-tab=driver]")?.click();return 1})()')
Start-Sleep -Milliseconds 600
Write-Output ("nv driver          => " + (Eval 'document.getElementById("nv-driver")?.textContent'))
[void](Eval '(function(){document.querySelector("#nv-tabs [data-tab=selector]")?.click();return 1})()')
Start-Sleep -Milliseconds 600
Write-Output ("nv gpus            => " + (Eval '(document.getElementById("nv-gpus")?.textContent||"").trim().replace(/\s+/g," ").slice(0,80)'))

$ramMB = [math]::Round(((Get-Process GridLock -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum / 1MB), 1)
Write-Output ("idle RAM (MB)      => " + $ramMB)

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
if ($errs.Count -eq 0) { Write-Output 'console            => CLEAN (0 errors)' }
else { Write-Output ("console            => " + $errs.Count + ' errors:'); $errs | Select-Object -Unique -First 10 | ForEach-Object { Write-Output ("   " + $_) } }

Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
