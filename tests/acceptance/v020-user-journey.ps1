# SPDX-License-Identifier: GPL-2.0-only
<#
.SYNOPSIS
End-to-end real-machine acceptance test for Beringia v0.2.0 (ADR 0020):
  - F19: Standard C:\Program Files\Beringia\ three-binary layout, System PATH, Start Menu shortcut, Uninstall registry
  - F18: Merged beringia-ui.exe --window (no standalone beringia-windows.exe) and Control Panel survival across macOS stop
  - F21: WSL-style `beringia -- <cmd>` guest command execution (stdout, flags after `--`, exit code passthrough)
  - F20: Native BeringiaFS all-drives auto-mount (/Volumes/C, /Volumes/D...) with bidirectional Windows <-> macOS R/W
  - F11: Release log fallback (`beringia logs --last`)

.PARAMETER InstallDir
Installed program directory to verify (default: C:\Program Files\Beringia).

.PARAMETER SkipBoot
Verify F19 installation invariants only without starting/stopping macOS.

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

Write-Host "=== F19: Standard Windows Installation & PATH Invariants (ADR 0020) ==="
Assert-True (Test-Path $InstallDir) "Install directory exists: $InstallDir"
foreach ($bin in @('beringia-ui.exe', 'beringia.exe', 'beringiad.exe')) {
    Assert-True (Test-Path (Join-Path $InstallDir $bin)) "Installed binary present: $bin"
}
Assert-True (-not (Test-Path (Join-Path $InstallDir 'beringia-windows.exe'))) "No legacy standalone beringia-windows.exe in $InstallDir"

$machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$allPaths = @($machinePath, $userPath) -join ';'
$normTarget = $InstallDir.TrimEnd('\')
$inPath = ($allPaths -split ';') | Where-Object { $_.Trim().Trim('"').TrimEnd('\') -ieq $normTarget }
Assert-True ([bool]$inPath) "Install directory registered in PATH: $normTarget"

$env:Path = $allPaths
$resolved = (& where.exe beringia 2>$null | Select-Object -First 1)
Assert-True ($resolved -ieq (Join-Path $InstallDir 'beringia.exe')) "PATH resolves beringia -> $resolved"

$lnkMachine = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Beringia.lnk"
$lnkUser = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Beringia.lnk"
Assert-True ((Test-Path $lnkMachine) -or (Test-Path $lnkUser)) "Start Menu shortcut exists"

$regMachine = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Beringia'
$regUser = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Beringia'
Assert-True ((Test-Path $regMachine) -or (Test-Path $regUser)) "Windows Uninstall registry entry exists"

$verOut = (& beringia --version 2>&1) -join "`n"
Assert-True ($LASTEXITCODE -eq 0 -and $verOut -match '^beringia \d+\.\d+\.\d+') "beringia --version: $verOut"

if ($SkipBoot) {
    Write-Host "`nAll F19 installation E2E checks passed (SkipBoot set)."
    exit 0
}

Write-Host "`n=== F18 / F20 / F21 / F11: Live macOS Runtime E2E ==="
# Ensure Control Panel is running from InstallDir so we can verify it survives macOS stop
$panel = Get-CimInstance Win32_Process -Filter "Name = 'beringia-ui.exe'" |
    Where-Object { $_.CommandLine -notmatch '--window' } |
    Select-Object -First 1
if (-not $panel) {
    Start-Process explorer.exe -ArgumentList (Join-Path $InstallDir 'beringia-ui.exe')
    Start-Sleep -Seconds 2
    $panel = Get-CimInstance Win32_Process -Filter "Name = 'beringia-ui.exe'" |
        Where-Object { $_.CommandLine -notmatch '--window' } |
        Select-Object -First 1
}
Assert-True ([bool]$panel) "Control Panel beringia-ui.exe running (PID $($panel.ProcessId))"
$panelPid = $panel.ProcessId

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
Assert-True $ready "macOS console channel became ready via 'beringia -- echo READY'"


# F18: Process isolation check
$legacy = Get-Process -Name 'beringia-windows' -ErrorAction SilentlyContinue
Assert-True (-not $legacy) "Zero beringia-windows.exe processes while macOS runs"
$winProc = Get-CimInstance Win32_Process -Filter "Name = 'beringia-ui.exe'" |
    Where-Object { $_.CommandLine -match '--window' } |
    Select-Object -First 1
Assert-True ([bool]$winProc) "Display renderer runs as beringia-ui.exe --window (PID $($winProc.ProcessId))"

# F21: WSL-style command execution + flag preservation + exit code passthrough
$swVers = (& beringia -- sw_vers 2>&1) -join "`n"
Assert-True ($LASTEXITCODE -eq 0 -and $swVers -match 'macOS') "beringia -- sw_vers succeeded"

$flagCheck = (& beringia -- ls -d /Volumes 2>&1) -join ''
Assert-True ($LASTEXITCODE -eq 0 -and $flagCheck.Trim() -eq '/Volumes') "beringia -- ls -d /Volumes preserves -d flag"

$null = (& beringia -- false 2>&1)
Assert-True ($LASTEXITCODE -eq 1) "beringia -- false propagates exit code 1"

# F20: Native BeringiaFS all-drives mount + bidirectional R/W
$mounts = ''
for ($i = 0; $i -lt 15; $i++) {
    $mounts = (& beringia -- sh -c "mount | grep -i beringiafs || true" 2>&1) -join "`n"
    if ($mounts -match '/Volumes/C') { break }
    Start-Sleep -Seconds 2
}
Assert-True ($mounts -match 'beringia:C on /Volumes/C') "Native BeringiaFS mounted /Volumes/C"

$testDrive = if (Test-Path 'D:\') { 'D' } else { 'C' }
$testRoot = if ($testDrive -eq 'D') { 'D:\' } else { "$env:TEMP\" }
$macRel = if ($testDrive -eq 'D') { '' } else { ($env:TEMP -replace '^[A-Za-z]:\\', '' -replace '\\', '/') + '/' }
$token = "beringia-e2e-$(Get-Date -Format 'yyyyMMddHHmmss')"
$winFile = Join-Path $testRoot "$token.txt"
$macFile = "/Volumes/$testDrive/${macRel}$token.txt"

try {
    & beringia -- sh -c "printf '%s' '$token-mac' > '$macFile'" | Out-Null
    Assert-True ($LASTEXITCODE -eq 0) "macOS wrote $macFile via BeringiaFS"
    $readWin = Get-Content -Raw -LiteralPath $winFile
    Assert-True ($readWin -eq "$token-mac") "Windows read back exact bytes from $winFile"

    Set-Content -NoNewline -LiteralPath $winFile -Value "$token-win"
    $readMac = (& beringia -- cat "$macFile" 2>&1) -join ''
    Assert-True ($readMac -eq "$token-win") "macOS read back exact bytes written on Windows"
} finally {
    Remove-Item -Force -ErrorAction SilentlyContinue -LiteralPath $winFile
}

# F11: Release logs fallback
$logs = & beringia logs --last 2>&1
Assert-True ($LASTEXITCODE -eq 0 -and $logs.Count -gt 0) "beringia logs --last returned $($logs.Count) lines"

# F18: Clean stop closes ONLY --window and preserves Control Panel
if (-not $LeaveRunning) {
    & beringia stop | Out-Null
    Assert-True ($LASTEXITCODE -eq 0) "beringia stop exited 0"
    Start-Sleep -Seconds 1
    $panelAlive = Get-Process -Id $panelPid -ErrorAction SilentlyContinue
    Assert-True ([bool]$panelAlive) "Control Panel PID $panelPid survived macOS stop"
    $leftoverWin = Get-CimInstance Win32_Process -Filter "Name = 'beringia-ui.exe'" |
        Where-Object { $_.CommandLine -match '--window' }
    Assert-True (-not $leftoverWin) "No leftover beringia-ui.exe --window processes after stop"
}

if ($startProc -and -not $startProc.HasExited -and -not $LeaveRunning) { Stop-Process -Id $startProc.Id -Force -ErrorAction SilentlyContinue }
Write-Host "`nALL v0.2.0 E2E ACCEPTANCE CHECKS PASSED!"
