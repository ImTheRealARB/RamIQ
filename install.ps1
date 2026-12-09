# RamIQ Windows Installer (User-scope, no Admin required)
# Copies ramiq.exe to %LOCALAPPDATA%\ramiq\bin and creates a Start Menu shortcut
# so you can launch RamIQ like any normal Windows app.

$ErrorActionPreference = "Stop"

$installDir = Join-Path $env:LOCALAPPDATA "ramiq\bin"
$targetExe  = Join-Path $installDir "ramiq.exe"

# Look for ramiq.exe right next to this script OR in target\release\ramiq.exe
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$candidates = @(
    (Join-Path $scriptDir "ramiq.exe"),
    (Join-Path $scriptDir "target\release\ramiq.exe")
)

$sourceExe = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $sourceExe) {
    Write-Error "Could not find ramiq.exe next to install.ps1 or in target\release\. Build it first with 'cargo build --release' or place ramiq.exe beside this script."
    exit 1
}

# Stop any running RamIQ process cleanly before overwriting the binary.
# If an older elevated (Admin) instance is running, prompt cleanly if standard PowerShell lacks permission.
$running = Get-Process -Name "ramiq" -ErrorAction SilentlyContinue
if ($running) {
    Write-Host "Stopping existing RamIQ process(es) before updating..." -ForegroundColor Cyan
    foreach ($proc in $running) {
        try {
            Stop-Process -Id $proc.Id -Force -ErrorAction Stop
        } catch {
            Write-Warning "Could not stop elevated RamIQ PID $($proc.Id). Right-click its tray icon -> 'Quit RamIQ' (or run install.ps1 as Administrator), then retry."
            exit 1
        }
    }
    Start-Sleep -Milliseconds 400
}

New-Item -ItemType Directory -Force -Path $installDir | Out-Null
Copy-Item -Path $sourceExe -Destination $targetExe -Force

# Create a Start Menu shortcut (`RamIQ`)
$startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$shortcutPath = Join-Path $startMenuDir "RamIQ.lnk"
$wsh = New-Object -ComObject WScript.Shell
$shortcut = $wsh.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $targetExe
$shortcut.WorkingDirectory = $installDir
$shortcut.Description = "RamIQ — Smart Windows RAM Utility & System Tray Optimizer"
$shortcut.Save()

Write-Host ""
Write-Host "Installed RamIQ to: $targetExe" -ForegroundColor Green
Write-Host "Created Start Menu shortcut: $shortcutPath" -ForegroundColor Green
Write-Host "Launching RamIQ..." -ForegroundColor Yellow

Start-Process -FilePath $targetExe
