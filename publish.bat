@echo off
rem Publish a new version for the in-app updater: commit, push to main, follow the GitHub build.
rem Options (see scripts\publish.ps1): -Message "..."  -Rebuild  -Version 0.2.0  -NoWait
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\publish.ps1 %*
echo.
pause
