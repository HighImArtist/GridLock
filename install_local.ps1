$src = "C:\Users\User\gridlock\src-tauri\target\release\gridlock.exe"
$dst = "C:\Program Files\GridLock\GridLock.exe"
Get-Process GridLock -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400
Copy-Item $src $dst -Force
$i = Get-Item $dst
("OK size=" + $i.Length + " time=" + $i.LastWriteTime) | Out-File C:\Users\User\gridlock\install_out.txt -Encoding utf8
