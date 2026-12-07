# SPDX-License-Identifier: GPL-2.0-only
# wsl-restart.ps1 - the one way to restart WSL on purpose; it rotates the VM's console log (Windows PowerShell 5.1+).
#
# Why: .wslconfig's wsl2.debugConsoleLogFile names one file. WSL opens it at every VM start with OPEN_ALWAYS and
# FILE_APPEND_DATA and never truncates it, so it grows across boots (2026-11-26 to 2026-12-07: 120 Linux boots,
# 2.9 GB). While the VM runs WSL holds it without FILE_SHARE_DELETE: it can be renamed only while the VM is down, so it
# is rotated here, between the shutdown and the start (microsoft/WSL src/windows/service/exe/WslCoreVm.cpp,
# WslCoreVm::Initialize; checked on this machine: a DELETE open of the live log is a sharing violation).
#
# In order:
#   1. wsl --shutdown; --shutdown --force if that does not return within ShutdownTimeoutSeconds (-Force: at once, for a
#      wedged VM, where plain --shutdown can block forever);
#   2. waits for the VM's process (vmmemWSL) to exit, up to VmExitTimeoutSeconds (still there: exit 1, no start);
#   3. waits up to WatchdogTimeoutSeconds for the watchdog to disarm the runs that were armed (scripts/run/wsl-watchdog.ps1
#      copies a run's part of the log when its VM goes; the log must still be there for that);
#   4. renames the log, if it is there and not empty, to wsl-console-<yyyyMMdd-HHmmss>.log in its directory. If it
#      cannot (in use, or a run is still armed) it does not rotate, warns, and goes on: the restart must not fail for it;
#   5. keeps only the newest rotated log next to the log: the older ones are copied to ArchiveDir
#      (E:\beringia-archive\console-logs), checked by size and SHA-256, and only then deleted. When ArchiveDir's parent
#      is missing (E: not plugged in) or a copy differs, they stay where they are, with a warning;
#   6. starts the VM: wsl -d <Distro> -- true (fails: exit 2);
#   7. checks that WSL made a new log (or, without a rotation, that the old one grew): exit 3 if not, with the state.
# Every step is logged to LogFile (default <StateDir>\wsl-restart.log) and the console.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\<you>\xnu-work\beringia-wsl-restart.ps1 [-Reason TEXT]
# scripts/run/install-watchdog.ps1 installs it there (a Windows-local copy: it must run while WSL is down). Dot-sourced,
# it only defines its functions (tests/run/wsl-restart.ps1).

param(
    [string]$Distro = 'Ubuntu-24.04',
    [string]$ConsoleLog = "$env:USERPROFILE\xnu-work\logs\wsl-console.log",
    [string]$ArchiveDir = 'E:\beringia-archive\console-logs',
    [string]$StateDir = "$env:USERPROFILE\xnu-work",
    [string]$LogFile = '',
    [string]$Wsl = 'wsl.exe',
    [string]$VmProcess = 'vmmemWSL',
    [string]$Reason = '',
    [switch]$Force,
    [int]$ShutdownTimeoutSeconds = 90,
    [int]$VmExitTimeoutSeconds = 60,
    [int]$WatchdogTimeoutSeconds = 60,
    [int]$StartTimeoutSeconds = 180,
    [int]$NewLogTimeoutSeconds = 60,
    [int]$RenameRetries = 10
)

$ErrorActionPreference = 'Continue'
if (-not $LogFile) { $LogFile = Join-Path $StateDir 'wsl-restart.log' }

function Log([string]$msg) {
    $line = '{0}  {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $msg
    try { Add-Content -LiteralPath $LogFile -Value $line -ErrorAction Stop } catch {}
    Write-Host $line
}

# Runs wsl.exe with a hard timeout. Returns @{ TimedOut; ExitCode; Out }.
function Invoke-Wsl([string]$Arguments, [int]$TimeoutSec) {
    $r = @{ TimedOut = $false; ExitCode = -1; Out = '' }
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $Wsl
        $psi.Arguments = $Arguments
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.EnvironmentVariables['WSL_UTF8'] = '1'
        $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
        $p = [System.Diagnostics.Process]::Start($psi)
        $out = $p.StandardOutput.ReadToEndAsync()
        $err = $p.StandardError.ReadToEndAsync()
        if (-not $p.WaitForExit($TimeoutSec * 1000)) {
            try { $p.Kill() } catch {}
            $r.TimedOut = $true
            return $r
        }
        $r.ExitCode = $p.ExitCode
        $r.Out = ($out.Result + $err.Result).Trim()
    } catch {
        $r.Out = $_.Exception.Message
    }
    return $r
}

