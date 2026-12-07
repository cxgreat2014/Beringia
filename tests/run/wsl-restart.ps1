# SPDX-License-Identifier: GPL-2.0-only
# wsl-restart.ps1 - the WSL restart and its console log rotation, with a fake wsl.exe (Windows PowerShell 5.1+).
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\run\wsl-restart.ps1 [-Keep]
# Dot-sources scripts/run/wsl-restart.ps1 with a scratch log directory, archive and watchdog state, a fake VM
# (Get-VmIds) and a fake wsl.exe (Invoke-Wsl): a restart renames the log to wsl-console-<time>.log and the start makes
# a new one; only then, and only when the restart worked, the rotated files before the newest go to the archive: written
# through, checked by size and by a SHA-256 read past the cache (FILE_FLAG_NO_BUFFERING) before the source goes, and
# kept when that read differs, the archive's drive is missing, a hold file is there, -NoArchive is given or the time
# limit passes; -ArchiveOnly archives without a restart. A log held open as WSL holds it (no FILE_SHARE_DELETE), or a
# run still armed, is not rotated but the restart goes on; -IfDown restarts nothing while the VM runs and skips the
# shutdown when it is down; a VM that a plain shutdown leaves up gets --shutdown --force; a start that makes no new
# log, a VM that stays up and a start that fails are errors. Then the script run as a file, with a fake wsl.exe.
# Exit status 1 if a check fails.
param(
    [string]$Script = (Join-Path $PSScriptRoot '..\..\scripts\run\wsl-restart.ps1'),
    [switch]$Keep
)

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('beringia-restart-test-' +
                                                     [guid]::NewGuid().ToString('N').Substring(0, 8))
$logs = Join-Path $tmp 'logs'
$state = Join-Path $tmp 'state'
$aroot = Join-Path $tmp 'archive-root'
$adir = Join-Path $aroot 'console-logs'
New-Item -ItemType Directory -Path $tmp, $logs, $state, $aroot | Out-Null
$log = Join-Path $logs 'wsl-console.log'
$rlog = Join-Path $state 'wsl-restart.log'
$hold = Join-Path $state 'console-archive.hold'

