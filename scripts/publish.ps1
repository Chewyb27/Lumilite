# Publish a new version of Lumi-Nite: the in-app updater (Settings -> About, the top bar's Update button) picks it up.
#
#   publish.bat                      commit what changed (asks for a message), push to main, follow the build
#   publish.bat -Message "Fix X"     the same, without asking
#   publish.bat -Rebuild             build and publish again from what's already on GitHub (no new commit)
#   publish.bat -Version 0.2.0       also set the version number (Cargo.toml) in the same commit
#   publish.bat -NoWait              push and stop there (the build carries on at GitHub)
#
# GitHub Actions (.github/workflows/release.yml) builds every push to main into an installer and publishes it as
# release build-<n>; this script just gets your work there and tells you when the release is out. It uses the
# GitHub sign-in git already has (Git Credential Manager) to read the build's progress.
# ASCII only on purpose: Windows PowerShell 5.1 misreads UTF-8 punctuation.

param([string]$Message = "", [switch]$Rebuild, [string]$Version = "", [switch]$NoWait)
$already = $false

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location (Split-Path -Parent $PSScriptRoot)

function Fail($text) { Write-Host ""; Write-Host "  $text" -ForegroundColor Red; exit 1 }
# (not "Git": PowerShell names ignore case, so a function with that name would call itself instead of git.exe)
function Invoke-Git {
  $old = $ErrorActionPreference; $ErrorActionPreference = "Continue"   # git writes progress to stderr; that's not a failure
  $out = & git.exe @args 2>&1 | ForEach-Object { "$_" }
  $code = $LASTEXITCODE
  $ErrorActionPreference = $old
  if ($code -ne 0) { Fail "git $($args -join ' ') failed:`n$($out -join "`n")" }
  $out
}

$repo = "Chewyb27/Lumi-Nite"
$remote = (& git remote get-url origin 2>$null)
if ($remote -match "github\.com[:/](.+?)(\.git)?$") { $repo = $Matches[1] }

function Token {
  $env:GIT_TERMINAL_PROMPT = "0"; $env:GCM_INTERACTIVE = "never"
  $answer = "protocol=https`nhost=github.com`n`n" | git credential fill 2>$null
  ($answer | Where-Object { $_ -like "password=*" } | Select-Object -First 1) -replace "^password=", ""
}
function Api($path, $method = "GET", $body = $null) {
  $h = @{ Accept = "application/vnd.github+json"; "X-GitHub-Api-Version" = "2022-11-28"; "User-Agent" = "Lumi-Nite-publish" }
  $t = Token
  if ($t) { $h.Authorization = "Bearer $t" }
  $args2 = @{ Uri = "https://api.github.com/repos/$repo$path"; Headers = $h; Method = $method; UseBasicParsing = $true }
  if ($body) { $args2.Body = ($body | ConvertTo-Json); $args2.ContentType = "application/json" }
  Invoke-RestMethod @args2
}

$branch = (Invoke-Git rev-parse --abbrev-ref HEAD) | Select-Object -First 1
if ($branch -ne "main") { Fail "You're on '$branch'. Updates are built from main: switch to main (or merge into it) first." }

if ($Rebuild) {
  Write-Host "==> Asking GitHub to build main again"
  try { Api "/actions/workflows/release.yml/dispatches" "POST" @{ ref = "main" } | Out-Null }
  catch { Fail "GitHub refused to start the build: $($_.Exception.Message)" }
  Start-Sleep -Seconds 4
} else {
  if ($Version) {
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { Fail "Version must look like 0.2.0" }
    $toml = Get-Content Cargo.toml -Raw
    $toml = [regex]::Replace($toml, '(?m)^version = "[^"]+"', "version = `"$Version`"", 1)
    Set-Content Cargo.toml $toml -NoNewline -Encoding ascii
    Write-Host "==> Version set to $Version"
  }
  $changes = Invoke-Git status --porcelain
  if ($changes) {
    Write-Host "==> Changes to publish:"
    $changes | ForEach-Object { Write-Host "    $_" }
    if (-not $Message) { $Message = Read-Host "  What changed? (one line, used as the commit message)" }
    if (-not $Message.Trim()) { Fail "No message, nothing published." }
    Invoke-Git add -A | Out-Null
    Invoke-Git commit -q -m $Message | Out-Null
  }
  Invoke-Git fetch -q origin main | Out-Null
  $ahead = [int]((Invoke-Git rev-list --count origin/main..HEAD) | Select-Object -First 1)
  $behind = [int]((Invoke-Git rev-list --count HEAD..origin/main) | Select-Object -First 1)
  if ($behind -gt 0) { Fail "GitHub has $behind commit(s) you don't have yet. Run: git pull --rebase   then publish again." }
  if ($ahead -eq 0) {
    # already pushed (by GitHub Desktop, VS Code, git push...): every push to main is built, so follow that build
    Write-Host "==> Your latest commit is already on GitHub: $((Invoke-Git log -1 --format=%s) | Select-Object -First 1)"
    $already = $true
  } else {
    Write-Host "==> Pushing $ahead commit(s) to main"
    Invoke-Git push -q origin main | Out-Null
  }
}

$sha = ((Invoke-Git rev-parse HEAD) | Select-Object -First 1).Trim()
if ($NoWait) { Write-Host "  Pushed. GitHub builds it now (about 10-15 minutes); the app finds it after that."; exit 0 }

Write-Host "==> Following the build at GitHub (Ctrl+C stops watching; the build carries on)"
$run = $null
for ($i = 0; $i -lt 40 -and -not $run; $i++) {
  try { $run = (Api "/actions/workflows/release.yml/runs?branch=main&per_page=10").workflow_runs | Where-Object { $_.head_sha -eq $sha } | Select-Object -First 1 } catch { }
  if (-not $run -and $already -and $i -ge 2) { break }   # pushed a while ago and never built: say so instead of waiting
  if (-not $run) { Start-Sleep -Seconds 6 }
}
if (-not $run -and $already) { Fail "GitHub has no build of this commit. Run publish.bat -Rebuild to build it." }
if (-not $run) { Fail "The build hasn't shown up at GitHub. Look at https://github.com/$repo/actions" }
if ($already -and $run.status -eq "completed" -and $run.conclusion -eq "success") {
  Write-Host ""
  Write-Host "  Already published: release build-$($run.run_number). Nothing new to do." -ForegroundColor Green
  exit 0
}
Write-Host "    build $($run.run_number): $($run.html_url)"
$started = Get-Date
$last = ""
while ($run.status -ne "completed") {
  Start-Sleep -Seconds 20
  try { $run = Api "/actions/runs/$($run.id)" } catch { continue }
  $step = ""
  try {
    $jobs = (Api "/actions/runs/$($run.id)/jobs").jobs
    $step = ($jobs[0].steps | Where-Object { $_.status -eq "in_progress" } | Select-Object -First 1).name
  } catch { }
  $line = "    {0:mm\:ss}  {1}{2}" -f ((Get-Date) - $started), $run.status, $(if ($step) { " - $step" } else { "" })
  if ($line -ne $last) { Write-Host $line; $last = $line }
}
if ($run.conclusion -ne "success") { Fail "The build $($run.conclusion). Details: $($run.html_url)" }
Write-Host ""
Write-Host "  Published: release build-$($run.run_number)." -ForegroundColor Green
Write-Host "  Lumi-Nite shows an Update button within a few hours, or right away from Settings -> About -> Check for updates."
