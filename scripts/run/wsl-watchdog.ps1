# SPDX-License-Identifier: GPL-2.0-only
# wsl-watchdog.ps1 - Beringia WSL watchdog, v3 (Windows PowerShell 5.1+).
#
# Why: a hosted-XNU experiment can wedge the whole WSL2 VM (a CPU stuck in the foreign world with interrupts off
# eventually takes the rest of Linux down). When that happens the evidence has to be kept and the VM restarted, even
# when nobody is watching.
#
# How:
#   * It acts only while a run is armed. scripts/run/boot.sh writes <StateDir>\run\armed (key=value lines: run_id,
#     instance, run_dir, distro, expires = unix seconds, stop_script) right before it loads the modules; instance N >= 1
#     of two that share the machine (docs/adr/0009-two-instances.md) writes <StateDir>\runN\armed. Every marker is a
#     run of its own. scripts/run/stop.sh removes it; an armed run also expires on its own (BERINGIA_WATCH_MINUTES), and
#     then the watchdog runs its stop_script (an orderly unload, with BERINGIA_INSTANCE set to the run's instance) before
#     disarming, because once the probes stop WSL idles the VM out and would kill a still-running XNU. While nothing is
#     armed the watchdog never runs wsl.exe, so it neither keeps the VM alive nor starts it again after a crash (WSL
#     appends to the console log at every start, so a start loses nothing, but restarting WSL is
#     scripts/run/wsl-restart.ps1's job); it only reads the console log's length every poll, which is where the next
#     run's part of it begins.
#   * While a run is armed, every PollSeconds it
#       - copies the run's part of the host-side kernel console log (.wslconfig: wsl2.debugConsoleLogFile) into its
#         run directory as console.log (see "Console copies" below),
#       - checks that the WSL VM is alive (its vmmemWSL process, same id as when the run was armed) and that the
#         distro answers (wsl -d <distro> -e true). Not `wsl --list --running`: WSL stops an idle distro after a few
#         seconds while the VM, and the hosted XNU in its kernel, keep running.
#   * Outcomes:
#       - VM process gone or replaced       -> incident "vm-exited" (usually a guest panic; panic=-1 resets the VM)
#       - no answer for StrikeLimit polls   -> incident "hang": evidence saved, then wsl --shutdown --force
#     Both are the VM's, so they are incidents of every armed run: each run directory gets its part of the console log,
#     the watchdog log tail and a summary, then each run is disarmed (armed -> armed.<reason>), so the watchdog never
#     acts twice on the same run; a hung VM is shut down once.
#
# Console copies: the console log is one file that WSL opens at every VM start with OPEN_ALWAYS and FILE_APPEND_DATA
# and never truncates or rewrites; only scripts/run/wsl-restart.ps1 rotates it, between a shutdown and a start. So it
# holds every boot since its last rotation (2.9 GB, 120 boots from 2026-11-26 to 12-07), and a run directory gets
# only the run's part: from the log's length at the last poll that read it before the run was first seen, so before
# boot.sh armed it (a poll that cannot open the log keeps the length it had). Each armed run has its own offsets, saved
# next to its marker (runN\watchdog.state): a restarted watchdog goes on where it was, and a run whose VM changed
# meanwhile is an incident. In the run directory:
#   console.log         the run's part, appended per poll and never rewritten, up to ConsoleCapMB, then a note line;
#   console-<time>.log  an incident's copy: the run's part, its last ConsoleCapMB if larger; for a hang that went on
#                       printing past that, half the cap from a quarter cap before the last answered poll, a note line,
#                       and the last half;
#   console-tail.log    a run that passed the cap and ended in order: the last ConsoleCapMB that console.log lacks;
#   console-before.log  a run armed before the watchdog started, with no saved offsets: the log's last ConsoleCapMB
#                       when the watchdog took it over (console.log begins there, with a note line).
# The log is known by its last 4 KB copied: when they are gone or differ, the log is a new file (wsl-restart.ps1 rotated
# it and WSL made a new one at the next start), and the copy goes on from the new log's byte 0 after a note line.
#
# Logging: state changes and incidents only, to $LogFile.
# Testing: -DryRun (never shuts WSL down), -Once (a single poll), -ProbeCommand 'sleep 60' (simulate a hang);
# tests/run/watchdog-console.ps1 (the console copies, on a fake log). Dot-sourced, it only defines its functions.
# Install / update the scheduled task: powershell -File scripts/run/install-watchdog.ps1

