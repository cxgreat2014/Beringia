# SPDX-License-Identifier: GPL-2.0-only
# wsl-watchdog.ps1 - Beringia WSL watchdog, v3 (Windows PowerShell 5.1+).
#
# Why: a hosted-XNU experiment can wedge the whole WSL2 VM (a CPU stuck in the foreign world with interrupts off
# eventually takes the rest of Linux down). When that happens the evidence has to be kept and the VM restarted, even
# when nobody is watching.
#
# How:
#   * It does NOTHING unless a run is armed. scripts/run/boot.sh writes <StateDir>\run\armed (key=value lines: run_id,
#     instance, run_dir, distro, expires = unix seconds, stop_script) right before it loads the modules; instance N >= 1
#     of two that share the machine (docs/adr/0009-two-instances.md) writes <StateDir>\runN\armed. Every marker is a
#     run of its own. scripts/run/stop.sh removes it; an armed run also expires on its own (BERINGIA_WATCH_MINUTES), and
#     then the watchdog runs its stop_script (an orderly unload, with BERINGIA_INSTANCE set to the run's instance) before
#     disarming, because once the probes stop WSL idles the VM out and would kill a still-running XNU. While nothing is
#     armed the watchdog never runs wsl.exe, so it neither keeps the VM alive nor starts it again after a crash (which
#     would overwrite the console log of the crash).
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
# Console copies: the console log is the whole VM's since WSL first wrote it, gigabytes after a few days (2.8 GB on
# 2026-12-07), so a run directory gets only the run's part: from the log's length at the poll before the run was first
# seen (at most PollSeconds before boot.sh armed it). console.log grows by what the log gained since the last poll,
# appended, never rewritten, and stops with a note line at ConsoleCapMB; an incident's console-<time>.log is the run's
# part when the incident happens, its last ConsoleCapMB if larger (the crash is at the end). Each armed run has its own
# offsets. A log shorter than what was copied has been started again by WSL: the copy goes on from the new log's start,
# with a note line. A run armed before the watchdog started has no known start: its console.log begins at the log's
# length then, and an incident copy is the log's last ConsoleCapMB.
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

# Opens the console log, which the WSL service keeps open for writing. $null if it is missing or cannot be opened.
function Open-Console {
    if (-not $ConsoleLog -or -not (Test-Path -LiteralPath $ConsoleLog -PathType Leaf)) { return $null }
    try {
        return [System.IO.File]::Open($ConsoleLog, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read,
                                      [System.IO.FileShare]'ReadWrite, Delete')
    } catch {
        return $null
    }
}

# The console log's length now; -1 if it is missing.
function Get-ConsoleLength {
    $in = Open-Console
    if (-not $in) { return [int64]-1 }
    try { return [int64]$in.Length } finally { $in.Close() }
}

