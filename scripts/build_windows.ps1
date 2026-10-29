# Builds a portable Windows bundle of Lumi-Nite: dist\Lumi-Nite\Lumi-Nite.exe
# Run on Windows with Python 3.11+:  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_windows.ps1
# (or double-click build.bat). ASCII + CRLF on purpose: Windows PowerShell 5.1 misreads UTF-8 punctuation.

$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)

Write-Host "==> Dependencies (through the same python that runs the tests)"
python -m pip install -r requirements-dev.txt --quiet
if ($LASTEXITCODE -ne 0) { throw "pip failed" }

Write-Host "==> Tests first - no build on a red suite"
python -m pytest tests -q
if ($LASTEXITCODE -ne 0) { throw "tests failed" }

Write-Host "==> Bundling"
if (Test-Path build) { Remove-Item -Recurse -Force build }
if (Test-Path dist\Lumi-Nite) { Remove-Item -Recurse -Force dist\Lumi-Nite }
$pyiArgs = @(
    "--name", "Lumi-Nite", "--noconfirm", "--onedir", "--windowed",
    "--add-data", "static;static",
    "--add-data", "luminite/chatterbox_server.py;luminite",
    "--add-data", "luminite/voice_design.py;luminite",
    "--add-data", "LICENSE;.",
    "--add-data", "THIRD_PARTY.md;.",
    "--hidden-import", "uvicorn.logging",
    "--hidden-import", "uvicorn.loops.auto",
    "--hidden-import", "uvicorn.protocols.http.auto",
    "--hidden-import", "uvicorn.protocols.websockets.auto",
    "--hidden-import", "uvicorn.lifespan.on",
    "--hidden-import", "websockets.sync.client",
    "--collect-submodules", "keyring.backends",
    "--exclude-module", "numpy",
    "--exclude-module", "tkinter",
    "luminite/main.py"
)
python -m PyInstaller @pyiArgs
if ($LASTEXITCODE -ne 0) { throw "pyinstaller failed" }

Write-Host "==> Done: dist\Lumi-Nite\Lumi-Nite.exe  (zip the folder to share it)"
Write-Host "    Unsigned builds make SmartScreen ask on first run."