param(
    [string]$StateDir = "$env:USERPROFILE\xnu-work",
    [string]$ConsoleLog = "$env:USERPROFILE\xnu-work\logs\wsl-console.log",
    [string]$Distro = 'Ubuntu-24.04',
    [int]$PollSeconds = 10,
    [int]$ProbeTimeoutSeconds = 20,
    [int]$StrikeLimit = 3,
    [int]$HeartbeatMinutes = 10,
    [string]$ProbeCommand = 'true',
    [int]$ConsoleCapMB = 64,
    [string]$LogFile = '',
    [switch]$DryRun,
    [switch]$Once
)

$ErrorActionPreference = 'Continue'
if (-not $LogFile) { $LogFile = Join-Path $StateDir 'beringia-watchdog.log' }
$ConsoleCap = [int64]$ConsoleCapMB * 1MB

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
        $psi.FileName = 'wsl.exe'
        $psi.Arguments = $Arguments
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.EnvironmentVariables['WSL_UTF8'] = '1'
        $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
        $p = [System.Diagnostics.Process]::Start($psi)
        $out = $p.StandardOutput.ReadToEndAsync()
        $null = $p.StandardError.ReadToEndAsync()
        if (-not $p.WaitForExit($TimeoutSec * 1000)) {
            try { $p.Kill() } catch {}
            $r.TimedOut = $true
            return $r
        }
        $r.ExitCode = $p.ExitCode
        $r.Out = $out.Result
    } catch {
        $r.Out = $_.Exception.Message
    }
    return $r
}

# Opens the console log, which the WSL service keeps open for writing; $null if it is missing or cannot be opened now
# (Get-ConsoleLength tells the two apart).
function Open-Console {
    if (-not $ConsoleLog -or -not (Test-Path -LiteralPath $ConsoleLog -PathType Leaf)) { return $null }
    try {
        return [System.IO.File]::Open($ConsoleLog, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read,
                                      [System.IO.FileShare]'ReadWrite, Delete')
    } catch {
        return $null
    }
}

# The console log's length now: -1 if it is missing, -2 if it is there but cannot be read now (a sharing violation, a
# scanner); a caller then keeps what it knew and tries again at the next poll.
function Get-ConsoleLength {
    $in = Open-Console
    if (-not $in) {
        if ($ConsoleLog -and (Test-Path -LiteralPath $ConsoleLog -PathType Leaf)) { return [int64]-2 }
        return [int64]-1
    }
    try { return [int64]$in.Length } finally { $in.Close() }
}

