# Puts Lumi's own build of Strata's engine in vendor\strata-lumi, for the personal edition's installer (docs/editions.md).
# scripts\strata_lumi.json says which build: its checksum, the Strata version it was made from and the cards it is for.
#   (no arguments)    use the one that's there, or download it from this repository's release named in the json
#   -From <exe>       take a strata.exe built on this PC, and write its checksum to the json (publish it next, as that release)
# When it can't be had, nothing is put there and the edition uses Strata's released engine. ASCII + CRLF on purpose.
param([string]$From = "")
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location (Split-Path -Parent $PSScriptRoot)
$json = "scripts\strata_lumi.json"
$pin = Get-Content $json -Raw | ConvertFrom-Json
$dir = "vendor\strata-lumi"
$exe = "$dir\strata.exe"
function Get-Sha($f) { (Get-FileHash $f -Algorithm SHA256).Hash.ToLower() }
New-Item -ItemType Directory -Force $dir | Out-Null
if ($From) {
    Copy-Item $From $exe -Force
    $pin.sha256 = Get-Sha $exe
    $pin.bytes = (Get-Item $exe).Length
    [IO.File]::WriteAllText((Resolve-Path $json), (($pin | ConvertTo-Json) + "`n"))
}
if (-not ((Test-Path $exe) -and ((Get-Sha $exe) -eq $pin.sha256))) {
    $url = "https://github.com/Chewyb27/Lumilite/releases/download/$($pin.release)/strata.exe"
    try { Invoke-WebRequest -Uri $url -OutFile $exe -UseBasicParsing } catch { Write-Host "    Lumi's build of Strata isn't published ($url): using Strata's own" }
}
if ((Test-Path $exe) -and ((Get-Sha $exe) -eq $pin.sha256)) {
    Copy-Item $json "$dir\build.json" -Force
    Copy-Item scripts\strata_LICENSE.txt "$dir\LICENSE.txt" -Force
    Write-Host "    Lumi's build of Strata $($pin.version) ($([math]::Round($pin.bytes / 1MB)) MB)"
} else {
    if (Test-Path $exe) { Write-Host "    the strata.exe there isn't the pinned one: left out" }
    Remove-Item "$dir\build.json", $exe -ErrorAction SilentlyContinue
}
exit 0
