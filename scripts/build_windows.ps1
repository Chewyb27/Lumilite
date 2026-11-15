# Builds Lumi-Nite for Windows:
#   dist\Lumi-Nite\Lumi-Nite.exe          the app folder (portable)
#   dist\Lumi-Nite-Setup-<version>.exe    the one-file installer people download (needs Inno Setup 6)
# Run on Windows with Python 3.11+:  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_windows.ps1
# (or double-click build.bat). ASCII + CRLF on purpose: Windows PowerShell 5.1 misreads UTF-8 punctuation.
#   -SkipTests       build without running the tests (only for a quick local look)
#   -SkipInstaller   stop after the app folder

param([switch]$SkipTests, [switch]$SkipInstaller)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location (Split-Path -Parent $PSScriptRoot)

# The installer tool the app uses to set up voice (private Python, PyTorch, the voice engines) with no Python on the
# user's PC. Pinned, and checked against the checksum published next to it.
$UvVersion = "0.13.7"
$UvZip = "uv-x86_64-pc-windows-msvc.zip"
$UvUrl = "https://github.com/astral-sh/uv/releases/download/$UvVersion/$UvZip"

Write-Host "==> Dependencies (through the same python that runs the tests)"
python -m pip install -r requirements-dev.txt --quiet
if ($LASTEXITCODE -ne 0) { throw "pip failed" }

if (-not $SkipTests) {
    Write-Host "==> Tests first - no build on a red suite"
    python -m pytest tests -q
    if ($LASTEXITCODE -ne 0) { throw "tests failed" }
}

Write-Host "==> uv $UvVersion (bundled as bin\uv.exe)"
$uvExe = "vendor\bin\uv.exe"
$have = ""
if (Test-Path $uvExe) { $have = (& $uvExe --version) -join "" }
if ($have -notlike "uv $UvVersion*") {
    New-Item -ItemType Directory -Force vendor\bin | Out-Null
    $zip = Join-Path $env:TEMP $UvZip
    Invoke-WebRequest -Uri $UvUrl -OutFile $zip -UseBasicParsing
    Invoke-WebRequest -Uri "$UvUrl.sha256" -OutFile "$zip.sha256" -UseBasicParsing
    $want = ((Get-Content "$zip.sha256" -Raw).Trim() -split "\s+")[0]
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash
    if ($got -ne $want.ToUpper()) { throw "uv download does not match its published checksum" }
    $tmp = Join-Path $env:TEMP "uv-unzip"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive $zip -DestinationPath $tmp
    Copy-Item (Get-ChildItem $tmp -Recurse -Filter uv.exe | Select-Object -First 1).FullName $uvExe -Force
}

Write-Host "==> Bundling"
if (Test-Path build) { Remove-Item -Recurse -Force build }
if (Test-Path dist\Lumi-Nite) { Remove-Item -Recurse -Force dist\Lumi-Nite }
$pyiArgs = @(
    "--name", "Lumi-Nite", "--noconfirm", "--onedir", "--windowed",
    "--add-data", "static;static",
    "--add-data", "luminite/chatterbox_server.py;luminite",
    "--add-data", "luminite/voice_design.py;luminite",
    "--add-data", "luminite/model_fetch.py;luminite",
    "--add-binary", "vendor/bin/uv.exe;bin",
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
Write-Host "==> App folder: dist\Lumi-Nite\Lumi-Nite.exe"

if ($SkipInstaller) { exit 0 }

Write-Host "==> Installer"
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
          "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    Write-Host "    Inno Setup 6 is not installed, so no installer was made (the app folder above is complete)."
    Write-Host "    Get it with:  winget install JRSoftware.InnoSetup   then run this again."
    exit 0
}
$version = (python -c "import luminite; print(luminite.__version__)") -join ""
& $iscc "/DAppVersion=$version" /Qp installer\Lumi-Nite.iss
if ($LASTEXITCODE -ne 0) { throw "installer failed" }
Write-Host "==> Done: dist\Lumi-Nite-Setup-$version.exe  (this one file is what people download)"
Write-Host "    Unsigned builds make SmartScreen ask on first run (More info -> Run anyway)."
