# SPDX-License-Identifier: GPL-2.0-only
# install-watchdog.ps1 - install (or update) and start the Beringia WSL watchdog scheduled task, and install the WSL
# restart script next to it.
# Run as your normal user: powershell -File scripts/run/install-watchdog.ps1
# Copies the watchdog and scripts/run/wsl-restart.ps1 to Windows-local paths (so that they run while WSL is down:
# %USERPROFILE%\xnu-work\beringia-watchdog.ps1 and beringia-wsl-restart.ps1), replaces any running watchdog and
# registers its task to start at logon. See scripts/run/wsl-watchdog.ps1, scripts/run/wsl-restart.ps1 and
# docs/debugging.md.
# The task runs with no window: it starts conhost.exe --headless, which hosts the console itself. A plain powershell.exe
# gets its console from the default terminal; with Windows Terminal as the default (Windows 11's "let Windows decide")
# that is a visible window that -WindowStyle Hidden cannot hide, and closing it stops the watchdog (2026-12-07: four
# such windows after a logon).
$ErrorActionPreference = 'Stop'
$name = 'BeringiaWSLWatchdog'
$src = Join-Path $PSScriptRoot 'wsl-watchdog.ps1'
if (-not (Test-Path $src)) { throw "watchdog script not found: $src" }
$restartSrc = Join-Path $PSScriptRoot 'wsl-restart.ps1'
if (-not (Test-Path $restartSrc)) { throw "restart script not found: $restartSrc" }

$destDir = Join-Path $env:USERPROFILE 'xnu-work'
New-Item -ItemType Directory -Force -Path (Join-Path $destDir 'run'), (Join-Path $destDir 'logs') | Out-Null
$dest = Join-Path $destDir 'beringia-watchdog.ps1'

# Stop the old instance first: the task is single-instance, so a new start would otherwise be ignored.
if (Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
}
Get-CimInstance Win32_Process -Filter "Name = 'powershell.exe'" |
    Where-Object { $_.CommandLine -like "*$dest*" } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

Copy-Item -Path $src -Destination $dest -Force
# The one way to restart WSL on purpose (it rotates the console log); runq-service and agents run this copy.
$restartDest = Join-Path $destDir 'beringia-wsl-restart.ps1'
Copy-Item -Path $restartSrc -Destination $restartDest -Force

$action = New-ScheduledTaskAction -Execute 'conhost.exe' `
    -Argument "--headless powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest`""
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew

Register-ScheduledTask -TaskName $name -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $name
Write-Host "$name registered and started (script: $dest); WSL restart script: $restartDest"
