# Builds the ZONOS3-Mini speech server (Zyphra, MIT) that Lumilite runs for its "voice copied from Fish Audio" engine,
# into vendor\zonos3\bin:  zonos3-server.exe (speaks), zonos3-cli.exe (copies a voice once), the ggml DLLs and the
# Microsoft C++ runtime DLLs they need. Zyphra publishes no Windows binaries, so it is built from a pinned commit.
# Called by build_windows.ps1; skipped when vendor\zonos3\bin already holds this exact build (stamp file).
# Needs: git, Visual Studio C++ build tools (cmake comes with them), and the Rust toolchain (text normalisation).
# Portable on purpose: GGML_NATIVE=OFF with AVX2/FMA/F16C, which every x86-64 processor since about 2015 has, so the
# build machine's own processor doesn't leak into it. The app checks for AVX2 before offering this engine.
# ASCII + CRLF on purpose: Windows PowerShell 5.1 misreads UTF-8 punctuation.

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location (Split-Path -Parent $PSScriptRoot)

$Repo = "https://github.com/Zyphra/ZONOS3-Mini"
$Commit = "77a3bafdeb2eb2b99d1c15d2bf3339b6062bfc74"   # 2026-12-07, the one the voices were tested with
$Flags = @("-DGGML_NATIVE=OFF", "-DGGML_AVX=ON", "-DGGML_AVX2=ON", "-DGGML_FMA=ON", "-DGGML_F16C=ON", "-DGGML_BMI2=ON",
           "-DCMAKE_BUILD_TYPE=Release")
$Stamp = "$Commit $($Flags -join ' ')"

$out = "vendor\zonos3\bin"
if ((Test-Path "$out\zonos3-server.exe") -and (Test-Path "$out\stamp.txt") -and ((Get-Content "$out\stamp.txt" -Raw).Trim() -eq $Stamp)) {
    Write-Host "    ZONOS3 is already built ($($Commit.Substring(0, 7)))"
    exit 0
}

# Visual Studio: its cmake when none is on PATH, and the C++ runtime it may redistribute
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath) | Select-Object -First 1
if (-not $vs) { throw "Visual Studio C++ build tools are needed to build ZONOS3 (winget install Microsoft.VisualStudio.2022.BuildTools)" }
$cmake = (Get-Command cmake -ErrorAction SilentlyContinue).Source
if (-not $cmake) { $cmake = "$vs\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe" }
if (-not (Test-Path $cmake)) { throw "cmake was not found (it comes with the Visual Studio C++ build tools)" }

$src = "vendor\zonos3-src"
if (-not (Test-Path "$src\.git")) {
    git clone --filter=blob:none --no-checkout $Repo $src
    if ($LASTEXITCODE -ne 0) { throw "could not clone $Repo" }
}
git -C $src fetch --quiet origin $Commit
git -C $src -c advice.detachedHead=false checkout --quiet --force $Commit
if ($LASTEXITCODE -ne 0) { throw "could not check out ZONOS3 $Commit" }
git -C $src submodule update --init --recursive --quiet
if ($LASTEXITCODE -ne 0) { throw "could not fetch ZONOS3's submodules" }

$build = "$src\servers\ggml\build-lumilite"
& $cmake -S "$src\servers\ggml" -B $build @Flags
if ($LASTEXITCODE -ne 0) { throw "ZONOS3 cmake configure failed" }
& $cmake --build $build --config Release --parallel --target zonos3-server zonos3-cli
if ($LASTEXITCODE -ne 0) { throw "ZONOS3 build failed" }

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$rel = "$build\Release"
foreach ($f in "zonos3-server.exe", "zonos3-cli.exe") { Copy-Item "$rel\$f" $out }
# the ggml DLLs sit in build\bin\Release with the Visual Studio generator; next to the exes otherwise
$dlls = @(Get-ChildItem "$build" -Recurse -Filter "ggml*.dll" | Where-Object { $_.FullName -match '\\Release\\' })
if (-not $dlls) { throw "the ggml DLLs were not built" }
$dlls | Sort-Object Name -Unique | ForEach-Object { Copy-Item $_.FullName $out }

# App-local C++ runtime (Microsoft allows redistributing these files): so it runs without the VC++ redistributable.
$redist = Get-ChildItem "$vs\VC\Redist\MSVC" -Directory | Where-Object { Test-Path "$($_.FullName)\x64" } | Sort-Object Name -Descending | Select-Object -First 1
foreach ($pat in "Microsoft.VC*.CRT\msvcp140.dll", "Microsoft.VC*.CRT\vcruntime140.dll", "Microsoft.VC*.CRT\vcruntime140_1.dll", "Microsoft.VC*.OpenMP\vcomp140.dll") {
    $f = Get-ChildItem "$($redist.FullName)\x64\$pat" | Select-Object -First 1
    if (-not $f) { throw "the C++ runtime file $pat was not found in $($redist.FullName)" }
    Copy-Item $f.FullName $out
}
Copy-Item "$src\LICENSE" "$out\ZONOS3-LICENSE.txt"
Copy-Item "$src\NOTICE" "$out\ZONOS3-NOTICE.txt"
Set-Content "$out\stamp.txt" $Stamp -Encoding ascii
$mb = [math]::Round(((Get-ChildItem $out | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "    ZONOS3 $($Commit.Substring(0, 7)) built into $out ($mb MB)"
