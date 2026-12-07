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
#   1. wsl --shutdown; --shutdown --force if that does not return within ShutdownTimeoutSeconds or the VM is still up
#      half of VmExitTimeoutSeconds later (-Force: --force at once, for a wedged VM, where plain --shutdown can block
#      forever). -IfDown (runq-service, once WSL went down by itself or by the watchdog): nothing at all while the VM
#      runs, and no shutdown when it is down;
#   2. waits for the VM's process (vmmemWSL) to exit, up to VmExitTimeoutSeconds (still there: exit 1, no start);
#   3. waits up to WatchdogTimeoutSeconds for the watchdog to disarm the runs that were armed (scripts/run/wsl-watchdog.ps1
#      copies a run's part of the log when its VM goes; the log must still be there for that);
#   4. renames the log, if it is there and not empty, to wsl-console-<yyyyMMdd-HHmmss>.log in its directory. If it
#      cannot (in use, or a run is still armed) it does not rotate, warns, and goes on: the restart must not fail for it;
#   5. starts the VM: wsl -d <Distro> -- true (fails: exit 2);
#   6. checks that WSL made a new log (or, without a rotation, that the old one grew): exit 3 if not, with the state;
#   7. only then, with WSL up, and only after a restart that worked: keeps only the newest rotated log next to the log;
#      the older ones go to ArchiveDir (E:\beringia-archive\console-logs). A copy is written through (FileOptions.
#      WriteThrough, then flushed to the disk), checked by its size and by a SHA-256 read past the cache
#      (FILE_FLAG_NO_BUFFERING, so the bytes are the disk's, not the cache's), and only then is the source deleted. It
#      stays where it is, with a warning, when ArchiveDir's parent is missing (E: not plugged in), a copy differs, or
#      ArchiveSeconds (600) pass; not at all with -NoArchive or while HoldFile exists (<StateDir>\console-archive.hold:
#      its first line is the reason, logged). -ArchiveOnly: this step alone, no restart (runq-service starts it apart,
#      so that its restart never waits on E:).
# Every step is logged to LogFile (default <StateDir>\wsl-restart.log) and the console.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\<you>\xnu-work\beringia-wsl-restart.ps1 [-Reason TEXT]
# scripts/run/install-watchdog.ps1 installs it there (a Windows-local copy: it must run while WSL is down). Dot-sourced,
# it only defines its functions (tests/run/wsl-restart.ps1). An unknown parameter is an error (CmdletBinding): an older
# installed copy refuses -IfDown, -NoArchive and -ArchiveOnly instead of restarting without them.

[CmdletBinding()]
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
    [switch]$IfDown,
    [switch]$NoArchive,
    [switch]$ArchiveOnly,
    [string]$HoldFile = '',
    [int]$ArchiveSeconds = 600,
    [int]$ShutdownTimeoutSeconds = 90,
    [int]$VmExitTimeoutSeconds = 60,
    [int]$WatchdogTimeoutSeconds = 60,
    [int]$StartTimeoutSeconds = 180,
    [int]$NewLogTimeoutSeconds = 60,
    [int]$RenameRetries = 10
)

$ErrorActionPreference = 'Continue'
if (-not $LogFile) { $LogFile = Join-Path $StateDir 'wsl-restart.log' }
if (-not $HoldFile) { $HoldFile = Join-Path $StateDir 'console-archive.hold' }

# Reads a file past the Windows cache (FILE_FLAG_NO_BUFFERING: the reads go to the disk, in sector-aligned chunks into
# page-aligned memory) and returns its SHA-256, or throws.
if (-not ('BeringiaDiskRead' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
public static class BeringiaDiskRead {
    public const uint Flags = 0x20000000 | 0x08000000;    // FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN
    const int Chunk = 4 << 20;                           // a multiple of any sector size
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr sa, uint disp, uint flags, IntPtr tmpl);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool ReadFile(IntPtr h, IntPtr buf, int n, out int read, IntPtr ov);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr VirtualAlloc(IntPtr addr, UIntPtr size, uint type, uint protect);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool VirtualFree(IntPtr addr, UIntPtr size, uint type);
    public static string Sha256(string path, long deadlineTicks) {
        IntPtr h = CreateFileW(path, 0x80000000u /* GENERIC_READ */, 1 /* FILE_SHARE_READ */, IntPtr.Zero,
                               3 /* OPEN_EXISTING */, Flags, IntPtr.Zero);
        if (h == new IntPtr(-1)) throw new Win32Exception(Marshal.GetLastWin32Error(), "open " + path);
        IntPtr buf = VirtualAlloc(IntPtr.Zero, (UIntPtr)Chunk, 0x3000 /* MEM_COMMIT|MEM_RESERVE */, 4 /* PAGE_READWRITE */);
        try {
            if (buf == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "VirtualAlloc");
            byte[] managed = new byte[Chunk];
            using (SHA256 sha = SHA256.Create()) {
                while (true) {
                    if (DateTime.UtcNow.Ticks > deadlineTicks) throw new TimeoutException("time limit while reading " + path);
                    int n;
                    if (!ReadFile(h, buf, Chunk, out n, IntPtr.Zero)) throw new Win32Exception(Marshal.GetLastWin32Error(), "read " + path);
                    if (n == 0) break;
                    Marshal.Copy(buf, managed, 0, n);
                    sha.TransformBlock(managed, 0, n, null, 0);
                }
                sha.TransformFinalBlock(managed, 0, 0);
                return BitConverter.ToString(sha.Hash).Replace("-", "");
            }
        } finally {
            if (buf != IntPtr.Zero) VirtualFree(buf, UIntPtr.Zero, 0x8000 /* MEM_RELEASE */);
            CloseHandle(h);
        }
    }
}
'@
}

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