# Copies the console log's bytes [From, To) into Dst: a new file, or appended to it with -Append. Returns how many
# bytes it copied (fewer if the log is shorter now), -1 on failure.
function Copy-ConsoleRange([string]$Dst, [int64]$From, [int64]$To, [switch]$Append) {
    $in = Open-Console
    if (-not $in) { return [int64]-1 }
    try {
        $mode = if ($Append) { [System.IO.FileMode]::Append } else { [System.IO.FileMode]::Create }
        $out = [System.IO.File]::Open($Dst, $mode, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
        try {
            $null = $in.Seek($From, [System.IO.SeekOrigin]::Begin)
            $buf = New-Object byte[] 1048576
            [int64]$done = 0
            while ($done -lt $To - $From) {
                $n = $in.Read($buf, 0, [int][Math]::Min([int64]$buf.Length, $To - $From - $done))
                if ($n -le 0) { break }
                $out.Write($buf, 0, $n)
                $done += $n
            }
            return $done
        } finally {
            $out.Close()
        }
    } catch {
        return [int64]-1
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

function Save-Incident($arm, [string]$reason, [string]$detail) {
    $ts = Get-Date -Format 'yyyyMMdd-HHmmss'
    $dir = Get-RunDir $arm
    # The run's part of the console log, its last ConsoleCapMB if larger: the crash is at the end.
    $w = $watched[$arm['arm_file']]
    $len = Get-ConsoleLength
    $from = [int64]0
    if ($w -and $w.StartKnown -and $w.Start -le $len) { $from = $w.Start }
    $from = [Math]::Max($from, $len - $ConsoleCap)
    $haveConsole = $false
    if ($len -ge 0) { $haveConsole = (Copy-ConsoleRange (Join-Path $dir "console-$ts.log") $from $len) -ge 0 }
    $summary = @(
        "reason=$reason",
        "time=$(Get-Date -Format o)",
        "run_id=$($arm['run_id'])",
        "instance=$($arm['instance'])",
        "distro=$($arm['distro'])",
        "detail=$detail",
        "console_log_saved=$haveConsole",
        "console_log_bytes=$from-$len of $ConsoleLog",
        "dry_run=$DryRun"
    )
    Set-Content -LiteralPath (Join-Path $dir "incident-$ts.txt") -Value $summary
    if (Test-Path -LiteralPath $LogFile) {
        Get-Content -LiteralPath $LogFile -Tail 80 | Set-Content -LiteralPath (Join-Path $dir "watchdog-$ts.log")
    }
    return $dir
}

# Each watched run, by marker file: its run_id and name, its last heartbeat and its console offsets (New-Watch).
$watched = @{}
# Across polls: the VM's process id(s) when the first of the armed runs was seen, the failed probes in a row, and the
# console log's length at the last poll (-1: no log; $null: no poll yet).
$poll = @{ VmId = ''; Strikes = 0; ConsoleLength = $null }

function Show-Run($arm) {
    if ($arm['instance']) { return "$($arm['run_id']) (instance $($arm['instance']))" }
    return $arm['run_id']
}

# A newly armed run. Start: where its part of the console log begins, -1 if not known (it was armed before the
# watchdog started); Length: the log's length now.
function New-Watch($arm, [int64]$Start, [int64]$Length) {
    $w = [pscustomobject]@{
        RunId = $arm['run_id']; Name = (Show-Run $arm); LastBeat = (Get-Date)
        Start = [Math]::Max($Start, [int64]0); StartKnown = ($Start -ge 0)
        Copied = [Math]::Max($Start, [int64]0)      # the log's offset up to which console.log has it
        Mirrored = [int64]0                         # the bytes of the log in console.log
        Capped = $false
    }
    $mirror = Join-Path (Get-RunDir $arm) 'console.log'
    # A console.log of this run already there (the watchdog restarted) is appended to, within the same cap.
    if (Test-Path -LiteralPath $mirror -PathType Leaf) { $w.Mirrored = [int64](Get-Item -LiteralPath $mirror).Length }
    if (-not $w.StartKnown) {
        $w.Copied = [Math]::Max($Length, [int64]0)
        Add-ConsoleNote $mirror ("the watchdog started while this run was armed: its part of $ConsoleLog before " +
                                 "byte $($w.Copied) is not in this copy")
    }
    return $w
}

# Appends to the run's console.log what the console log gained since the last poll, up to ConsoleCapMB.
function Update-Mirror($arm) {
    $w = $watched[$arm['arm_file']]
    if (-not $w -or $w.Capped) { return }
    $len = Get-ConsoleLength
    if ($len -lt 0) { return }
    $mirror = Join-Path (Get-RunDir $arm) 'console.log'
    if ($len -lt $w.Copied) {
        Add-ConsoleNote $mirror ("$ConsoleLog started again (it has $len bytes, $($w.Copied) were copied): this " +
                                 "copy goes on from its byte 0")
        Log "run $($w.Name): the console log started again ($len bytes, $($w.Copied) copied); copying it from byte 0"
        $w.Start = [int64]0; $w.StartKnown = $true; $w.Copied = [int64]0
    }
    $to = [Math]::Min($len, $w.Copied + [Math]::Max($ConsoleCap - $w.Mirrored, [int64]0))
    if ($to -gt $w.Copied) {
        $n = Copy-ConsoleRange $mirror $w.Copied $to -Append
        if ($n -lt 0) { return }
        $w.Copied += $n
        $w.Mirrored += $n
    }
    if ($w.Mirrored -ge $ConsoleCap -and $len -gt $w.Copied) {
        Add-ConsoleNote $mirror ("console.log stops here, at its cap of $ConsoleCapMB MB: the rest of this run's " +
                                 "console is in $ConsoleLog from byte $($w.Copied); an incident copy " +
                                 "(console-<time>.log) has its last $ConsoleCapMB MB")
        Log "run $($w.Name): console.log reached its cap of $ConsoleCapMB MB; no more is copied into it"
        $w.Capped = $true
    }
}

# One poll: the markers, the console copies, the VM and the probes.
function Invoke-Poll {
    # The console log's length is taken before the markers are read: a run first seen in this poll was armed after
    # the previous poll read them, so after the previous poll took the length.
    $consoleNow = Get-ConsoleLength
    $consoleBefore = $poll.ConsoleLength
    $poll.ConsoleLength = $consoleNow
    $arms = @(Get-ArmFiles | ForEach-Object { Read-Arm $_ } | Where-Object { $_ })
    # Runs whose marker is gone or belongs to a new run now
    foreach ($key in @($watched.Keys)) {
        $a = $arms | Where-Object { $_['arm_file'] -eq $key } | Select-Object -First 1
        if (-not $a -or $a['run_id'] -ne $watched[$key].RunId) {
            Log "run $($watched[$key].Name): disarmed (marker removed)"
            $watched.Remove($key)
        }
    }
    if (-not $arms) {
        $poll.VmId = ''
        $poll.Strikes = 0
    }
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $live = @()
    foreach ($arm in $arms) {
        $name = Show-Run $arm
        if (-not $watched.ContainsKey($arm['arm_file'])) {
            $start = [int64]-1                                          # not known: no poll before this one
            if ($null -ne $consoleBefore) {
                $start = [Math]::Max([int64]$consoleBefore, [int64]0)   # -1: no log then, so all of it is new
                if ($start -gt $consoleNow) { $start = [int64]0 }       # the log started again since
            }
            $watched[$arm['arm_file']] = New-Watch $arm $start $consoleNow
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
            Log "run ${name}: disarmed (expired)"
            $watched.Remove($arm['arm_file'])
        } else {
            Update-Mirror $arm
            $live += $arm
        }
    }
    if ($live) {
        # The VM, not the distro: WSL stops an idle distro after a few seconds while the VM (and the hosted
        # XNU in its kernel) keeps running. vmmemWSL is the VM's memory process; a new id means a new VM. The VM
        # and its answers are every armed run's: an incident is an incident of each.
        $fail = $null
        $vmNow = Get-VmIds
        if (-not $poll.VmId) { $poll.VmId = $vmNow }
        if (-not $vmNow -or $vmNow -ne $poll.VmId) {
            $why = 'WSL VM process gone (guest panic/reset, or shut down by hand)'
            if ($vmNow) { $why = "WSL VM restarted (process $($poll.VmId) -> $vmNow)" }
            foreach ($arm in $live) {
                $dir = Save-Incident $arm 'vm-exited' $why
                Disarm $arm 'vm-exited'
                Log "run $(Show-Run $arm): INCIDENT vm-exited ($why); evidence in $dir"
                $watched.Remove($arm['arm_file'])
            }
            $poll.VmId = ''
            $live = @()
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
                Log "runs ${names}: no answer ($fail), strike $($poll.Strikes)/$StrikeLimit"
                if ($poll.Strikes -ge $StrikeLimit) {
                    $dirs = @($live | ForEach-Object { Save-Incident $_ 'hang' $fail })
                    if ($DryRun) {
                        Log "runs ${names}: INCIDENT hang; DRY RUN, not shutting down; evidence in $($dirs -join ', ')"
                    } else {
                        Log "runs ${names}: INCIDENT hang; evidence in $($dirs -join ', '); running wsl --shutdown --force"
                        $sd = Invoke-Wsl '--shutdown --force' 120
                        Log ("runs ${names}: shutdown " + $(if ($sd.TimedOut) { 'timed out' } else { "exit $($sd.ExitCode)" }))
                    }
                    foreach ($arm in $live) {
                        Disarm $arm 'hang'
                        $watched.Remove($arm['arm_file'])
                    }
                    $poll.Strikes = 0
                    $poll.VmId = ''
                }
            } else {
                if ($poll.Strikes) { Log "runs ${names}: answering again after $($poll.Strikes) strike(s)" }
                $poll.Strikes = 0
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
