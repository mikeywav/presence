# Uploads Presence to GitHub and starts a new release (GitHub builds exe + MSI).
# The personal\ folder is never uploaded (.gitignore).
# Run in the project folder:  powershell -ExecutionPolicy Bypass -File .\release.ps1
$ErrorActionPreference = "Continue"
$v = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

# Old personal build script must not be uploaded
Remove-Item build-personal.ps1 -ErrorAction SilentlyContinue

gh auth status *> $null
if ($LASTEXITCODE -ne 0) { gh auth login --web --git-protocol https }
$user = gh api user -q .login

if (-not (Test-Path .git)) {
    git init -b main
    gh repo view "$user/presence" *> $null
    if ($LASTEXITCODE -eq 0) {
        # Repo exists already -> continue its history with the files in this folder
        git remote add origin "https://github.com/$user/presence.git"
        git fetch origin
        git reset --soft origin/main
    } else {
        gh repo create presence --public --source . --remote origin --description "Custom Discord Game Status with music mode - by mikey.wav"
    }
}

git add -A
Write-Host ""
Write-Host "Files to upload:"
git status --short
if (git status --short | Select-String "personal/") {
    Write-Host "ERROR: personal folder would be uploaded - aborting." -ForegroundColor Red
    exit 1
}

git commit -m "Presence v$v"
git push -u origin main
git tag "v$v"
git push origin "v$v"

Write-Host ""
Write-Host "Release v$v started - GitHub builds the MSI in about 5-10 minutes:"
Write-Host ("https://github.com/" + $user + "/presence/releases")