. $Script -Distro Fake -ConsoleLog $log -ArchiveDir $adir -StateDir $state -LogFile $rlog -VmExitTimeoutSeconds 2 `
          -WatchdogTimeoutSeconds 2 -NewLogTimeoutSeconds 2 -RenameRetries 2
$ErrorActionPreference = 'Stop'

$script:checks = 0
$script:fails = 0
function Check([string]$What, [bool]$Ok) {
    $script:checks++
    if ($Ok) { Write-Host "ok   $What" } else { Write-Host "FAIL $What"; $script:fails++ }
}

# The fake VM and wsl.exe: --shutdown takes the VM down (unless it is stuck; a stuck one goes with --shutdown --force
# if forceWorks), "-d Fake -- true" starts it and, like WSL, opens the console log with OPEN_ALWAYS and appends to it
# (unless the start makes no log, or fails).
$script:vm = '100'
$script:stuck = $false
$script:forceWorks = $false
$script:startMakesLog = $true
$script:startFails = $false
$script:wslCalls = @()
$script:events = @()
function Get-VmIds { return $script:vm }
function Invoke-Wsl([string]$Arguments, [int]$TimeoutSec) {
    $script:wslCalls += $Arguments
    $script:events += "wsl $Arguments"
    if ($Arguments -match '--shutdown') {
        if (-not $script:stuck -or ($script:forceWorks -and $Arguments -match '--force')) { $script:vm = '' }
        return @{ TimedOut = $false; ExitCode = 0; Out = '' }
    }
    if ($Arguments -eq '-d Fake -- true') {
        if ($script:startFails) { return @{ TimedOut = $false; ExitCode = 1; Out = 'no' } }
        $script:vm = '200'
        if ($script:startMakesLog) { Add-Bytes $log "boot of a new VM`n" }
        return @{ TimedOut = $false; ExitCode = 0; Out = '' }
    }
    return @{ TimedOut = $false; ExitCode = 9; Out = "unexpected: $Arguments" }
}
function Add-Bytes([string]$Path, [string]$Text) {
    $f = [System.IO.File]::Open($Path, 'Append', 'Write', 'ReadWrite')
    try { $b = [System.Text.Encoding]::ASCII.GetBytes($Text); $f.Write($b, 0, $b.Length) } finally { $f.Close() }
}
function New-Log([int]$Bytes, [string]$Tag = 'old') {
    $sb = New-Object System.Text.StringBuilder
    $i = 0
    while ($sb.Length -lt $Bytes) { [void]$sb.Append(('{0} console line {1:D7}' -f $Tag, $i)); [void]$sb.Append("`n"); $i++ }
    [System.IO.File]::WriteAllText($log, $sb.ToString())
    return , [System.IO.File]::ReadAllBytes($log)
}
function New-Rotated([string]$Name, [int]$Bytes) {
    $b = New-Log $Bytes $Name
    Move-Item -LiteralPath $log -Destination (Join-Path $logs $Name)
    return , $b
}
$sha = [System.Security.Cryptography.SHA256]::Create()
function Hash([byte[]]$B) { return [BitConverter]::ToString($sha.ComputeHash($B)) }
function HexHash([byte[]]$B) { return ([BitConverter]::ToString($sha.ComputeHash($B)) -replace '-', '') }
function Rotated { return @(Get-ChildItem -LiteralPath $logs -Filter 'wsl-console-*.log' | Sort-Object Name) }
function Archived { if (Test-Path -LiteralPath $adir) { return @(Get-ChildItem -LiteralPath $adir | Sort-Object Name) } return @() }
function Reset-Case {
    Get-ChildItem -LiteralPath $logs | Remove-Item -Force
    if (Test-Path -LiteralPath $aroot) { Get-ChildItem -LiteralPath $aroot | Remove-Item -Recurse -Force }
    else { New-Item -ItemType Directory -Path $aroot | Out-Null }
    Get-ChildItem -LiteralPath $state | Remove-Item -Recurse -Force
    $script:vm = '100'; $script:stuck = $false; $script:forceWorks = $false; $script:startMakesLog = $true
    $script:startFails = $false; $script:wslCalls = @(); $script:events = @()
}
function RLog { if (Test-Path -LiteralPath $rlog) { return (Get-Content -LiteralPath $rlog) -join "`n" } return '' }
# The archive step's own functions, to see when and how they run.
$origCopy = ${function:Copy-File}
$origDisk = ${function:Get-Sha256OnDisk}
${function:Get-Sha256OnDisk} = {
    param([string]$Path, [datetime]$Deadline)
    $script:events += "on-disk read $([System.IO.Path]::GetFileName($Path)) (VM '$($script:vm)')"
    & $origDisk $Path $Deadline
}

