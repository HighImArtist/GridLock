# Focused probe: why does clicking #def-quick not start defenderScan?
# Captures live console exceptions across the click instead of post-reload.
$ErrorActionPreference = 'Stop'
$exe = 'C:\Users\User\gridlock\src-tauri\target\release\GridLock.exe'
Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9222'
Start-Process $exe
Start-Sleep -Seconds 9
$t  = (Invoke-RestMethod 'http://localhost:9222/json') | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
$ws = $t.webSocketDebuggerUrl

$c = New-Object System.Net.WebSockets.ClientWebSocket
$ct = [System.Threading.CancellationToken]::None
$c.ConnectAsync([Uri]$ws, $ct).Wait()
$id = 0
function Send($method, $params) {
  $script:id++
  $m = @{ id = $script:id; method = $method; params = $params } | ConvertTo-Json -Compress -Depth 6
  $b = [System.Text.Encoding]::UTF8.GetBytes($m)
  $c.SendAsync([ArraySegment[byte]]::new($b), 'Text', $true, $ct).Wait()
}
function Recv($ms) {
  $buf = New-Object byte[] 131072; $seg = [ArraySegment[byte]]::new($buf)
  $r = $c.ReceiveAsync($seg, $ct)
  if (-not $r.Wait($ms)) { return $null }
  [System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Result.Count)
}
Send 'Runtime.enable' @{}
Send 'Log.enable' @{}

function Eval($expr) {
  Send 'Runtime.evaluate' @{ expression = $expr; returnByValue = $true; awaitPromise = $true }
  $deadline = (Get-Date).AddSeconds(8)
  while ((Get-Date) -lt $deadline) {
    $resp = Recv 1500; if (-not $resp) { continue }
    $o = $resp | ConvertFrom-Json
    if ($o.id -eq $script:id) { return $o.result.result.value }
    if ($o.method -eq 'Runtime.exceptionThrown') { Write-Output ("  !! EXC: " + $o.params.exceptionDetails.exception.description) }
    if ($o.method -eq 'Runtime.consoleAPICalled' -and $o.params.type -eq 'error') { Write-Output ("  !! console.error: " + ($o.params.args.value -join ' ')) }
  }
  return '<timeout>'
}

# Navigate to Security Center
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=security]");if(n)n.click();return 1})()')
Start-Sleep -Seconds 2
Write-Output ("title            => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output ("def-quick exists => " + (Eval '!!document.getElementById("def-quick")'))
# Does the listener fire at all? Probe by clicking and reading the synchronous mutations.
Write-Output ("click result     => " + (Eval '(function(){try{document.getElementById("def-quick").click();return "clicked"}catch(e){return "throw: "+e.message}})()'))
Start-Sleep -Milliseconds 500
Write-Output ("progress display => " + (Eval '(function(){var p=document.getElementById("def-progress");return p?getComputedStyle(p).display:"null"})()'))
Write-Output ("status text      => " + (Eval 'document.getElementById("def-status")?.textContent'))
Write-Output ("btn disabled     => " + (Eval 'document.getElementById("def-quick")?.disabled'))
# Drain any late exceptions
$end = (Get-Date).AddSeconds(2)
while ((Get-Date) -lt $end) {
  $resp = Recv 800; if (-not $resp) { continue }
  $o = $resp | ConvertFrom-Json
  if ($o.method -eq 'Runtime.exceptionThrown') { Write-Output ("  !! EXC: " + $o.params.exceptionDetails.exception.description) }
}
$c.Dispose()
Stop-Process -Name GridLock -Force -ErrorAction SilentlyContinue