# Copies a file to a new one, written through (FileOptions.WriteThrough) and flushed to the disk before it closes, so
# that a write the disk fails is an error here; throws when Deadline passes (apart, so that tests/run/wsl-restart.ps1
# can make a copy differ or slow).
function Copy-File([string]$From, [string]$To, [datetime]$Deadline) {
    $in = [System.IO.File]::Open($From, 'Open', 'Read', 'Read')
    try {
        $out = New-Object System.IO.FileStream($To, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write,
                                               [System.IO.FileShare]::None, 1MB, [System.IO.FileOptions]::WriteThrough)
        try {
            $buf = New-Object byte[] (4MB)
            while (($n = $in.Read($buf, 0, $buf.Length)) -gt 0) {
                if ((Get-Date) -gt $Deadline) { throw "time limit while copying $From" }
                $out.Write($buf, 0, $n)
            }
            $out.Flush($true)
        } finally { $out.Close() }
    } finally { $in.Close() }
}

# The SHA-256 of a file as the disk has it, read past the cache ([BeringiaDiskRead]); throws when Deadline passes.
function Get-Sha256OnDisk([string]$Path, [datetime]$Deadline) {
    $ticks = if ($Deadline -ge [datetime]::MaxValue.AddDays(-2)) { [long]::MaxValue } else { $Deadline.ToUniversalTime().Ticks }
    return [BeringiaDiskRead]::Sha256($Path, $ticks)
}

# Flushes a file's data and metadata (its directory entry) to the disk.
function Sync-File([string]$Path) {
    $f = [System.IO.File]::Open($Path, 'Open', 'ReadWrite', 'Read')
    try { $f.Flush($true) } finally { $f.Close() }
}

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

# Keeps only the newest rotated log next to the log; the older ones go to ArchiveDir: a copy written through, checked
# by its size and its SHA-256 on the disk, before the source goes. Never longer than ArchiveSeconds; nothing with
# -NoArchive or while HoldFile exists. Returns 0 (warnings in the log).
function Move-OlderLogs {
    if ($NoArchive) { Log 'not archiving older rotated logs (-NoArchive)'; return 0 }
    if (Test-Path -LiteralPath $HoldFile) {
        $why = @(Get-Content -LiteralPath $HoldFile -TotalCount 1 -ErrorAction SilentlyContinue) -join ''
        Log "archiving held (${HoldFile}: $why): the older rotated logs stay"
        return 0
    }
    $dir = Split-Path -Parent $ConsoleLog
    $base = [System.IO.Path]::GetFileNameWithoutExtension($ConsoleLog)
    $ext = [System.IO.Path]::GetExtension($ConsoleLog)
    $pat = '^' + [regex]::Escape($base) + '-\d{8}-\d{6}' + [regex]::Escape($ext) + '$'
    $rotated = @(Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue |
                 Where-Object { $_.Name -match $pat } | Sort-Object Name)
    if ($rotated.Count -le 1) { return 0 }
    $older = $rotated[0..($rotated.Count - 2)]
    $mutex = New-Object System.Threading.Mutex($false, 'Local\BeringiaConsoleArchive')
    if (-not $mutex.WaitOne(0)) { Log 'another archiving of the console logs runs: leaving it to that one'; $mutex.Dispose(); return 0 }
    try {
        $root = Split-Path -Parent $ArchiveDir
        if (-not (Test-Path -LiteralPath $root -PathType Container)) {
            Log ("warning: the archive's parent $root does not exist (is E: plugged in?): keeping " +
                 "$(($older | ForEach-Object { $_.Name }) -join ', ') in $dir")
            return 0
        }
        try { New-Item -ItemType Directory -Force -Path $ArchiveDir -ErrorAction Stop | Out-Null }
        catch { Log "warning: cannot make ${ArchiveDir}: $($_.Exception.Message); keeping the older logs in $dir"; return 0 }
        $deadline = (Get-Date).AddSeconds($ArchiveSeconds)
        foreach ($f in $older) {
            $dst = Join-Path $ArchiveDir $f.Name
            $part = "$dst.partial"
            try {
                if ((Get-Date) -gt $deadline) { throw "time limit ($ArchiveSeconds s) reached before it" }
                $len = $f.Length
                $h = Get-Sha256 $f.FullName
                if (Test-Path -LiteralPath $dst) {
                    if ((Get-Length $dst) -ne $len -or (Get-Sha256OnDisk $dst $deadline) -ne $h) {
                        Log "warning: $dst exists and differs from $($f.FullName) on disk; keeping both"
                        continue
                    }
                } else {
                    if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force -ErrorAction Stop }
                    Copy-File $f.FullName $part $deadline
                    $disk = Get-Sha256OnDisk $part $deadline
                    if ((Get-Length $part) -ne $len -or $disk -ne $h) {
                        Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
                        Log ("warning: the copy of $($f.Name) in $ArchiveDir differs from it on disk (size or SHA-256 " +
                             "read past the cache); keeping it in $dir")
                        continue
                    }
                    [System.IO.File]::Move($part, $dst)
                    Sync-File $dst
                    if ((Get-Length $dst) -ne $len) { throw "$dst has $(Get-Length $dst) bytes after the rename, not $len" }
                }
                Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop
                Log "archived $($f.Name) ($len bytes, SHA-256 $h, the same on disk) to $ArchiveDir"
            } catch {
                if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue }
                $m = $_.Exception.Message
                if ($m -match 'time limit') { $m = "$m (time limit $ArchiveSeconds s)" }
                Log "warning: archiving $($f.Name) stopped ($m); it stays in $dir"
            }
        }
    } finally {
        $mutex.ReleaseMutex()
        $mutex.Dispose()
    }
    return 0
}

