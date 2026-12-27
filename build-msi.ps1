# Builds Presence.exe and the MSI installer locally.
# Run in the project folder:  powershell -ExecutionPolicy Bypass -File .\build-msi.ps1
$ErrorActionPreference = "Stop"

# --- WiX (MSI tool): needs the .NET SDK (the runtime alone is not enough) ---
$tools = Join-Path $env:USERPROFILE ".dotnet\tools"
if ($env:PATH -notlike "*$tools*") { $env:PATH = "$tools;$env:PATH" }
$hasSdk = $false
if (Get-Command dotnet -ErrorAction SilentlyContinue) { $hasSdk = [bool](dotnet --list-sdks 2>$null) }
if (-not $hasSdk) {
    Write-Host ".NET SDK not found -> installing (needed for WiX)..."
    winget install --id Microsoft.DotNet.SDK.8 -e --accept-source-agreements --accept-package-agreements
    Write-Host "Please CLOSE and reopen PowerShell, then run this script again." -ForegroundColor Yellow
    exit
}
$wix = Join-Path $tools "wix.exe"
if (-not (Test-Path $wix)) {
    dotnet tool install --global wix --version 5.0.2
    if (-not (Test-Path $wix)) { Write-Host "WiX install failed (see error above)." -ForegroundColor Red; exit 1 }
}
& $wix extension add -g WixToolset.UI.wixext/5.0.2 | Out-Null


cargo build --release
if ($LASTEXITCODE -ne 0) { exit 1 }

$v = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\presence.exe dist\Presence.exe -Force
& $wix build installer\presence.wxs -arch x64 -ext WixToolset.UI.wixext -d Version=$v -d ExePath=dist\Presence.exe -o "dist\Presence-$v-x64.msi"
if ($LASTEXITCODE -ne 0) { exit 1 }

Write-Host ""
Write-Host "Done: dist\Presence-$v-x64.msi"