# The WSL VM's process ids ('' when it is down).
function Get-VmIds {
    return (@(Get-Process -Name $VmProcess -ErrorAction SilentlyContinue) | ForEach-Object { $_.Id } | Sort-Object) -join ','
}

# The watchdog's markers of armed runs (run\armed, runN\armed).
function Get-ArmFiles {
    return @(Get-ChildItem -Path (Join-Path $StateDir 'run*\armed') -ErrorAction SilentlyContinue |
             ForEach-Object { $_.FullName })
}

function Get-Length([string]$Path) {
    if (Test-Path -LiteralPath $Path -PathType Leaf) { return [int64](Get-Item -LiteralPath $Path).Length }
    return [int64]-1
}

function Get-Sha256([string]$Path) {
    $f = [System.IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
    try {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try { return ([BitConverter]::ToString($sha.ComputeHash($f)) -replace '-', '') } finally { $sha.Dispose() }
    } finally { $f.Close() }
}

# Copies a file (apart, so that tests/run/wsl-restart.ps1 can make a copy differ).
function Copy-File([string]$From, [string]$To) { [System.IO.File]::Copy($From, $To, $false) }

# Renames the log to wsl-console-<time>.log; the new name, or '' (with a warning) if it cannot.
function Move-ConsoleLog {
    $len = Get-Length $ConsoleLog
    if ($len -le 0) {
        Log "no rotation: $ConsoleLog $(if ($len -lt 0) { 'does not exist' } else { 'is empty' })"
        return ''
    }
    $armed = Get-ArmFiles
    if ($armed) {
        Log ("warning: not rotating $ConsoleLog this time: runs are still armed ($($armed -join ', ')), and the " +
             "watchdog copies their part from it")
        return ''
    }
    $dir = Split-Path -Parent $ConsoleLog
    $base = [System.IO.Path]::GetFileNameWithoutExtension($ConsoleLog)
    $ext = [System.IO.Path]::GetExtension($ConsoleLog)
    $name = '{0}-{1}{2}' -f $base, (Get-Date -Format 'yyyyMMdd-HHmmss'), $ext
    $dest = Join-Path $dir $name
    $err = ''
    for ($i = 0; $i -lt [Math]::Max(1, $RenameRetries); $i++) {
        if ($i) { Start-Sleep -Seconds 1 }
        try {
            if (Test-Path -LiteralPath $dest) { throw "$dest exists already" }
            [System.IO.File]::Move($ConsoleLog, $dest)
            Log "renamed $ConsoleLog ($len bytes) to $name"
            return $name
        } catch {
            $err = $_.Exception.Message
        }
    }
    Log "warning: could not rename $ConsoleLog to $name ($err); not rotating it this time, the restart goes on"
    return ''
}

# Keeps only the newest rotated log next to the log; the older ones go to ArchiveDir, verified before the source goes.
function Move-OlderLogs {
    $dir = Split-Path -Parent $ConsoleLog
    $base = [System.IO.Path]::GetFileNameWithoutExtension($ConsoleLog)
    $ext = [System.IO.Path]::GetExtension($ConsoleLog)
    $pat = '^' + [regex]::Escape($base) + '-\d{8}-\d{6}' + [regex]::Escape($ext) + '$'
    $rotated = @(Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue |
                 Where-Object { $_.Name -match $pat } | Sort-Object Name)
    if ($rotated.Count -le 1) { return }
    $older = $rotated[0..($rotated.Count - 2)]
    $root = Split-Path -Parent $ArchiveDir
    if (-not (Test-Path -LiteralPath $root -PathType Container)) {
        Log ("warning: the archive's parent $root does not exist (is E: plugged in?): keeping " +
             "$(($older | ForEach-Object { $_.Name }) -join ', ') in $dir")
        return
    }
    try { New-Item -ItemType Directory -Force -Path $ArchiveDir -ErrorAction Stop | Out-Null }
    catch { Log "warning: cannot make ${ArchiveDir}: $($_.Exception.Message); keeping the older logs in $dir"; return }
    foreach ($f in $older) {
        $dst = Join-Path $ArchiveDir $f.Name
        $part = "$dst.partial"
        try {
            $len = $f.Length
            $h = Get-Sha256 $f.FullName
            if (Test-Path -LiteralPath $dst) {
                if ((Get-Length $dst) -ne $len -or (Get-Sha256 $dst) -ne $h) {
                    Log "warning: $dst exists and differs from $($f.FullName); keeping both"
                    continue
                }
            } else {
                if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force -ErrorAction Stop }
                Copy-File $f.FullName $part
                if ((Get-Length $part) -ne $len -or (Get-Sha256 $part) -ne $h) {
                    Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
                    Log "warning: the copy of $($f.Name) in $ArchiveDir differs from it (size or SHA-256); keeping it in $dir"
                    continue
                }
                [System.IO.File]::Move($part, $dst)
            }
            Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop
            Log "archived $($f.Name) ($len bytes, SHA-256 $h) to $ArchiveDir"
        } catch {
            if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue }
            Log "warning: archiving $($f.Name) failed ($($_.Exception.Message)); it stays in $dir"
        }
    }
}

