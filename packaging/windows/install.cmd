@echo off
rem Double-click to install GridLock from this folder. Windows asks for admin rights.
rem To remove it again: install.cmd -Uninstall
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Pause %*
