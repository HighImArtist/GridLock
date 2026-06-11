# CDP verification for Phase 4: API Vault (Anthropic BYO key -> Windows
# Credential Manager via Rust keyring) + blind ai_chat proxy. Confirms: panel
# mounts, key save shows STORED + masked hint and lands in Credential Manager
# (never in localStorage), chat with a fake key surfaces the honest 401 path,
# delete clears both UI and Credential Manager, console clean.
$ErrorActionPreference = 'Stop'
$exe = 'C:\Users\User\gridlock\src-tauri\target\release\GridLock.exe'
$fakeKey = 'sk-ant-api03-CDPVERIFY-not-a-real-key-0000000000000000-test9999'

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

Write-Output '== API VAULT / CLAUDE AI (Phase 4) =='
[void](Eval '(function(){var n=document.querySelector(".nav-item[data-panel=ai]");if(n)n.click();return 1})()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.querySelector("#main-viewport .page-title")?.textContent') -eq 'Claude AI') { break } }
Write-Output ("title             => " + (Eval 'document.querySelector("#main-viewport .page-title")?.textContent'))
Write-Output ("badge (initial)   => " + (Eval 'document.getElementById("ai-vault-badge")?.textContent'))

# Save a (syntactically valid, fake) key.
[void](Eval ('(function(){var i=document.getElementById("ai-key-input");i.value="' + $fakeKey + '";document.getElementById("ai-key-save").click();return 1})()'))
for ($i=0; $i -lt 12; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.getElementById("ai-vault-badge")?.textContent') -match 'STORED') { break } }
Write-Output ("badge (stored)    => " + (Eval 'document.getElementById("ai-vault-badge")?.textContent'))
Write-Output ("input cleared     => " + (Eval 'document.getElementById("ai-key-input")?.value === ""'))
Write-Output ("not in localStorage => " + (Eval 'Object.keys(localStorage).every(k=>!/apikey|sk-ant/i.test(k+localStorage[k]))'))

# Confirm the key actually landed in the Windows Credential Manager.
$cm = cmdkey /list | Select-String 'GridLock'
Write-Output ("in CredentialMgr  => " + ([bool]$cm))

# Chat with the fake key: must surface the honest bad-key error, not hang.
[void](Eval '(function(){var i=document.getElementById("ai-input");i.value="ping";document.getElementById("ai-send").click();return 1})()')
$deadline = (Get-Date).AddSeconds(40)
while ((Get-Date) -lt $deadline) {
  Start-Sleep -Seconds 2
  $log = Eval 'document.getElementById("ai-chat-log")?.textContent||""'
  if ($log -match 'rejected the key|API error|Network error') { break }
}
Write-Output ("bad-key handled   => " + (Eval '/rejected the key|API error|Network error/.test(document.getElementById("ai-chat-log")?.textContent||"")'))
Write-Output ("chat last row     => " + (Eval '(function(){var d=document.getElementById("ai-chat-log");return d?d.lastElementChild.textContent.trim().slice(0,90):"(none)"})()'))

# Delete the key: badge back to NO KEY and Credential Manager entry gone.
[void](Eval 'document.getElementById("ai-key-del")?.click()')
for ($i=0; $i -lt 10; $i++) { Start-Sleep -Milliseconds 400; if ((Eval 'document.getElementById("ai-vault-badge")?.textContent') -eq 'NO KEY') { break } }
Write-Output ("badge (deleted)   => " + (Eval 'document.getElementById("ai-vault-badge")?.textContent'))
$cm2 = cmdkey /list | Select-String 'GridLock'
Write-Output ("CredMgr cleared   => " + (-not [bool]$cm2))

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