# Opens a console copy for writing (apart, so that tests/run/watchdog-console.ps1 can make a write fail).
function Open-Copy([string]$Dst, [System.IO.FileMode]$Mode) {
    return [System.IO.File]::Open($Dst, $Mode, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
}

# Copies the console log's bytes [From, To) into Dst: a new file, or appended to it with -Append. Returns how many
# bytes reached Dst, fewer if the log is shorter now or a write failed (a full disk), so that a caller never copies a
# byte twice; -1 if the log or Dst cannot be opened.
function Copy-ConsoleRange([string]$Dst, [int64]$From, [int64]$To, [switch]$Append) {
    $in = Open-Console
    if (-not $in) { return [int64]-1 }
    try {
        $mode = if ($Append) { [System.IO.FileMode]::Append } else { [System.IO.FileMode]::Create }
        try { $out = Open-Copy $Dst $mode } catch { return [int64]-1 }
        [int64]$before = 0
        try {
            $before = $out.Length
            $null = $in.Seek($From, [System.IO.SeekOrigin]::Begin)
            $buf = New-Object byte[] 1048576
            [int64]$done = 0
            while ($done -lt $To - $From) {
                $n = $in.Read($buf, 0, [int][Math]::Min([int64]$buf.Length, $To - $From - $done))
                if ($n -le 0) { break }
                $out.Write($buf, 0, $n)
                $done += $n
            }
            $out.Flush()
        } catch {
        } finally {
            try { $out.Close() } catch {}
        }
        # What reached the file, also after a failed write.
        try { return [Math]::Max([int64]0, [int64](New-Object System.IO.FileInfo $Dst).Length - $before) }
        catch { return [int64]-1 }
    } finally {
        $in.Close()
    }
}

# Appends a note line of the watchdog's to a console copy, on a line of its own.
function Add-ConsoleNote([string]$Dst, [string]$Text) {
    try {
        $out = [System.IO.File]::Open($Dst, [System.IO.FileMode]::OpenOrCreate, [System.IO.FileAccess]::ReadWrite,
                                      [System.IO.FileShare]::Read)
        try {
            $lead = ''
            if ($out.Length -gt 0) {
                $null = $out.Seek(-1, [System.IO.SeekOrigin]::End)
                if ($out.ReadByte() -ne 10) { $lead = "`n" }
            }
            $null = $out.Seek(0, [System.IO.SeekOrigin]::End)
            $b = [System.Text.Encoding]::UTF8.GetBytes("${lead}beringia-watchdog: $Text`n")
            $out.Write($b, 0, $b.Length)
        } finally {
            $out.Close()
        }
    } catch {}
}

# Copies the log's bytes [From, To) into Dst (a new file), at most ConsoleCapMB: its last ConsoleCapMB if longer, or,
# when Keep (a byte the copy must have; Why says what it is) is before those, half the cap from a quarter of the cap
# before Keep, a note line, and the last half of the cap. Returns the byte ranges copied, $null if it could not copy.
function Save-ConsoleCopy([string]$Dst, [int64]$From, [int64]$To, [int64]$Keep = -1, [string]$Why = '') {
    if ($To - $From -le $ConsoleCap) {
        if ((Copy-ConsoleRange $Dst $From $To) -lt 0) { return $null }
        return "$From-$To"
    }
    if ($Keep -lt $From -or $Keep -ge $To - $ConsoleCap) {
        if ((Copy-ConsoleRange $Dst ($To - $ConsoleCap) $To) -lt 0) { return $null }
        return "$($To - $ConsoleCap)-$To"
    }
    $half = [int64]($ConsoleCap / 2)
    $h0 = [Math]::Max($From, $Keep - [int64]($ConsoleCap / 4))
    $t0 = $To - $half
    if ((Copy-ConsoleRange $Dst $h0 ($h0 + $half)) -lt 0) { return $null }
    Add-ConsoleNote $Dst ("bytes $($h0 + $half)-$t0 of $ConsoleLog are left out here (this copy's cap is " +
                          "$ConsoleCapMB MB); $Why at byte $Keep")
    if ((Copy-ConsoleRange $Dst $t0 $To -Append) -lt 0) { return $null }
    return "$h0-$($h0 + $half),$t0-$To"
}

# The SHA-256 of the console log's bytes [From, To): '' if the log is shorter than To (so not the same log), $null if
# it cannot be read now.
function Get-ConsoleHash([int64]$From, [int64]$To) {
    $in = Open-Console
    if (-not $in) { return $null }
    try {
        if ($in.Length -lt $To) { return '' }
        $b = New-Object byte[] ($To - $From)
        $null = $in.Seek($From, [System.IO.SeekOrigin]::Begin)
        $n = 0
        while ($n -lt $b.Length) {
            $r = $in.Read($b, $n, $b.Length - $n)
            if ($r -le 0) { return '' }
            $n += $r
        }
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try { return ([BitConverter]::ToString($sha.ComputeHash($b)) -replace '-', '') } finally { $sha.Dispose() }
    } catch {
        return $null
    } finally {
        $in.Close()
    }
}

# The markers of armed runs: run\armed (instance 0) and runN\armed (instance N).
function Get-ArmFiles {
    $files = @()
    foreach ($d in @(Get-ChildItem -LiteralPath $StateDir -Directory -ErrorAction SilentlyContinue)) {
        if ($d.Name -match '^run\d*$') {
            $f = Join-Path $d.FullName 'armed'
            if (Test-Path -LiteralPath $f -PathType Leaf) { $files += $f }
        }
    }
    return $files
}

function Read-Arm([string]$ArmFile) {
    if (-not (Test-Path -LiteralPath $ArmFile)) { return $null }
    $h = @{}
    foreach ($line in @(Get-Content -LiteralPath $ArmFile -ErrorAction SilentlyContinue)) {
        $i = $line.IndexOf('=')
        if ($i -gt 0) { $h[$line.Substring(0, $i).Trim()] = $line.Substring($i + 1).Trim() }
    }
    if (-not $h['run_id']) { $h['run_id'] = 'unknown' }
    if (-not $h['distro']) { $h['distro'] = $Distro }
    $h['arm_file'] = $ArmFile
    if (-not $h['instance']) {
        $n = Split-Path -Leaf (Split-Path -Parent $ArmFile)
        $h['instance'] = if ($n -match '^run(\d+)$') { $Matches[1] } else { '' }
    }
    return $h
}

function Get-RunDir($arm) {
    $d = $arm['run_dir']
    try { if ($d -and (Test-Path -LiteralPath $d -PathType Container)) { return $d } } catch {}
    $d = Join-Path $StateDir ('incidents\' + ($arm['run_id'] -replace '[^\w.-]', '_'))
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    return $d
}

function Disarm($arm, [string]$reason) {
    # Only this run's marker: boot.sh may have armed a new run in the meantime.
    $now = Read-Arm $arm['arm_file']
    if (-not $now -or $now['run_id'] -ne $arm['run_id']) { return }
    $dest = Join-Path (Get-RunDir $arm) ('armed.' + $reason)
    try { Move-Item -LiteralPath $arm['arm_file'] -Destination $dest -Force -ErrorAction Stop }
    catch { Remove-Item -LiteralPath $arm['arm_file'] -Force -ErrorAction SilentlyContinue }
}

# The WSL VM's memory process. vmmemWSL on current WSL; plain vmmem (also used by other Hyper-V VMs such as Windows
# Sandbox or Docker) only on old builds that have no vmmemWSL.
function Get-VmIds {
    $vm = @(Get-Process -Name 'vmmemWSL' -ErrorAction SilentlyContinue)
    if (-not $vm) { $vm = @(Get-Process -Name 'vmmem' -ErrorAction SilentlyContinue) }
    return ($vm | ForEach-Object { $_.Id } | Sort-Object) -join ','
}

# Each watched run, by marker file (New-Watch): the marker's contents, its name, its last heartbeat, its VM, and its
# offsets in the console log.
$watched = @{}
# Across polls: the failed probes in a row, the log's length when the last poll that got an answer began (a hang's
# copy keeps what follows it), and the console log's length at the last poll that could read it (-1: no log; $null:
# none read yet).
$poll = @{ Strikes = 0; StrikeFrom = [int64]-1; ConsoleLength = $null }

function Show-Run($arm) {
    if ($arm['instance']) { return "$($arm['run_id']) (instance $($arm['instance']))" }
    return $arm['run_id']
}

# A run's offsets are saved next to its marker (runN\watchdog.state), so that a restarted watchdog goes on where it
# was and still knows the VM the run was on.
function Get-StatePath($arm) { return Join-Path (Split-Path -Parent $arm['arm_file']) 'watchdog.state' }

# The saved offsets of this very run, or $null.
function Read-WatchState($arm) {
    $p = Get-StatePath $arm
    if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { return $null }
    $h = @{}
    foreach ($line in @(Get-Content -LiteralPath $p -ErrorAction SilentlyContinue)) {
        $i = $line.IndexOf('=')
        if ($i -gt 0) { $h[$line.Substring(0, $i)] = $line.Substring($i + 1) }
    }
    if ($h['run_id'] -ne $arm['run_id']) { return $null }
    $n = @{}
    foreach ($k in 'start', 'copied', 'fp_from', 'fp_to') {
        [int64]$v = 0
        if (-not [int64]::TryParse([string]$h[$k], [ref]$v)) { return $null }
        $n[$k] = $v
    }
    return @{ Start = $n['start']; StartKnown = ($h['start_known'] -eq '1'); Copied = $n['copied']
              Capped = ($h['capped'] -eq '1'); VmId = [string]$h['vm_id']
              FpFrom = $n['fp_from']; FpTo = $n['fp_to']; FpHash = [string]$h['fp_hash'] }
}

function Save-Watch($w) {
    $text = (@("run_id=$($w.RunId)", "start=$($w.Start)", "start_known=$([int]$w.StartKnown)", "copied=$($w.Copied)",
               "capped=$([int]$w.Capped)", "vm_id=$($w.VmId)", "fp_from=$($w.FpFrom)", "fp_to=$($w.FpTo)",
               "fp_hash=$($w.FpHash)") -join "`r`n") + "`r`n"
    if ($text -eq $w.Saved) { return }
    $p = Get-StatePath $w.Arm
    try {
        [System.IO.File]::WriteAllText("$p.tmp", $text)
        if (Test-Path -LiteralPath $p) { [System.IO.File]::Replace("$p.tmp", $p, [NullString]::Value) }
        else { [System.IO.File]::Move("$p.tmp", $p) }
        $w.Saved = $text
    } catch {}
}

# Stops watching a run: forgets it and its saved offsets.
function Forget-Run($w) {
    $watched.Remove($w.Arm['arm_file'])
    if (Read-WatchState $w.Arm) { Remove-Item -LiteralPath (Get-StatePath $w.Arm) -Force -ErrorAction SilentlyContinue }
}

# Notes which log the run's offsets are in: the SHA-256 of the last 4 KB up to Copied.
function Set-Fingerprint($w) {
    if ($w.Copied -le 0) { $w.FpFrom = [int64]0; $w.FpTo = [int64]0; $w.FpHash = ''; return }
    $from = [Math]::Max([int64]0, $w.Copied - 4096)
    $h = Get-ConsoleHash $from $w.Copied
    if ($h) { $w.FpFrom = $from; $w.FpTo = [int64]$w.Copied; $w.FpHash = $h }
}

# Whether the console log is still the one the run's offsets are in: $true; $false if it is a new file (rotated: it is
# shorter, or those 4 KB differ); $null if it cannot be read now.
function Test-ConsoleSame($w) {
    if ($w.FpTo -le 0) { return $true }
    $h = Get-ConsoleHash $w.FpFrom $w.FpTo
    if ($null -eq $h) { return $null }
    return ($h -eq $w.FpHash)
}

# Where the run's part of the console log begins in the log as it is now (Len): its start, or 0 if the log is a new
# file or the start is not known (a copy is then the log's last ConsoleCapMB).
function Get-PartStart($w, [int64]$Len) {
    if (-not $w -or -not $w.StartKnown -or $w.Start -gt $Len) { return [int64]0 }
    if ((Test-ConsoleSame $w) -eq $false) { return [int64]0 }
    return [int64]$w.Start
}

function Get-FileLength([string]$Path) {
    if (Test-Path -LiteralPath $Path -PathType Leaf) { return [int64](Get-Item -LiteralPath $Path).Length }
    return [int64]0
}

# A run first seen in this poll. Start: where its part of the console log begins, -1 if not known (it was armed before
# the watchdog started). Saved offsets of the same run (the watchdog restarted) bring back its offsets and its VM.
function New-Watch($arm, [int64]$Start) {
    $w = [pscustomobject]@{
        Arm = $arm; RunId = $arm['run_id']; Name = (Show-Run $arm); LastBeat = (Get-Date)
        Start = [Math]::Max($Start, [int64]0); StartKnown = ($Start -ge 0)
        Copied = $Start                 # the log's offset up to which console.log has it; -1: not placed yet
        Mirrored = [int64]0             # console.log's length
        Capped = $false
        VmId = ''                       # the VM's process id(s) when the run was first seen
        FpFrom = [int64]0; FpTo = [int64]0; FpHash = ''; Saved = ''
    }
    $s = Read-WatchState $arm
    if ($s) {
        foreach ($k in $s.Keys) { $w.$k = $s[$k] }
        Log ("run $($w.Name): watched again from its saved offsets (its part from byte $($w.Start), " +
             "$($w.Copied) copied, VM $($w.VmId))")
    } else {
        Set-Fingerprint $w
    }
    $w.Mirrored = Get-FileLength (Join-Path (Get-RunDir $arm) 'console.log')
    Save-Watch $w
    return $w
}

# Appends to the run's console.log what the console log gained since the last poll, up to ConsoleCapMB.
function Update-Mirror($arm) {
    $w = $watched[$arm['arm_file']]
    if (-not $w -or $w.Capped) { return }
    $len = Get-ConsoleLength
    if ($len -lt 0) { return }                      # missing, or cannot be read now: the next poll
    $dir = Get-RunDir $arm
    $mirror = Join-Path $dir 'console.log'
    if ($w.Copied -lt 0) {
        # Armed before the watchdog started, and no saved offsets: its part before now is not known. console.log goes
        # on from here; console-before.log keeps, once, the log's last ConsoleCapMB before it.
        $w.Copied = $len
        Set-Fingerprint $w
        Add-ConsoleNote $mirror ("the watchdog started while this run was armed: its part of $ConsoleLog before " +
                                 "byte $len is not in this copy (console-before.log has the $ConsoleCapMB MB before it)")
        $before = Join-Path $dir 'console-before.log'
        if (-not (Test-Path -LiteralPath $before)) {
            $null = Copy-ConsoleRange $before ([Math]::Max([int64]0, $len - $ConsoleCap)) $len
        }
        Log ("run $($w.Name): armed before the watchdog started; console.log from byte $len on, " +
             "console-before.log has the $ConsoleCapMB MB before")
    } else {
        $same = Test-ConsoleSame $w
        if ($null -eq $same) { return }
        if (-not $same) {
            Add-ConsoleNote $mirror ("$ConsoleLog is a new file (it has $len bytes and is not the log the first " +
                                     "$($w.Copied) bytes were copied from; it was rotated): this copy goes on " +
                                     "from its byte 0")
            Log ("run $($w.Name): the console log is a new file ($len bytes, not the log $($w.Copied) bytes were " +
                 "copied from); copying it from byte 0")
            $w.Start = [int64]0; $w.StartKnown = $true; $w.Copied = [int64]0
            Set-Fingerprint $w
        }
    }
    $w.Mirrored = Get-FileLength $mirror
    $to = [Math]::Min($len, $w.Copied + [Math]::Max($ConsoleCap - $w.Mirrored, [int64]0))
    if ($to -gt $w.Copied) {
        $n = Copy-ConsoleRange $mirror $w.Copied $to -Append
        if ($n -gt 0) {
            $w.Copied += $n
            Set-Fingerprint $w
        }
        $w.Mirrored = Get-FileLength $mirror
    }
    if ($w.Mirrored -ge $ConsoleCap -and $len -gt $w.Copied) {
        Add-ConsoleNote $mirror ("console.log stops here, at its cap of $ConsoleCapMB MB: the rest of this run's " +
                                 "console is in $ConsoleLog from byte $($w.Copied); an incident copy " +
                                 "(console-<time>.log) or, at an orderly end, console-tail.log has its last " +
                                 "$ConsoleCapMB MB")
        Log "run $($w.Name): console.log reached its cap of $ConsoleCapMB MB; no more is copied into it"
        $w.Capped = $true
    }
    Save-Watch $w
}

# A run that passed the cap and ended in order (stop.sh, or expired): its last ConsoleCapMB that console.log does not
# have, once, as console-tail.log.
function Save-Tail($w) {
    if (-not $w.Capped) { return }
    $len = Get-ConsoleLength
    for ($i = 0; $len -eq -2 -and $i -lt 10; $i++) { Start-Sleep -Milliseconds 500; $len = Get-ConsoleLength }
    if ($len -lt 0) { return }
    $from = [int64]$w.Copied
    if ((Test-ConsoleSame $w) -eq $false) { $from = [int64]0 }
    $from = [Math]::Max($from, $len - $ConsoleCap)
    $dst = Join-Path (Get-RunDir $w.Arm) 'console-tail.log'
    if ((Copy-ConsoleRange $dst $from $len) -ge 0) {
        Log "run $($w.Name): console-tail.log has bytes $from-$len of the console log (console.log stopped at its cap)"
    }
}

# An incident's evidence in the run directory: the run's part of the console log (Save-ConsoleCopy; Keep: a byte the
# copy must have, where a hang began), the watchdog log's tail and a summary.
function Save-Incident($arm, [string]$reason, [string]$detail, [int64]$Keep = -1) {
    $ts = Get-Date -Format 'yyyyMMdd-HHmmss'
    $dir = Get-RunDir $arm
    $w = $watched[$arm['arm_file']]
    # The log is the evidence: if it cannot be read for a moment (a scanner, a sharing violation), wait a little.
    $len = Get-ConsoleLength
    for ($i = 0; $len -eq -2 -and $i -lt 10; $i++) { Start-Sleep -Milliseconds 500; $len = Get-ConsoleLength }
    $from = Get-PartStart $w $len
    $copied = $null
    if ($len -ge 0) {
        $copied = Save-ConsoleCopy (Join-Path $dir "console-$ts.log") $from $len $Keep 'the last answered poll began'
    }
    $summary = @(
        "reason=$reason",
        "time=$(Get-Date -Format o)",
        "run_id=$($arm['run_id'])",
        "instance=$($arm['instance'])",
        "distro=$($arm['distro'])",
        "detail=$detail",
        "console_log_saved=$([bool]$copied)",
        "console_log_part=$from-$len of $ConsoleLog",
        "console_log_bytes=$copied of $ConsoleLog",
        "dry_run=$DryRun"
    )
    Set-Content -LiteralPath (Join-Path $dir "incident-$ts.txt") -Value $summary
    if (Test-Path -LiteralPath $LogFile) {
        Get-Content -LiteralPath $LogFile -Tail 80 | Set-Content -LiteralPath (Join-Path $dir "watchdog-$ts.log")
    }
    return $dir
}

# One poll: the markers, the console copies, the VM and the probes.
function Invoke-Poll {
    # The console log's length is read before the markers: a run first seen in this poll was armed after the last poll
    # that read them, so after the last length read. A read that fails keeps the last length read.
    $consoleNow = Get-ConsoleLength
    $consoleBefore = $poll.ConsoleLength
    if ($consoleNow -ne -2) { $poll.ConsoleLength = $consoleNow }
    $arms = @(Get-ArmFiles | ForEach-Object { Read-Arm $_ } | Where-Object { $_ })
    # Runs whose marker is gone or belongs to a new run now: an orderly end
    foreach ($key in @($watched.Keys)) {
        $w = $watched[$key]
        $a = $arms | Where-Object { $_['arm_file'] -eq $key } | Select-Object -First 1
        if (-not $a -or $a['run_id'] -ne $w.RunId) {
            Update-Mirror $w.Arm
            Save-Tail $w
            Log "run $($w.Name): disarmed (marker removed)"
            Forget-Run $w
        }
    }
    if (-not $arms) {
        $poll.Strikes = 0
        $poll.StrikeFrom = [int64]-1
    }
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $live = @()
    foreach ($arm in $arms) {
        $name = Show-Run $arm
        if (-not $watched.ContainsKey($arm['arm_file'])) {
            $start = [int64]-1                                          # not known: no length read before
            if ($null -ne $consoleBefore) {
                $start = [Math]::Max([int64]$consoleBefore, [int64]0)   # -1: there was no log, so all of it is new
                # gone, or shorter now: a new file (rotated)
                if ($consoleNow -eq -1 -or ($consoleNow -ge 0 -and $start -gt $consoleNow)) { $start = [int64]0 }
            }
            $watched[$arm['arm_file']] = New-Watch $arm $start
            $exp = 'never'
            if ($arm['expires']) { $exp = [DateTimeOffset]::FromUnixTimeSeconds([int64]$arm['expires']).LocalDateTime }
            Log "run ${name}: armed (distro $($arm['distro']), dir $($arm['run_dir']), expires $exp)"
        }
        if ($arm['expires'] -and [int64]$arm['expires'] -lt $now) {
            Update-Mirror $arm
            # Stop the run instead of just walking away: without the probes WSL idles the VM out within a
            # minute or so, which would kill a still-running XNU with its disk image mounted read-write.
            if ($arm['stop_script'] -and (Get-VmIds)) {
                if ($DryRun) {
                    Log "run ${name}: armed period expired; DRY RUN, not running $($arm['stop_script'])"
                } else {
                    $cmd = $arm['stop_script']
                    if ($arm['instance']) { $cmd = "env BERINGIA_INSTANCE=$($arm['instance']) $cmd" }
                    $st = Invoke-Wsl ('-d ' + $arm['distro'] + ' -u root -e ' + $cmd) 180
                    $res = if ($st.TimedOut) { 'timed out' } else { "exit $($st.ExitCode)" }
                    Log "run ${name}: armed period expired; ran $cmd ($res)"
                }
            }
            Update-Mirror $arm
            Disarm $arm 'expired'
            $w = $watched[$arm['arm_file']]
            Save-Tail $w
            Log "run ${name}: disarmed (expired)"
            Forget-Run $w
        } else {
            Update-Mirror $arm
            $live += $arm
        }
    }
    if ($live) {
        # The VM, not the distro: WSL stops an idle distro after a few seconds while the VM (and the hosted
        # XNU in its kernel) keeps running. vmmemWSL is the VM's memory process; a new id means a new VM. A run's VM
        # is the one it was first seen on, kept in its saved offsets across a restart of the watchdog; the VM and its
        # answers are every armed run's: an incident is an incident of each run on it.
        $fail = $null
        $vmNow = Get-VmIds
        $gone = @()
        foreach ($arm in $live) {
            $w = $watched[$arm['arm_file']]
            if (-not $w.VmId -and $vmNow) { $w.VmId = $vmNow; Save-Watch $w }
            if (-not $vmNow -or $vmNow -ne $w.VmId) { $gone += $arm }
        }
        if ($gone) {
            foreach ($arm in $gone) {
                $w = $watched[$arm['arm_file']]
                $why = 'WSL VM process gone (guest panic/reset, or shut down by hand)'
                if ($vmNow) { $why = "WSL VM restarted (process $($w.VmId) -> $vmNow)" }
                $dir = Save-Incident $arm 'vm-exited' $why
                Disarm $arm 'vm-exited'
                Log "run $(Show-Run $arm): INCIDENT vm-exited ($why); evidence in $dir"
                Forget-Run $w
            }
            $live = @()     # runs already on the new VM are probed from the next poll on
        } else {
            # Starts the distro again if WSL stopped it for being idle; that is harmless (the VM is up).
            foreach ($d in @($live | ForEach-Object { $_['distro'] } | Sort-Object -Unique)) {
                $pr = Invoke-Wsl ('-d ' + $d + ' -e ' + $ProbeCommand) $ProbeTimeoutSeconds
                if ($pr.TimedOut) { $fail = "probe of $d timed out after ${ProbeTimeoutSeconds}s"; break }
                elseif ($pr.ExitCode -ne 0) { $fail = "probe of $d exited $($pr.ExitCode)"; break }
            }
        }
        if ($live) {
            $names = ($live | ForEach-Object { Show-Run $_ }) -join ', '
            if ($fail) {
                $poll.Strikes += 1
                # The hang began after the last answered probe, so after the length read when that poll began.
                if ($poll.Strikes -eq 1) {
                    $poll.StrikeFrom = if ($null -ne $consoleBefore) { [int64]$consoleBefore } else { [int64]-1 }
                }
                Log "runs ${names}: no answer ($fail), strike $($poll.Strikes)/$StrikeLimit"
                if ($poll.Strikes -ge $StrikeLimit) {
                    $dirs = @($live | ForEach-Object { Save-Incident $_ 'hang' $fail $poll.StrikeFrom })
                    if ($DryRun) {
                        Log "runs ${names}: INCIDENT hang; DRY RUN, not shutting down; evidence in $($dirs -join ', ')"
                    } else {
                        Log "runs ${names}: INCIDENT hang; evidence in $($dirs -join ', '); running wsl --shutdown --force"
                        $sd = Invoke-Wsl '--shutdown --force' 120
                        Log ("runs ${names}: shutdown " + $(if ($sd.TimedOut) { 'timed out' } else { "exit $($sd.ExitCode)" }))
                    }
                    foreach ($arm in $live) {
                        Disarm $arm 'hang'
                        Forget-Run $watched[$arm['arm_file']]
                    }
                    $poll.Strikes = 0
                    $poll.StrikeFrom = [int64]-1
                }
            } else {
                if ($poll.Strikes) { Log "runs ${names}: answering again after $($poll.Strikes) strike(s)" }
                $poll.Strikes = 0
                $poll.StrikeFrom = [int64]-1
                foreach ($arm in $live) {
                    $w = $watched[$arm['arm_file']]
                    if ($w -and ((Get-Date) - $w.LastBeat).TotalMinutes -ge $HeartbeatMinutes) {
                        Log "run $($w.Name): still armed, WSL answering"
                        $w.LastBeat = Get-Date
                    }
                }
            }
        }
    }
}

# Dot-sourced (tests/run/watchdog-console.ps1): the functions only.
if ($MyInvocation.InvocationName -eq '.') { return }

Log ("watchdog v3 started: state $StateDir, console log $ConsoleLog, poll ${PollSeconds}s, probe timeout " +
     "${ProbeTimeoutSeconds}s x $StrikeLimit strikes, console copies up to ${ConsoleCapMB} MB, dryRun=$DryRun")
if (-not (Test-Path -LiteralPath $ConsoleLog)) {
    Log "note: $ConsoleLog does not exist (yet); set wsl2.debugConsoleLogFile in .wslconfig to keep crash consoles"
}

while ($true) {
    try {
        Invoke-Poll
    } catch {
        Log "error: $($_.Exception.Message)"
    }
    if ($Once) { break }
    Start-Sleep -Seconds $PollSeconds
}