try {
    Check 'dot-sourced: the functions, no restart' ((Get-Command Invoke-Restart -ErrorAction SilentlyContinue) -and
                                                    $script:wslCalls.Count -eq 0 -and -not (Test-Path -LiteralPath $rlog))

    # 1. A restart: shutdown, the log renamed with its bytes, a start, a new log.
    $old = New-Log 50000
    $rc = Invoke-Restart
    $r = Rotated
    Check 'rotation: exit 0' ($rc -eq 0)
    Check 'rotation: shutdown, then the start' ($script:wslCalls.Count -eq 2 -and $script:wslCalls[0] -eq '--shutdown' -and
                                                $script:wslCalls[1] -eq '-d Fake -- true')
    Check 'rotation: wsl-console-<yyyyMMdd-HHmmss>.log has the old bytes' ($r.Count -eq 1 -and
        $r[0].Name -match '^wsl-console-\d{8}-\d{6}\.log$' -and
        (Hash ([System.IO.File]::ReadAllBytes($r[0].FullName))) -eq (Hash $old))
    Check 'rotation: wsl-console.log is the new VM''s' ([System.IO.File]::ReadAllText($log) -eq "boot of a new VM`n")
    Check 'rotation: logged' ((RLog) -match 'renamed .*wsl-console\.log \(50\d{3} bytes\) to wsl-console-\d{8}-\d{6}\.log' -and
                              (RLog) -match 'new console log')

    # 2. Older rotated files go to the archive, checked, after WSL is up again; the newest stays.
    Reset-Case
    $a1 = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $a2 = New-Rotated 'wsl-console-20260102-000000.log' 40000
    $old = New-Log 20000
    $rc = Invoke-Restart
    $r = Rotated
    $ar = Archived
    Check 'archive: exit 0, only the newest rotated file stays' ($rc -eq 0 -and $r.Count -eq 1 -and
        (Hash ([System.IO.File]::ReadAllBytes($r[0].FullName))) -eq (Hash $old))
    Check 'archive: the two older ones are in the archive, the same bytes' ($ar.Count -eq 2 -and
        $ar[0].Name -eq 'wsl-console-20260101-000000.log' -and $ar[1].Name -eq 'wsl-console-20260102-000000.log' -and
        (Hash ([System.IO.File]::ReadAllBytes($ar[0].FullName))) -eq (Hash $a1) -and
        (Hash ([System.IO.File]::ReadAllBytes($ar[1].FullName))) -eq (Hash $a2))
    Check 'archive: logged with the hash, read past the cache' ((RLog) -match 'archived wsl-console-20260101-000000\.log .*SHA-256.*on disk')
    $iStart = [array]::IndexOf($script:events, 'wsl -d Fake -- true')
    $iDisk = @(for ($k = 0; $k -lt $script:events.Count; $k++) { if ($script:events[$k] -like 'on-disk read*') { $k } })
    Check 'archive: only after the start, with WSL up (the VM never waits on E:)' ($iStart -ge 0 -and $iDisk.Count -eq 2 -and
        $iDisk[0] -gt $iStart -and $script:events[$iDisk[0]] -match "VM '200'")

    # 3. A copy that differs from its source: the source stays, nothing half-copied is left.
    Reset-Case
    $a1 = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    ${function:Copy-File} = {
        param([string]$From, [string]$To, [datetime]$Deadline)
        & $origCopy $From $To $Deadline
        $f = [System.IO.File]::Open($To, 'Open', 'ReadWrite'); $null = $f.Seek(100, 'Begin'); $f.WriteByte(88); $f.Close()
    }
    try { $rc = Invoke-Restart } finally { ${function:Copy-File} = $origCopy }
    $r = Rotated
    Check 'bad copy: exit 0, the source stays, the archive has nothing' ($rc -eq 0 -and $r.Count -eq 2 -and
        (Hash ([System.IO.File]::ReadAllBytes($r[0].FullName))) -eq (Hash $a1) -and (Archived).Count -eq 0)
    Check 'bad copy: a warning' ((RLog) -match 'warning: .*wsl-console-20260101-000000\.log.*(differs|SHA-256)')

    # 4. The check that lets the source go is the read past the cache: when it differs (the disk has other bytes than
    # the cache), the source stays, even though a cached read of the copy would match.
    Reset-Case
    $a1 = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    $wrapped = ${function:Get-Sha256OnDisk}
    ${function:Get-Sha256OnDisk} = { param([string]$Path, [datetime]$Deadline); $script:events += 'on-disk read (bad)'; return ('0' * 64) }
    try { $rc = Invoke-Restart } finally { ${function:Get-Sha256OnDisk} = $wrapped }
    Check 'on-disk read differs: the source stays, the copy goes' ($rc -eq 0 -and (Rotated).Count -eq 2 -and
        (Archived).Count -eq 0 -and $script:events -contains 'on-disk read (bad)')
    Check 'on-disk read differs: a warning' ((RLog) -match 'warning: .*wsl-console-20260101-000000\.log.*on disk')

    # 5. The read past the cache really opens with FILE_FLAG_NO_BUFFERING, and hashes any length right.
    $flags = 0
    try { $flags = [BeringiaDiskRead]::Flags } catch {}
    Check 'on-disk read: FILE_FLAG_NO_BUFFERING' (($flags -band 0x20000000) -eq 0x20000000)
    $okSizes = $true
    foreach ($n in 0, 1, 511, 4095, 4096, 4097, (4MB + 3), (9MB - 1)) {
        $p = Join-Path $tmp "size-$n.bin"
        $b = New-Object byte[] $n
        (New-Object System.Random $n).NextBytes($b)
        [System.IO.File]::WriteAllBytes($p, $b)
        $got = ''
        try { $got = Get-Sha256OnDisk $p ([datetime]::MaxValue) } catch { Write-Host "  size ${n}: $($_.Exception.Message)" }
        if ($got -ne (HexHash $b)) { $okSizes = $false; Write-Host "  size $n differs" }
        Remove-Item -LiteralPath $p
    }
    Check 'on-disk read: the right SHA-256 for 0, 1, 511, 4095, 4096, 4097, 4 MB+3 and 9 MB-1 bytes' $okSizes

    # 6. The archive's drive is missing (E: not plugged in): the older files stay, no archive is made elsewhere.
    Reset-Case
    Remove-Item -LiteralPath $aroot -Recurse -Force
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    $rc = Invoke-Restart
    Check 'no archive drive: exit 0, both rotated files stay, nothing created' ($rc -eq 0 -and (Rotated).Count -eq 2 -and
        -not (Test-Path -LiteralPath $aroot))
    Check 'no archive drive: a warning' ((RLog) -match 'warning: .*archive-root.*(missing|does not exist)')

    # 7. A hold on the archive (a file the controller sets), -NoArchive, and the time limit: nothing leaves C:.
    Reset-Case
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    Set-Content -LiteralPath $hold -Value 'E: on hold: chkdsk'
    $rc = Invoke-Restart
    Check 'hold file: exit 0, restarted, nothing archived' ($rc -eq 0 -and (Rotated).Count -eq 2 -and (Archived).Count -eq 0 -and
        $script:wslCalls -contains '-d Fake -- true')
    Check 'hold file: logged with its reason' ((RLog) -match 'archiving held .*E: on hold: chkdsk')
    Reset-Case
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    $NoArchive = $true
    try { $rc = Invoke-Restart } finally { $NoArchive = $false }
    Check '-NoArchive: exit 0, restarted, nothing archived' ($rc -eq 0 -and (Rotated).Count -eq 2 -and (Archived).Count -eq 0 -and
        (RLog) -match 'not archiving.*-NoArchive')
    Reset-Case
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Rotated 'wsl-console-20260102-000000.log' 30000
    $null = New-Log 20000
    ${function:Copy-File} = { param([string]$From, [string]$To, [datetime]$Deadline); & $origCopy $From $To $Deadline; Start-Sleep -Seconds 3 }
    $ArchiveSeconds = 2
    try { $rc = Invoke-Restart } finally { ${function:Copy-File} = $origCopy; $ArchiveSeconds = 600 }
    $part = @(Get-ChildItem -LiteralPath $aroot -Recurse -Filter '*.partial')
    Check 'time limit: exit 0, the sources stay, nothing half-copied left' ($rc -eq 0 -and (Rotated).Count -eq 3 -and
        (Archived).Count -eq 0 -and $part.Count -eq 0)
    Check 'time limit: a warning' ((RLog) -match 'warning: .*time limit')

    # 8. -ArchiveOnly: no wsl.exe at all, the older files archived.
    Reset-Case
    $a1 = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Rotated 'wsl-console-20260102-000000.log' 30000
    $rc = -1
    try { $rc = Invoke-ArchiveOnly } catch { Write-Host "  $($_.Exception.Message)" }
    Check '-ArchiveOnly: exit 0, no wsl.exe, the older one archived' ($rc -eq 0 -and $script:wslCalls.Count -eq 0 -and
        (Rotated).Count -eq 1 -and (Archived).Count -eq 1 -and
        (Hash ([System.IO.File]::ReadAllBytes((Archived)[0].FullName))) -eq (Hash $a1))

    # 9. The log is held open as WSL holds it (no FILE_SHARE_DELETE): no rotation, a warning, the restart goes on.
    Reset-Case
    $old = New-Log 20000
    $holder = [System.IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
    try { $rc = Invoke-Restart } finally { $holder.Close() }
    $now = [System.IO.File]::ReadAllBytes($log)
    Check 'in use: exit 0, not rotated, started' ($rc -eq 0 -and (Rotated).Count -eq 0 -and
                                                 $script:wslCalls -contains '-d Fake -- true')
    Check 'in use: the log kept its bytes and WSL appended' ($now.Length -gt $old.Length -and
        (Hash ([byte[]]$now[0..($old.Length - 1)])) -eq (Hash $old))
    Check 'in use: a warning' ((RLog) -match 'warning: could not rename')

    # 10. A run still armed after the wait (the watchdog has not saved its part yet): no rotation, a warning.
    Reset-Case
    $null = New-Log 20000
    New-Item -ItemType Directory -Path (Join-Path $state 'run1') | Out-Null
    Set-Content -LiteralPath (Join-Path $state 'run1\armed') -Value 'run_id=X'
    $rc = Invoke-Restart
    Check 'armed: exit 0, not rotated' ($rc -eq 0 -and (Rotated).Count -eq 0)
    Check 'armed: a warning naming the marker' ((RLog) -match 'warning: .*armed')

    # 11. The start makes no new log: an error with the state, and no archiving.
    Reset-Case
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    $script:startMakesLog = $false
    $rc = Invoke-Restart
    Check 'no new log: exit 3, nothing archived' ($rc -eq 3 -and (Archived).Count -eq 0)
    Check 'no new log: an error that says where things are' ((RLog) -match 'error: WSL did not create' -and
        (RLog) -match 'wsl-console-\d{8}-\d{6}\.log')

    # 12. A plain shutdown leaves the VM up: --shutdown --force; if that does not help either: an error, no start.
    Reset-Case
    $null = New-Log 20000
    $script:stuck = $true; $script:forceWorks = $true
    $rc = Invoke-Restart
    Check 'plain shutdown not enough: --shutdown --force, then rotated and started' ($rc -eq 0 -and
        $script:wslCalls[0] -eq '--shutdown' -and $script:wslCalls[1] -eq '--shutdown --force' -and (Rotated).Count -eq 1)
    Reset-Case
    $null = New-Log 20000
    $script:stuck = $true
    $rc = Invoke-Restart
    Check 'stuck VM: exit 1, not rotated, not started' ($rc -eq 1 -and (Rotated).Count -eq 0 -and
        $script:wslCalls -contains '--shutdown --force' -and -not ($script:wslCalls -contains '-d Fake -- true'))

    # 13. The start fails: exit 2, and no archiving.
    Reset-Case
    $null = New-Rotated 'wsl-console-20260101-000000.log' 30000
    $null = New-Log 20000
    $script:startFails = $true
    $rc = Invoke-Restart
    Check 'failed start: exit 2, nothing archived' ($rc -eq 2 -and (Archived).Count -eq 0)

    # 14. No log yet: nothing to rotate; the new log is checked all the same.
    Reset-Case
    $rc = Invoke-Restart
    Check 'no log before: exit 0, nothing rotated, a new log' ($rc -eq 0 -and (Rotated).Count -eq 0 -and
                                                              (Test-Path -LiteralPath $log))

    # 15. -Force (a wedged VM): --shutdown --force at once, then the same rotation and start.
    Reset-Case
    $old = New-Log 20000
    $Force = $true
    try { $rc = Invoke-Restart } finally { $Force = $false }
    Check '-Force: --shutdown --force, rotated, started' ($rc -eq 0 -and $script:wslCalls[0] -eq '--shutdown --force' -and
        (Rotated).Count -eq 1 -and $script:wslCalls -contains '-d Fake -- true')

    # 16. -IfDown (runq-service, after WSL went down): while the VM runs nothing is done; when it is down, no shutdown,
    # the rotation and the start.
    Reset-Case
    $null = New-Log 20000
    $IfDown = $true
    try { $rc = Invoke-Restart } finally { $IfDown = $false }
    Check '-IfDown, VM up: exit 0, no wsl.exe, not rotated' ($rc -eq 0 -and $script:wslCalls.Count -eq 0 -and (Rotated).Count -eq 0 -and
        (RLog) -match 'runs .*-IfDown')
    Reset-Case
    $old = New-Log 20000
    $script:vm = ''
    $IfDown = $true
    try { $rc = Invoke-Restart } finally { $IfDown = $false }
    Check '-IfDown, VM down: no shutdown, rotated, started' ($rc -eq 0 -and -not ($script:wslCalls -match 'shutdown') -and
        (Rotated).Count -eq 1 -and $script:wslCalls -contains '-d Fake -- true' -and
        (Hash ([System.IO.File]::ReadAllBytes((Rotated)[0].FullName))) -eq (Hash $old))

    # 17. Run as a file, as runq-service and agents run it, with a fake wsl.exe (a .cmd) and no VM process.
    Reset-Case
    $old = New-Log 20000
    $fake = Join-Path $tmp 'fake-wsl.cmd'
    Set-Content -LiteralPath $fake -Encoding ASCII -Value @(
        '@echo off',
        'echo %*>> "%~dp0wsl-calls.txt"',
        'if "%1"=="-d" echo boot of a new VM>> "%BERINGIA_FAKE_LOG%"',
        'exit /b 0')
    $env:BERINGIA_FAKE_LOG = $log
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Script -Distro Fake -ConsoleLog $log -ArchiveDir $adir `
        -StateDir $state -LogFile $rlog -Wsl $fake -VmProcess 'beringia-no-such-process' -NewLogTimeoutSeconds 5 | Out-Null
    $rc = $LASTEXITCODE
    $calls = @(Get-Content -LiteralPath (Join-Path $tmp 'wsl-calls.txt') -ErrorAction SilentlyContinue)
    Check 'as a file: exit 0, rotated, a new log' ($rc -eq 0 -and (Rotated).Count -eq 1 -and
        (Hash ([System.IO.File]::ReadAllBytes((Rotated)[0].FullName))) -eq (Hash $old) -and
        ([System.IO.File]::ReadAllText($log)).StartsWith('boot of a new VM'))
    Check 'as a file: wsl.exe got --shutdown, then -d Fake -- true' ($calls.Count -eq 2 -and $calls[0].Trim() -eq '--shutdown' -and
                                                                    $calls[1].Trim() -eq '-d Fake -- true')
    $a1 = New-Rotated 'wsl-console-20260101-000000.log' 30000
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Script -ArchiveOnly -ConsoleLog $log -ArchiveDir $adir `
        -StateDir $state -LogFile $rlog -Wsl $fake -VmProcess 'beringia-no-such-process' -NewLogTimeoutSeconds 5 | Out-Null
    $rc = $LASTEXITCODE
    $calls2 = @(Get-Content -LiteralPath (Join-Path $tmp 'wsl-calls.txt') -ErrorAction SilentlyContinue)
    Check 'as a file, -ArchiveOnly: exit 0, the older one archived, no wsl.exe' ($rc -eq 0 -and $calls2.Count -eq 2 -and
        (Archived).Count -eq 1 -and (Hash ([System.IO.File]::ReadAllBytes((Archived)[0].FullName))) -eq (Hash $a1))
} catch {
    Write-Host "FAIL exception: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
    $script:fails++
} finally {
    if ($Keep) { Write-Host "kept $tmp" }
    else { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}

Write-Host "$($script:checks) checks, $($script:fails) failed"
if ($script:fails) { exit 1 }
exit 0