# The restart. Returns the exit status: 0 done (warnings logged), 1 the VM did not go down, 2 it did not start,
# 3 no new console log.
function Invoke-Restart {
    $mutex = New-Object System.Threading.Mutex($false, 'Local\BeringiaWslRestart')
    if (-not $mutex.WaitOne(0)) {
        Log 'another wsl-restart.ps1 runs: waiting for it'
        $null = $mutex.WaitOne()
    }
    try {
        Log ("restart of WSL$(if ($Reason) { " ($Reason)" }): VM $(if ($v = Get-VmIds) { "process $v" } else { 'down' }), " +
             "console log $ConsoleLog ($(Get-Length $ConsoleLog) bytes)")
        # 1. shutdown
        if ($Force) {
            $sd = Invoke-Wsl '--shutdown --force' 120
        } else {
            $sd = Invoke-Wsl '--shutdown' $ShutdownTimeoutSeconds
        }
        if ($sd.TimedOut -and -not $Force) {
            Log "wsl --shutdown did not return within ${ShutdownTimeoutSeconds}s: wsl --shutdown --force"
            $sd = Invoke-Wsl '--shutdown --force' 120
        }
        Log ('wsl --shutdown: ' + $(if ($sd.TimedOut) { 'timed out' } else { "exit $($sd.ExitCode)" }))
        # 2. the VM's process
        $deadline = (Get-Date).AddSeconds($VmExitTimeoutSeconds)
        while ((Get-VmIds) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
        if ($v = Get-VmIds) {
            Log "error: the VM's process ($VmProcess $v) is still there ${VmExitTimeoutSeconds}s after the shutdown; not rotating, not starting"
            return 1
        }
        # 3. the watchdog's copies of armed runs
        $deadline = (Get-Date).AddSeconds($WatchdogTimeoutSeconds)
        while ((Get-ArmFiles) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
        # 4., 5. rotation
        $rotated = Move-ConsoleLog
        Move-OlderLogs
        $before = if ($rotated) { [int64]0 } else { [Math]::Max([int64]0, (Get-Length $ConsoleLog)) }
        # 6. start
        $st = Invoke-Wsl "-d $Distro -- true" $StartTimeoutSeconds
        if ($st.TimedOut -or $st.ExitCode -ne 0) {
            Log ("error: starting WSL (wsl -d $Distro -- true) " +
                 $(if ($st.TimedOut) { "timed out after ${StartTimeoutSeconds}s" } else { "exited $($st.ExitCode): $($st.Out)" }) +
                 "; console log $ConsoleLog ($(Get-Length $ConsoleLog) bytes)$(if ($rotated) { ", the old one is $rotated" })")
            return 2
        }
        Log "WSL started (VM process $(Get-VmIds))"
        # 7. the new log
        $deadline = (Get-Date).AddSeconds($NewLogTimeoutSeconds)
        $len = Get-Length $ConsoleLog
        while ($len -le $before -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500; $len = Get-Length $ConsoleLog }
        if ($len -le $before) {
            $what = if ($len -lt 0) { 'it does not exist' } else { "it has $len bytes" }
            Log ("error: WSL did not create $ConsoleLog or did not write to it within ${NewLogTimeoutSeconds}s after " +
                 "the start ($what; $(if ($rotated) { "the old log is $rotated" } else { 'it was not rotated' }); VM " +
                 "process '$(Get-VmIds)'). Check .wslconfig's wsl2.debugConsoleLogFile")
            return 3
        }
        if ($rotated) { Log "new console log: $ConsoleLog, $len bytes and growing" }
        else { Log "console log $ConsoleLog grew from $before to $len bytes (not rotated)" }
        return 0
    } finally {
        $mutex.ReleaseMutex()
        $mutex.Dispose()
    }
}

# Dot-sourced (tests/run/wsl-restart.ps1): the functions only.
if ($MyInvocation.InvocationName -eq '.') { return }

$rc = Invoke-Restart
exit $rc
