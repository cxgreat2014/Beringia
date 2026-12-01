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
#       - mirrors the host-side kernel console log (.wslconfig: wsl2.debugConsoleLogFile) into each run directory,
#       - checks that the WSL VM is alive (its vmmemWSL process, same id as when the run was armed) and that the
#         distro answers (wsl -d <distro> -e true). Not `wsl --list --running`: WSL stops an idle distro after a few
#         seconds while the VM, and the hosted XNU in its kernel, keep running.
#   * Outcomes:
#       - VM process gone or replaced       -> incident "vm-exited" (usually a guest panic; panic=-1 resets the VM)
#       - no answer for StrikeLimit polls   -> incident "hang": evidence saved, then wsl --shutdown --force
#     Both are the VM's, so they are incidents of every armed run: each run directory gets the console log, the watchdog
#     log tail and a summary, then each run is disarmed (armed -> armed.<reason>), so the watchdog never acts twice on
#     the same run; a hung VM is shut down once.
#
# Logging: state changes and incidents only, to $LogFile.
# Testing: -DryRun (never shuts WSL down), -Once (a single poll), -ProbeCommand 'sleep 60' (simulate a hang).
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
    [string]$LogFile = '',
    [switch]$DryRun,
    [switch]$Once
)

$ErrorActionPreference = 'Continue'
if (-not $LogFile) { $LogFile = Join-Path $StateDir 'beringia-watchdog.log' }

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

# Copies a file that another process (the WSL service) keeps open for writing.
function Copy-Shared([string]$Src, [string]$Dst) {
    if (-not $Src -or -not (Test-Path -LiteralPath $Src)) { return $false }
    try {
        $in = [System.IO.File]::Open($Src, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read,
                                     [System.IO.FileShare]'ReadWrite, Delete')
        try {
            $out = [System.IO.File]::Open($Dst, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write,
                                          [System.IO.FileShare]::Read)
            try { $in.CopyTo($out) } finally { $out.Close() }
        } finally { $in.Close() }
        return $true
    } catch {
        return $false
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

function Save-Incident($arm, [string]$reason, [string]$detail) {
    $ts = Get-Date -Format 'yyyyMMdd-HHmmss'
    $dir = Get-RunDir $arm
    $haveConsole = Copy-Shared $ConsoleLog (Join-Path $dir "console-$ts.log")
    $summary = @(
        "reason=$reason",
        "time=$(Get-Date -Format o)",
        "run_id=$($arm['run_id'])",
        "instance=$($arm['instance'])",
        "distro=$($arm['distro'])",
        "detail=$detail",
        "console_log_saved=$haveConsole",
        "dry_run=$DryRun"
    )
    Set-Content -LiteralPath (Join-Path $dir "incident-$ts.txt") -Value $summary
    if (Test-Path -LiteralPath $LogFile) {
        Get-Content -LiteralPath $LogFile -Tail 80 | Set-Content -LiteralPath (Join-Path $dir "watchdog-$ts.log")
    }
    return $dir
}

# Each watched run: its run_id, the console log's size and time when last mirrored, its last heartbeat. By marker file.
$watched = @{}
function Update-Mirror($arm) {
    if (-not (Test-Path -LiteralPath $ConsoleLog)) { return }
    $w = $watched[$arm['arm_file']]
    $f = Get-Item -LiteralPath $ConsoleLog
    $stamp = '{0}/{1}' -f $f.Length, $f.LastWriteTimeUtc.Ticks
    if ($w -and $stamp -eq $w.MirrorStamp) { return }
    if ((Copy-Shared $ConsoleLog (Join-Path (Get-RunDir $arm) 'console.log')) -and $w) { $w.MirrorStamp = $stamp }
}

function Show-Run($arm) {
    if ($arm['instance']) { return "$($arm['run_id']) (instance $($arm['instance']))" }
    return $arm['run_id']
}

Log ("watchdog v3 started: state $StateDir, console log $ConsoleLog, poll ${PollSeconds}s, probe timeout " +
     "${ProbeTimeoutSeconds}s x $StrikeLimit strikes, dryRun=$DryRun")
if (-not (Test-Path -LiteralPath $ConsoleLog)) {
    Log "note: $ConsoleLog does not exist (yet); set wsl2.debugConsoleLogFile in .wslconfig to keep crash consoles"
}

$vmId = ''                # vmmemWSL process id(s) when the first of the armed runs was seen
$strikes = 0

while ($true) {
    try {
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
            $vmId = ''
            $strikes = 0
        }
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $live = @()
        foreach ($arm in $arms) {
            $name = Show-Run $arm
            if (-not $watched.ContainsKey($arm['arm_file'])) {
                $watched[$arm['arm_file']] = [pscustomobject]@{ RunId = $arm['run_id']; Name = $name; MirrorStamp = ''
                                                                LastBeat = (Get-Date) }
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
            if (-not $vmId) { $vmId = $vmNow }
            if (-not $vmNow -or $vmNow -ne $vmId) {
                $why = 'WSL VM process gone (guest panic/reset, or shut down by hand)'
                if ($vmNow) { $why = "WSL VM restarted (process $vmId -> $vmNow)" }
                foreach ($arm in $live) {
                    $dir = Save-Incident $arm 'vm-exited' $why
                    Disarm $arm 'vm-exited'
                    Log "run $(Show-Run $arm): INCIDENT vm-exited ($why); evidence in $dir"
                    $watched.Remove($arm['arm_file'])
                }
                $vmId = ''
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
                    $strikes++
                    Log "runs ${names}: no answer ($fail), strike $strikes/$StrikeLimit"
                    if ($strikes -ge $StrikeLimit) {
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
                        $strikes = 0
                        $vmId = ''
                    }
                } else {
                    if ($strikes) { Log "runs ${names}: answering again after $strikes strike(s)" }
                    $strikes = 0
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
    } catch {
        Log "error: $($_.Exception.Message)"
    }
    if ($Once) { break }
    Start-Sleep -Seconds $PollSeconds
}
