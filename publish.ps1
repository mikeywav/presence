# Publishes Presence on GitHub and starts the first release.
# Run inside the project folder:  powershell -ExecutionPolicy Bypass -File .\publish.ps1
$ErrorActionPreference = "Continue"
$repo    = "presence"
$version = "v1.2.0"

if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    Write-Host "Git not found -> installing..."
    winget install --id Git.Git -e --silent
    Write-Host "Please reopen PowerShell and run this script again."
    exit
}
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    Write-Host "GitHub CLI not found -> installing..."
    winget install --id GitHub.cli -e --silent
    Write-Host "Please reopen PowerShell and run this script again."
    exit
}

gh auth status *> $null
if ($LASTEXITCODE -ne 0) { gh auth login --web --git-protocol https }

if (-not (Test-Path .git)) { git init -b main }
git add -A
git commit -m "Presence $version"
gh repo create $repo --public --source . --remote origin --push --description "Custom Discord Game Status with music mode - by mikey.wav"
git tag $version
git push origin $version

$user = gh api user -q .login
Write-Host ""
Write-Host "Done! GitHub is now building Presence.exe (about 5 minutes)."
Write-Host ("Release: https://github.com/" + $user + "/" + $repo + "/releases")