# -ArchiveOnly: the archive step alone.
function Invoke-ArchiveOnly {
    Log "archiving older rotated console logs$(if ($Reason) { " ($Reason)" })"
    return (Move-OlderLogs)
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
        # 1. shutdown (with -IfDown: none, and nothing at all while the VM runs)
        if ($IfDown) {
            if ($v = Get-VmIds) {
                Log "the VM runs (process $v): -IfDown, so no restart and no rotation"
                return 0
            }
            Log 'the VM is down (-IfDown): no shutdown'
        } else {
            $forced = [bool]$Force
            if ($Force) {
                $sd = Invoke-Wsl '--shutdown --force' 120
            } else {
                $sd = Invoke-Wsl '--shutdown' $ShutdownTimeoutSeconds
            }
            if ($sd.TimedOut -and -not $forced) {
                Log "wsl --shutdown did not return within ${ShutdownTimeoutSeconds}s: wsl --shutdown --force"
                $sd = Invoke-Wsl '--shutdown --force' 120
                $forced = $true
            }
            Log ('wsl --shutdown: ' + $(if ($sd.TimedOut) { 'timed out' } else { "exit $($sd.ExitCode)" }))
            # 2. the VM's process; a plain shutdown that left it up gets --force once
            $deadline = (Get-Date).AddSeconds($(if ($forced) { $VmExitTimeoutSeconds } else { [Math]::Max(1, $VmExitTimeoutSeconds / 2) }))
            while ((Get-VmIds) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
            if ((Get-VmIds) -and -not $forced) {
                Log "the VM is still up after wsl --shutdown: wsl --shutdown --force"
                $sd = Invoke-Wsl '--shutdown --force' 120
                Log ('wsl --shutdown --force: ' + $(if ($sd.TimedOut) { 'timed out' } else { "exit $($sd.ExitCode)" }))
                $deadline = (Get-Date).AddSeconds($VmExitTimeoutSeconds)
                while ((Get-VmIds) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
            }
            if ($v = Get-VmIds) {
                Log "error: the VM's process ($VmProcess $v) is still there after the shutdown; not rotating, not starting"
                return 1
            }
        }
        # 3. the watchdog's copies of armed runs
        $deadline = (Get-Date).AddSeconds($WatchdogTimeoutSeconds)
        while ((Get-ArmFiles) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
        # 4. rotation
        $rotated = Move-ConsoleLog
        $before = if ($rotated) { [int64]0 } else { [Math]::Max([int64]0, (Get-Length $ConsoleLog)) }
        # 5. start
        $st = Invoke-Wsl "-d $Distro -- true" $StartTimeoutSeconds
        if ($st.TimedOut -or $st.ExitCode -ne 0) {
            Log ("error: starting WSL (wsl -d $Distro -- true) " +
                 $(if ($st.TimedOut) { "timed out after ${StartTimeoutSeconds}s" } else { "exited $($st.ExitCode): $($st.Out)" }) +
                 "; console log $ConsoleLog ($(Get-Length $ConsoleLog) bytes)$(if ($rotated) { ", the old one is $rotated" })")
            return 2
        }
        Log "WSL started (VM process $(Get-VmIds))"
        # 6. the new log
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
    } finally {
        $mutex.ReleaseMutex()
        $mutex.Dispose()
    }
    # 7. the older rotated logs to the archive, with WSL up again
    $null = Move-OlderLogs
    return 0
}

# Dot-sourced (tests/run/wsl-restart.ps1): the functions only.
if ($MyInvocation.InvocationName -eq '.') { return }

if ($ArchiveOnly) { $rc = Invoke-ArchiveOnly } else { $rc = Invoke-Restart }
exit $rc
