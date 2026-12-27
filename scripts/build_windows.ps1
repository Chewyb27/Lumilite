# Builds Lumilite for Windows:
#   dist\Lumilite\Lumilite.exe          the app folder (portable)
#   dist\Lumilite-Setup-<version>.exe    the one-file installer people download (needs Inno Setup 6)
# Needs the Rust toolchain (rustup, MSVC build tools) and git; the ZONOS3 voice server is built from source the first
# time (scripts/build_zonos3.ps1, about 10 minutes) and reused after that. Run:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_windows.ps1      (or double-click build.bat)
# ASCII + CRLF on purpose: Windows PowerShell 5.1 misreads UTF-8 punctuation.
#   -Lumi            the personal edition (docs/editions.md): dist\Lumilite-Lumi-Setup-<version>.exe
#                    without it the public edition is built, and checked to have nothing of the personal one in it
#   -SkipTests       build without running the tests (only for a quick local look)
#   -SkipInstaller   stop after the app folder

param([switch]$Lumi, [switch]$SkipTests, [switch]$SkipInstaller)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location (Split-Path -Parent $PSScriptRoot)
$cargo = "cargo"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe" }

# The installer tool the app uses to set up voice (private Python, PyTorch, the voice engines) with no Python on the
# user's PC. Pinned, and checked against the checksum published next to it.
$UvVersion = "0.13.7"
$UvZip = "uv-x86_64-pc-windows-msvc.zip"
$UvUrl = "https://github.com/astral-sh/uv/releases/download/$UvVersion/$UvZip"

$features = @()
if ($Lumi) { $features = @("--features", "lumi") }
Write-Host "==> Edition: $(if ($Lumi) { 'personal (Lumi)' } else { 'public' })"

if (-not $SkipTests) {
    Write-Host "==> Tests first - no build on a red suite"
    $env:LUMINITE_FAKE_KEYRING = "1"
    & $cargo test --quiet @features
    if ($LASTEXITCODE -ne 0) { throw "tests failed" }
}

Write-Host "==> Third-party licence texts are current (THIRD_PARTY_LICENSES.txt ships with the app)"
$py = Get-Command python -ErrorAction SilentlyContinue
if ($py) {
    & $py.Source scripts/third_party_licenses.py --check
    if ($LASTEXITCODE -ne 0) { throw "THIRD_PARTY_LICENSES.txt is out of date: run python scripts/third_party_licenses.py" }
} else {
    Write-Host "    (no Python here, so not checked; the GitHub build checks it)"
}

# the exe keeps source paths for crash messages: show the home folder as ~ so no Windows user name is in it
$env:RUSTFLAGS = "--remap-path-prefix=$($env:USERPROFILE)=~ --remap-path-prefix=$((Get-Location).Path)=."
Write-Host "==> Building (release)"
& $cargo build --release @features
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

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

Write-Host "==> ZONOS3 voice server (bundled as bin\zonos3)"
& powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_zonos3.ps1
if ($LASTEXITCODE -ne 0) { throw "the ZONOS3 build failed" }

Write-Host "==> App folder"
$app = "dist\Lumilite"
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force "$app\bin" | Out-Null
Copy-Item "target\release\lumilite.exe" "$app\Lumilite.exe"
Copy-Item -Recurse static "$app\static"
Copy-Item -Recurse engines "$app\engines"
New-Item -ItemType Directory -Force "$app\assets\voices" | Out-Null
Copy-Item assets\voices\*.wav "$app\assets\voices"
New-Item -ItemType Directory -Force "$app\assets\avatars" | Out-Null
Copy-Item assets\avatars\*.vrm "$app\assets\avatars"
Copy-Item $uvExe "$app\bin\uv.exe"
New-Item -ItemType Directory -Force "$app\bin\zonos3" | Out-Null
Copy-Item vendor\zonos3\bin\* "$app\bin\zonos3" -Exclude stamp.txt
Copy-Item LICENSE, THIRD_PARTY.md, THIRD_PARTY_LICENSES.txt $app
if ($Lumi) {
    # her own build of Strata's engine, if it has been published (or made on this PC): without it Strata's own is used
    & powershell -NoProfile -ExecutionPolicy Bypass -File scripts\strata_lumi.ps1
    if (Test-Path vendor\strata-lumi\build.json) { Copy-Item -Recurse vendor\strata-lumi "$app\bin\strata-lumi" }
    Get-Content THIRD_PARTY.lumi.md -Encoding UTF8 | Add-Content "$app\THIRD_PARTY.md" -Encoding UTF8
} else {
    Remove-Item "$app\static\lumi_link.js"
    # nothing of the personal edition may be in the public one: its switch, its server's header, its model
    $exe = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes((Resolve-Path "$app\Lumilite.exe")))
    foreach ($mark in "LUMINITE_LUMI_LINK", "X-Lumi-Passcode", "lumi-link", "strata-lumi", "Uncensored") {
        if ($exe.Contains($mark)) { throw "the public edition has '$mark' in it" }
    }
}
Get-ChildItem -Recurse "$app\engines" -Filter "__pycache__" | Remove-Item -Recurse -Force
$mb = [math]::Round(((Get-ChildItem -Recurse $app | Measure-Object Length -Sum).Sum / 1MB), 1)
$exeMb = [math]::Round((Get-Item "$app\Lumilite.exe").Length / 1MB, 1)
Write-Host "    $app\Lumilite.exe ($exeMb MB; folder $mb MB, of which uv is most)"

if ($SkipInstaller) { exit 0 }

Write-Host "==> Installer"
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
          "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    Write-Host "    Inno Setup 6 is not installed, so no installer was made (the app folder above is complete)."
    Write-Host "    Get it with:  winget install JRSoftware.InnoSetup   then run this again."
    exit 0
}
$version = ((Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value)
# a CI build carries its build number (LUMINITE_BUILD): 0.1.0.42, so each published installer is newer than the last
if ($env:LUMINITE_BUILD) { $version = "$version.$($env:LUMINITE_BUILD)" }
$out = if ($Lumi) { "Lumilite-Lumi-Setup" } else { "Lumilite-Setup" }
& $iscc "/DAppVersion=$version" "/DOutName=$out" /Qp installer\Lumilite.iss
if ($LASTEXITCODE -ne 0) { throw "installer failed" }
Write-Host "==> Done: dist\$out-$version.exe  (this one file is what people download)"
Write-Host "    Unsigned builds make SmartScreen ask on first run (More info -> Run anyway)."
