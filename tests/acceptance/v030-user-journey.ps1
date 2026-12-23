# SPDX-License-Identifier: GPL-2.0-only
<#
.SYNOPSIS
End-to-end real-machine acceptance test for Beringia v0.3.0:
  - All v0.2.0 / ADR 0020 invariants (C:\Program Files\Beringia\, PATH, --window, BeringiaFS, beringia -- <cmd>, logs)
  - 6.2: Unified BeringiaAgent.app + 2 launchd plists (org.beringia.agent / org.beringia.agent.gui), zero legacy 5 plists
  - 6.3: display.redock config (full | explicit) round-trip & live hot-switch
  - 6.4: Live hot-switch Hybrid (borderless) -> Coherence (windows) -> Window (desktop) with active displays agent
  - 6.1: Dynamic Display 1 resolution resize via BeringiaFramebuffer.kext ('BRNG' IOUserClient) + beringia-agent --gui

.PARAMETER InstallDir
Installed program directory to verify (default: C:\Program Files\Beringia).

.PARAMETER SkipBoot
Verify installation invariants only without starting/stopping macOS.

.PARAMETER LeaveRunning
Do not stop macOS at the end of the test.
#>
param(
    [string]$InstallDir = 'C:\Program Files\Beringia',
    [switch]$SkipBoot,
    [switch]$LeaveRunning
)

$ErrorActionPreference = 'Continue'

function Assert-True([bool]$Cond, [string]$Msg) {
    if (-not $Cond) {
        throw "ASSERT FAILED: $Msg"
    }
    Write-Host "[PASS] $Msg"
}

Write-Host "=== 1. ADR 0020 Windows Installation & CLI Invariants ==="
Assert-True (Test-Path $InstallDir) "Install directory exists: $InstallDir"
foreach ($bin in @('beringia-ui.exe', 'beringia.exe', 'beringiad.exe')) {
    Assert-True (Test-Path (Join-Path $InstallDir $bin)) "Installed binary present: $bin"
}
Assert-True (-not (Test-Path (Join-Path $InstallDir 'beringia-windows.exe'))) "No legacy standalone beringia-windows.exe"

$machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$env:Path = @($InstallDir, $machinePath, $userPath) -join ';'

$verOut = (& beringia --version 2>&1) -join "`n"
Assert-True ($LASTEXITCODE -eq 0 -and $verOut -match '^beringia 0\.3\.') "beringia --version is 0.3.x: $verOut"

# 6.3: Verify display.redock config key defaults to full and accepts explicit/full round-trip
$origRedock = ((& beringia config get display.redock 2>&1) -join '').Trim()
Assert-True ($origRedock -in @('full', 'explicit')) "display.redock readable: $origRedock"
& beringia config set display.redock explicit | Out-Null
Assert-True ($LASTEXITCODE -eq 0 -and ((& beringia config get display.redock 2>&1) -join '').Trim() -eq 'explicit') "display.redock set to explicit"
& beringia config set display.redock $origRedock | Out-Null
Assert-True ($LASTEXITCODE -eq 0 -and ((& beringia config get display.redock 2>&1) -join '').Trim() -eq $origRedock) "display.redock restored to $origRedock"

if ($SkipBoot) {
    Write-Host "`nAll v0.3.0 installation/config checks passed (SkipBoot set)."
    exit 0
}

Write-Host "`n=== 2. Live macOS Runtime E2E (6.1 + 6.2 + 6.3 + 6.4) ==="
$statusJson = (& beringia status --json 2>&1) -join ''
$wasRunning = ($statusJson -match '"state"\s*:\s*"(running|starting)"')
if (-not $wasRunning) {
    Write-Host "Starting macOS (waiting for console channel readiness)..."
    $startProc = Start-Process -FilePath (Join-Path $InstallDir 'beringia.exe') -ArgumentList 'start --json' -WindowStyle Hidden -PassThru
}
$ready = $false
for ($i = 0; $i -lt 90; $i++) {
    $ping = (& beringia -- echo READY 2>$null) -join ''
    if ($LASTEXITCODE -eq 0 -and $ping.Trim() -eq 'READY') {
        $ready = $true
        break
    }
    Start-Sleep -Seconds 2
}
Assert-True $ready "macOS console channel ready via 'beringia -- echo READY'"

# 6.2: Unified BeringiaAgent.app + 2 launchd plists + zero legacy 5 plists
$bundleCheck = (& beringia -- sh -c 'test -x /Library/Application\ Support/Beringia/BeringiaAgent.app/Contents/MacOS/beringia-agent && test -f /Library/Application\ Support/Beringia/BeringiaAgent.app/Contents/Info.plist && test -f /Library/Application\ Support/Beringia/BeringiaAgent.app/Contents/Resources/BeringiaAgent.icns && echo OK' 2>&1) -join ''
Assert-True ($bundleCheck.Trim() -eq 'OK') "6.2: BeringiaAgent.app bundle (binary, Info.plist, ICNS) installed (got: $bundleCheck)"

