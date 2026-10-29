@echo off
rem One-step build for Lumi-Nite. Bypass applies only to this one powershell process.
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_windows.ps1
if errorlevel 1 (echo BUILD FAILED - see above.) else (echo BUILD OK - dist\Lumi-Nite\Lumi-Nite.exe)
pause