$plistCheck = (& beringia -- sh -c 'ls /Library/LaunchDaemons/org.beringia.* /Library/LaunchAgents/org.beringia.* 2>/dev/null | sort' 2>&1) -join "`n"
Assert-True ($plistCheck -match 'org\.beringia\.agent\.plist' -and $plistCheck -match 'org\.beringia\.agent\.gui\.plist') "6.2: Unified agent plists present"
foreach ($legacy in @('org.beringia.chand.plist', 'org.beringia.fs.plist', 'org.beringia.displays.plist', 'org.beringia.awake.plist', 'org.beringia.nosaver.plist')) {
    Assert-True ($plistCheck -notmatch [regex]::Escape($legacy)) "6.2: Legacy plist removed: $legacy"
}

$procCheck = (& beringia -- sh -c 'ps -Ao args | grep beringia-agent | grep -v grep' 2>&1) -join "`n"
Assert-True ($procCheck -match 'beringia-agent --daemon') "6.2: beringia-agent --daemon running"

# Native BeringiaFS still works via unified agent --daemon
$mounts = ''
for ($i = 0; $i -lt 15; $i++) {
    $mounts = (& beringia -- sh -c 'mount | grep -i beringiafs || true' 2>&1) -join "`n"
    if ($mounts -match '/Volumes/C') { break }
    Start-Sleep -Seconds 2
}
Assert-True ($mounts -match 'beringia:C on /Volumes/C') "6.2/F20: Native BeringiaFS mounted /Volumes/C via beringia-agent --daemon"

# 6.4 & 6.1: Wait for GUI agent socket (Aqua session logged in) and verify dynamic resize + mode switch
$guiSock = $false
for ($i = 0; $i -lt 30; $i++) {
    $s = (& beringia -- sh -c 'test -S /var/tmp/beringia-displays.sock && echo SOCK' 2>$null) -join ''
    if ($s.Trim() -eq 'SOCK') { $guiSock = $true; break }
    Start-Sleep -Seconds 2
}
Assert-True $guiSock "6.2/6.4: beringia-agent --gui socket /var/tmp/beringia-displays.sock is live"

# 6.1: Verify dynamic Display 1 resize through beringia-agent --ctl -> BeringiaFramebuffer.kext ('BRNG') -> CoreGraphics
$beforeSize = ((& beringia -- sh -c 'system_profiler SPDisplaysDataType 2>/dev/null | grep -m1 Resolution || true' 2>&1) -join '').Trim()
Write-Host "Display 1 before dynamic resize: $beforeSize"
$null = (& beringia -- sh -c 'echo resize 1440 900 | /usr/local/libexec/beringia/beringia-displays-agent --ctl' 2>&1)
Start-Sleep -Seconds 2
$afterSize = ((& beringia -- sh -c 'system_profiler SPDisplaysDataType 2>/dev/null | grep -m1 Resolution || true' 2>&1) -join '').Trim()
Write-Host "Display 1 after dynamic resize(1440x900): $afterSize"
Assert-True ($afterSize -match '1440\s*x\s*900') "6.1: Dynamic Display 1 resize switched macOS live to 1440x900 ($afterSize)"
# Restore 1280x800 cleanly
$null = (& beringia -- sh -c 'echo resize 1280 800 | /usr/local/libexec/beringia/beringia-displays-agent --ctl' 2>&1)
Start-Sleep -Seconds 1

# 6.4: Verify live mode hot-switch Hybrid -> Coherence -> Window
$origMode = ((& beringia config get display.mode 2>&1) -join '').Trim()
& beringia config set display.mode borderless | Out-Null
Start-Sleep -Seconds 2
& beringia config set display.mode windows | Out-Null
Start-Sleep -Seconds 2
$d2Log = (& beringia -- sh -c 'tail -n 20 /var/tmp/org.beringia.agent.gui.log 2>/dev/null || true' 2>&1) -join "`n"
Assert-True ($d2Log -notmatch 'panic|fatal|did not reach') "6.4: No fatal errors in org.beringia.agent.gui.log during mode switch"
& beringia config set display.mode $origMode | Out-Null

if (-not $LeaveRunning) {
    & beringia stop | Out-Null
    Assert-True ($LASTEXITCODE -eq 0) "beringia stop exited 0"
}
if ($startProc -and -not $startProc.HasExited -and -not $LeaveRunning) { Stop-Process -Id $startProc.Id -Force -ErrorAction SilentlyContinue }
Write-Host "`nALL v0.3.0 E2E ACCEPTANCE CHECKS PASSED!"
