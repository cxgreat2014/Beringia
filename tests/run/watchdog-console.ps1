# SPDX-License-Identifier: GPL-2.0-only
# watchdog-console.ps1 - the watchdog's console copies on a fake console log (Windows PowerShell 5.1+).
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\run\watchdog-console.ps1 [-Keep]
# Dot-sources scripts/run/wsl-watchdog.ps1 with a scratch -StateDir, a fake console log kept open for writing (as WSL
# keeps the real one), a fake VM (Get-VmIds) and no wsl.exe (Invoke-Wsl), and drives its polls (Invoke-Poll): a run's
# console.log is the log from the last poll before it was armed, appended per poll and never rewritten, and stops at
# the cap with a note; two armed runs keep their own offsets; an incident copy is the run's part, its last cap bytes if
# larger, and keeps where a hang began; a log that is rotated (renamed away by scripts/run/wsl-restart.ps1, and a new
# one made, even one already longer than what was copied) is followed from its byte 0; a log that cannot be opened for
# a while or shrinks during a copy, and a write that fails half-way, lose and repeat nothing; a restarted watchdog goes
# on from the saved offsets, and a run armed before it started gets console-before.log; a capped run that ends in order
# gets console-tail.log; a run armed on a log already full of other runs gets none of their bytes in any copy, and no
# copy passes the cap. Exit status 1 if a check fails.
param(
    [string]$Watchdog = (Join-Path $PSScriptRoot '..\..\scripts\run\wsl-watchdog.ps1'),
    [switch]$Keep
)

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('beringia-watchdog-test-' +
                                                     [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $tmp | Out-Null
$log = Join-Path $tmp 'wsl-console.log'
$wdlog = Join-Path $tmp 'watchdog.log'
$cap = 1MB

. $Watchdog -StateDir $tmp -ConsoleLog $log -LogFile $wdlog -ConsoleCapMB 1 -StrikeLimit 3 -DryRun -Once
$ErrorActionPreference = 'Stop'

$script:checks = 0
$script:fails = 0
function Check([string]$What, [bool]$Ok) {
    $script:checks++
    if ($Ok) { Write-Host "ok   $What" } else { Write-Host "FAIL $What"; $script:fails++ }
}

# The fake VM and wsl.exe.
$script:vm = '100'
$script:probeFails = $false
$script:wslCalls = @()
function Get-VmIds { return $script:vm }
function Invoke-Wsl([string]$Arguments, [int]$TimeoutSec) {
    $script:wslCalls += $Arguments
    if ($script:probeFails) { return @{ TimedOut = $true; ExitCode = -1; Out = '' } }
    return @{ TimedOut = $false; ExitCode = 0; Out = '' }
}

# The fake console log, open for writing the whole time.
$script:writer = [System.IO.File]::Open($log, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write,
                                        [System.IO.FileShare]'ReadWrite, Delete')
function Grow([string]$Tag, [int]$Bytes) {
    $sb = New-Object System.Text.StringBuilder
    $i = 0
    while ($sb.Length -lt $Bytes) {
        [void]$sb.Append(('{0} line {1:D7} ................................................' -f $Tag, $i))
        [void]$sb.Append("`n")
        $i++
    }
    $b = [System.Text.Encoding]::ASCII.GetBytes($sb.ToString())
    $script:writer.Write($b, 0, $b.Length)
    $script:writer.Flush()
}
# A rotation, as scripts/run/wsl-restart.ps1 and WSL do it: the log renamed away while the VM is down, and a new one
# made at the next start.
$script:rotations = 0
function Rotate-Log {
    $script:writer.Close()
    $script:rotations++
    Move-Item -LiteralPath $log -Destination (Join-Path $tmp ('wsl-console-rotated-{0}.log' -f $script:rotations))
    $script:writer = [System.IO.File]::Open($log, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write,
                                            [System.IO.FileShare]'ReadWrite, Delete')
}
function Len { return [int64]$script:writer.Length }

function Read-Log([int64]$From, [int64]$To) {
    $f = [System.IO.File]::Open($log, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read,
                                [System.IO.FileShare]'ReadWrite, Delete')
    try {
        $null = $f.Seek($From, [System.IO.SeekOrigin]::Begin)
        $b = New-Object byte[] ($To - $From)
        $n = 0
        while ($n -lt $b.Length) {
            $r = $f.Read($b, $n, $b.Length - $n)
            if ($r -le 0) { break }
            $n += $r
        }
        return , $b
    } finally { $f.Close() }
}
function Part([byte[]]$B, [int64]$From, [int64]$Count) {
    $r = New-Object byte[] $Count
    [Array]::Copy($B, $From, $r, 0, $Count)
    return , $r
}
function Join-Bytes([byte[]]$A, [byte[]]$B) {
    $r = New-Object byte[] ($A.Length + $B.Length)
    [Array]::Copy($A, 0, $r, 0, $A.Length)
    [Array]::Copy($B, 0, $r, $A.Length, $B.Length)
    return , $r
}
$sha = [System.Security.Cryptography.SHA256]::Create()
function Same([byte[]]$A, [byte[]]$B) {
    return ($A.Length -eq $B.Length) -and
           ([BitConverter]::ToString($sha.ComputeHash($A)) -eq [BitConverter]::ToString($sha.ComputeHash($B)))
}
function Text([byte[]]$B) { return [System.Text.Encoding]::UTF8.GetString($B) }

function Arm([string]$Slot, [string]$Id, [string]$Instance, [int]$ExpiresIn = 3600) {
    $rd = Join-Path $tmp "runs\$Id"
    New-Item -ItemType Directory -Force -Path $rd, (Join-Path $tmp $Slot) | Out-Null
    $exp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() + $ExpiresIn
    Set-Content -LiteralPath (Join-Path $tmp "$Slot\armed") -Value @("run_id=$Id", "instance=$Instance",
        "run_dir=$rd", 'distro=Fake', "expires=$exp", 'stop_script=/bin/false')
    return $rd
}
function Mirror([string]$Rd) { return , [System.IO.File]::ReadAllBytes((Join-Path $Rd 'console.log')) }
function Incident([string]$Rd) {
    $c = @(Get-ChildItem -LiteralPath $Rd -Filter 'console-*.log' |
           Where-Object { $_.Name -match '^console-\d{8}-\d{6}\.log$' })
    $i = @(Get-ChildItem -LiteralPath $Rd -Filter 'incident-*.txt')
    if ($c.Count -ne 1 -or $i.Count -ne 1) { return $null }
    return @{ Console = [System.IO.File]::ReadAllBytes($c[0].FullName)
              Summary = (Get-Content -LiteralPath $i[0].FullName) }
}
function WdLog { if (Test-Path -LiteralPath $wdlog) { return (Get-Content -LiteralPath $wdlog) -join "`n" } return '' }
function Unarm([string]$Slot) { Remove-Item -LiteralPath (Join-Path $tmp "$Slot\armed") -Force }
function StateFile([string]$Slot) { return (Join-Path $tmp "$Slot\watchdog.state") }
function WatchOf([string]$Id) { return @($watched.Values | Where-Object { $_.RunId -eq $Id })[0] }
function Restart-Watchdog { $watched.Clear(); $poll.ConsoleLength = $null; $poll.Strikes = 0; $poll.StrikeFrom = -1 }
# A handle that denies reading the log to others, as a scanner or a backup can for a while.
function Block-Log { $script:blocker = [System.IO.File]::Open($log, 'Open', 'Read', 'Write') }
function Unblock-Log { $script:blocker.Close() }

# Console copies are opened through Open-Copy: shrink the log as a copy starts, or make the next write fail half-way.
Add-Type -TypeDefinition @'
using System;
using System.IO;
public class BeringiaFailAfterStream : Stream {
    private readonly FileStream inner;
    private long left;
    public BeringiaFailAfterStream(FileStream inner, long limit) { this.inner = inner; this.left = limit; }
    public override bool CanRead { get { return false; } }
    public override bool CanSeek { get { return false; } }
    public override bool CanWrite { get { return true; } }
    public override long Length { get { return inner.Length; } }
    public override long Position { get { return inner.Position; } set { throw new NotSupportedException(); } }
    public override void Flush() { inner.Flush(); }
    public override int Read(byte[] buffer, int offset, int count) { throw new NotSupportedException(); }
    public override long Seek(long offset, SeekOrigin origin) { throw new NotSupportedException(); }
    public override void SetLength(long value) { throw new NotSupportedException(); }
    public override void Write(byte[] buffer, int offset, int count) {
        if (count > left) {
            inner.Write(buffer, offset, (int)left);
            inner.Flush();
            left = 0;
            throw new IOException("There is not enough space on the disk.");
        }
        inner.Write(buffer, offset, count);
        left -= count;
    }
    protected override void Dispose(bool disposing) { if (disposing) inner.Dispose(); base.Dispose(disposing); }
}
'@
$script:shrinkTo = -1
$script:failAfter = -1
function Open-Copy([string]$Dst, [System.IO.FileMode]$Mode) {
    if ($script:shrinkTo -ge 0) { $script:writer.SetLength($script:shrinkTo); $script:shrinkTo = -1 }
    $f = [System.IO.File]::Open($Dst, $Mode, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
    if ($script:failAfter -ge 0) {
        $f = New-Object BeringiaFailAfterStream $f, ([int64]$script:failAfter)
        $script:failAfter = -1
    }
    return $f
}

try {
    Check 'dot-sourced: the functions, no loop' ((Get-Command Invoke-Poll -ErrorAction SilentlyContinue) -and
                                                 -not (Test-Path -LiteralPath $wdlog))

    # 1. Nothing armed: the watchdog only notes the log's length.
    Grow 'pre' 300000
    Invoke-Poll
    $p0 = Len
    Check 'idle poll: the length is noted' ($poll.ConsoleLength -eq $p0)

    # 2. Run A is armed after that poll: its console.log is the log from that poll's length on.
    Grow 'gap' 5000
    $a = Arm 'run' 'A' '0'
    Grow 'A' 100000
    Invoke-Poll
    $m = Mirror $a
    Check 'A: console.log = the log from the previous poll on' (Same $m (Read-Log $p0 (Len)))
    Check 'A: nothing from before the previous poll' (-not (Text $m).Contains('pre line') -and
                                                      (Text $m).StartsWith('gap line'))

    # 3. Appended, not rewritten: a byte changed in console.log stays.
    $f = [System.IO.File]::Open((Join-Path $a 'console.log'), 'Open', 'ReadWrite', 'ReadWrite')
    $orig = $f.ReadByte(); $null = $f.Seek(0, 'Begin'); $f.WriteByte(90); $f.Close()
    $before = $m.Length
    Grow 'A2' 50000
    Invoke-Poll
    $m = Mirror $a
    $want = Read-Log $p0 (Len)
    Check 'A: the next poll appends only the new bytes' ($m[0] -eq 90 -and $m.Length -eq $want.Length -and
        (Same (Part $m 1 ($m.Length - 1)) (Part $want 1 ($want.Length - 1))) -and $m.Length -gt $before)
    $f = [System.IO.File]::Open((Join-Path $a 'console.log'), 'Open', 'ReadWrite', 'ReadWrite')
    $f.WriteByte($orig); $f.Close()

    # 4. Run B (instance 1) is armed while A goes: its own start.
    $p3 = Len
    $b = Arm 'run1' 'B' '1'
    Grow 'B' 80000
    Invoke-Poll
    Check 'B: console.log = the log from its own start' (Same (Mirror $b) (Read-Log $p3 (Len)))
    Check 'A: still the log from its start' (Same (Mirror $a) (Read-Log $p0 (Len)))
    $starts = @($watched.Values | ForEach-Object { $_.Start } | Sort-Object)
    Check "two runs, two starts ($($starts -join ', '))" ($starts.Count -eq 2 -and $starts[0] -eq $p0 -and
                                                          $starts[1] -eq $p3)

    # 5. The cap: console.log stops at 1 MB with one note line.
    Grow 'big' 1100000
    Invoke-Poll
    foreach ($r in @(@{ Dir = $a; Start = $p0; Name = 'A' }, @{ Dir = $b; Start = $p3; Name = 'B' })) {
        $m = Mirror $r.Dir
        $note = Text (Part $m $cap ($m.Length - $cap))
        Check "$($r.Name): console.log = the first 1 MB of its part, then the note" (
            (Same (Part $m 0 $cap) (Read-Log $r.Start ($r.Start + $cap))) -and
            $note -match '^\n?beringia-watchdog: console\.log stops here, at its cap of 1 MB' -and
            $m.Length -lt $cap + 1024)
    }
    $sizeA = (Mirror $a).Length
    Grow 'more' 10000
    Invoke-Poll
    Check 'A: nothing more after the cap' ((Mirror $a).Length -eq $sizeA)
    Check 'watchdog log: the cap, once per run' (([regex]::Matches((WdLog), 'reached its cap')).Count -eq 2)

    # 6. VM exited: each run gets the last 1 MB of its part.
    Grow 'crash' 20000
    Grow 'PANIC' 100
    $script:vm = '101'
    Invoke-Poll
    $end = Len
    foreach ($r in @(@{ Dir = $a; Name = 'A' }, @{ Dir = $b; Name = 'B' })) {
        $inc = Incident $r.Dir
        Check "$($r.Name): vm-exited incident, console copy = the last 1 MB" ($inc -and
            (Same $inc.Console (Read-Log ($end - $cap) $end)) -and (Text $inc.Console).Contains('PANIC line') -and
            ($inc.Summary -contains 'console_log_saved=True') -and
            (Test-Path -LiteralPath (Join-Path $r.Dir 'armed.vm-exited')))
    }
    Check 'no run watched after the incident' ($watched.Count -eq 0)

    # 7. A run whose part is below the cap, then a hang (DRY RUN): the copy is the whole part.
    Invoke-Poll
    $p8 = Len
    Grow 'gap2' 1000
    $c = Arm 'run' 'C' '0'
    Grow 'C' 30000
    Invoke-Poll
    $script:probeFails = $true
    Grow 'C2' 1000
    Invoke-Poll; Invoke-Poll; Invoke-Poll
    $script:probeFails = $false
    $end = Len
    $inc = Incident $c
    Check 'C: hang incident, console copy = its whole part' ($inc -and (Same $inc.Console (Read-Log $p8 $end)) -and
        ($inc.Summary -contains "console_log_bytes=$p8-$end of $log") -and
        (Test-Path -LiteralPath (Join-Path $c 'armed.hang')))
    Check 'C: console.log = its whole part' (Same (Mirror $c) (Read-Log $p8 $end))
    Check 'hang: three strikes, no shutdown in a dry run' ((WdLog) -match 'strike 3/3' -and
        (WdLog) -match 'INCIDENT hang; DRY RUN' -and -not ($script:wslCalls -match 'shutdown'))

    # 8. The log is rotated: the copy goes on from the new log's byte 0, after a note.
    Invoke-Poll
    $p13 = Len
    $d = Arm 'run' 'D' '0'
    Grow 'D' 20000
    Invoke-Poll
    $old = Read-Log $p13 (Len)
    Rotate-Log
    Grow 'new' 8000
    Invoke-Poll
    $m = Mirror $d
    $tail = Part $m $old.Length ($m.Length - $old.Length)
    $nl = (Text $tail).IndexOf("`n")
    Check 'D: the old part, a note, then the new log from byte 0' ((Same (Part $m 0 $old.Length) $old) -and
        (Text $tail).StartsWith('beringia-watchdog: ') -and (Text $tail).Contains('is a new file') -and
        (Same (Part $tail ($nl + 1) ($tail.Length - $nl - 1)) (Read-Log 0 (Len))))
    Check 'watchdog log: the new log' ((WdLog) -match 'the console log is a new file')
    Grow 'new2' 500
    $script:vm = '102'
    Invoke-Poll
    $inc = Incident $d
    Check 'D: incident copy = the new log from byte 0' ($inc -and (Same $inc.Console (Read-Log 0 (Len))))

    # 9. A run armed before the watchdog started: a note, then the log from then on; an incident: the last 1 MB.
    Grow 'pre3' 1200000
    $e = Arm 'run' 'E' '0'
    Restart-Watchdog
    Invoke-Poll
    $p17 = Len
    $m = Mirror $e
    Check 'E: only a note' ((Text $m) -match '^beringia-watchdog: the watchdog started while this run was armed' -and
        $m.Length -lt 1024)
    Check 'E: console-before.log = the log''s last 1 MB then' (
        Same ([System.IO.File]::ReadAllBytes((Join-Path $e 'console-before.log'))) (Read-Log ($p17 - $cap) $p17))
    $noteLen = $m.Length
    Grow 'E' 7000
    Invoke-Poll
    $m = Mirror $e
    Check 'E: then the log from that poll on' (Same (Part $m $noteLen ($m.Length - $noteLen)) (Read-Log $p17 (Len)))
    $script:vm = '103'
    Invoke-Poll
    $end = Len
    $inc = Incident $e
    Check 'E: incident copy = the log''s last 1 MB' ($inc -and (Same $inc.Console (Read-Log ($end - $cap) $end)))

    # 10. An expired run (DRY RUN): copied, then disarmed.
    Invoke-Poll
    $p20 = Len
    $g = Arm 'run' 'G' '0' -ExpiresIn -5
    Grow 'G' 3000
    Invoke-Poll
    Check 'G: expired, its part copied and disarmed' ((Same (Mirror $g) (Read-Log $p20 (Len))) -and
        (Test-Path -LiteralPath (Join-Path $g 'armed.expired')) -and $watched.Count -eq 0 -and
        -not (Test-Path -LiteralPath (StateFile 'run')))

    # 11. The log cannot be opened on an idle poll: the last length read stays, and is the next run's start.
    Invoke-Poll
    $good = Len
    Grow 'S1Agap' 2000
    Block-Log
    Invoke-Poll
    Unblock-Log
    Check 'S1a: an unreadable poll keeps the last length' ($poll.ConsoleLength -eq $good)
    $r = Arm 'run' 'S1A' '0'
    Grow 'S1ARUN' 20000
    Invoke-Poll
    Check 'S1a: the run starts at the last length read' ((WatchOf 'S1A').Start -eq $good -and
        (Same (Mirror $r) (Read-Log $good (Len))))
    Unarm 'run'
    Invoke-Poll
    Check 'S1a: an orderly end forgets the saved offsets' (-not (Test-Path -LiteralPath (StateFile 'run')))

    # 12. The log cannot be opened on the poll that first sees a run: its start is still the last length read, never 0.
    Invoke-Poll
    $good = Len
    $r = Arm 'run' 'S1B' '0'
    Grow 'S1BRUN' 20000
    Block-Log
    Invoke-Poll
    Unblock-Log
    Check 'S1b: the start is the last length read' ((WatchOf 'S1B').Start -eq $good)
    Invoke-Poll
    Check 'S1b: console.log = the log from there, at the next poll' (Same (Mirror $r) (Read-Log $good (Len)))
    Unarm 'run'
    Invoke-Poll

    # 13. The log is rotated and the new one is already longer than what was copied: known by its last 4 KB, not its size.
    Rotate-Log
    Grow 'pre2' 2000
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'S2' '0'
    Grow 'S2OLD' 3000
    Invoke-Poll
    $old = Read-Log $p (Len)
    Rotate-Log
    Grow 'S2NEWHEAD' 6000
    Grow 'S2NEWTAIL' 3000
    Check 'S2: the new log is longer than what was copied' ((Len) -gt (WatchOf 'S2').Copied)
    Invoke-Poll
    $m = Mirror $r
    $tail = Part $m $old.Length ($m.Length - $old.Length)
    $nl = (Text $tail).IndexOf("`n")
    Check 'S2: the old part, a note, then the new log from byte 0' ((Same (Part $m 0 $old.Length) $old) -and
        (Text $tail).StartsWith('beringia-watchdog: ') -and (Text $tail).Contains('is a new file') -and
        (Same (Part $tail ($nl + 1) ($tail.Length - $nl - 1)) (Read-Log 0 (Len))))
    $script:vm = '104'
    Invoke-Poll
    $inc = Incident $r
    Check 'S2: incident copy = the new log from byte 0' ($inc -and (Same $inc.Console (Read-Log 0 (Len))) -and
        ($inc.Summary -contains "console_log_part=0-$(Len) of $log"))

    # 14. The watchdog restarts after the VM was reset during a run: the saved offsets and VM make it an incident with
    # the crash's lines.
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'S4' '0'
    Grow 'S4RUN' 20000
    Invoke-Poll
    $st = if (Test-Path -LiteralPath (StateFile 'run')) { Get-Content -LiteralPath (StateFile 'run') } else { @() }
    Check 'S4: the offsets and the VM are saved next to the marker' (($st -contains 'run_id=S4') -and
        ($st -contains "start=$p") -and ($st -contains 'vm_id=104'))
    Grow 'S4CRASHTAIL' 3000
    $script:vm = '105'
    Grow 'S4NEWVM' 2000
    Restart-Watchdog
    Invoke-Poll
    $inc = Incident $r
    Check 'S4: a vm-exited incident with the crash''s lines' ($inc -and (Same $inc.Console (Read-Log $p (Len))) -and
        (Text $inc.Console).Contains('S4CRASHTAIL line 0000000') -and
        (Test-Path -LiteralPath (Join-Path $r 'armed.vm-exited')) -and $watched.Count -eq 0 -and
        -not (Test-Path -LiteralPath (StateFile 'run')))
    Check 'watchdog log: watched again from the saved offsets' ((WdLog) -match 'run S4 \(instance 0\): watched again')

    # 15. The log shrinks while a copy goes: what was copied counts, nothing twice, nothing lost.
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'SH' '0'
    Grow 'SH1' 30000
    Invoke-Poll
    $l1 = Len
    Grow 'SH2' 30000
    $script:shrinkTo = $l1 + 10000
    Invoke-Poll
    Check 'shrink: only the bytes still there are copied' ((WatchOf 'SH').Copied -eq $l1 + 10000 -and
        (Same (Mirror $r) (Read-Log $p ($l1 + 10000))))
    Grow 'SH3' 5000
    Invoke-Poll
    Check 'shrink: the next poll goes on from there' (Same (Mirror $r) (Read-Log $p (Len)))
    $before = (Mirror $r).Length
    Grow 'SH4' 30000
    $script:shrinkTo = 0
    Invoke-Poll
    Check 'shrink to nothing: nothing copied' ((Mirror $r).Length -eq $before)
    Grow 'SHNEW' 4000
    Invoke-Poll
    $m = Mirror $r
    $tail = Part $m $before ($m.Length - $before)
    $nl = (Text $tail).IndexOf("`n")
    Check 'shrink to nothing: then a note and the new log from byte 0' ((Text $tail).Contains('is a new file') -and
        (Same (Part $tail ($nl + 1) ($tail.Length - $nl - 1)) (Read-Log 0 (Len))))
    Unarm 'run'
    Invoke-Poll

    # 16. A write fails half-way (a full disk): the bytes that reached console.log count, none is copied twice.
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'PW' '0'
    Grow 'PW1' 20000
    Invoke-Poll
    $before = (Mirror $r).Length
    $copied = (WatchOf 'PW').Copied
    Grow 'PW2' 300000
    $script:failAfter = 100000
    Invoke-Poll
    Check 'partial write: the 100000 bytes written count' ((Mirror $r).Length -eq $before + 100000 -and
        (WatchOf 'PW').Copied -eq $copied + 100000)
    Invoke-Poll
    Check 'partial write: the next poll copies the rest once' (Same (Mirror $r) (Read-Log $p (Len)))
    Unarm 'run'
    Invoke-Poll

    # 17. A hang that goes on printing past the cap: the copy keeps where it began, and its end.
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'HS' '0'
    Grow 'HSRUN' 1100000
    $onset = Len
    Invoke-Poll
    Grow 'HSONSET' 2000
    $script:probeFails = $true
    Grow 'HSSPAM1' 500000
    Invoke-Poll
    Grow 'HSSPAM2' 500000
    Invoke-Poll
    Grow 'HSSPAM3' 500000
    Invoke-Poll
    $script:probeFails = $false
    $end = Len
    $inc = Incident $r
    $half = $cap / 2
    $h0 = [Math]::Max($p, $onset - $cap / 4)
    $c = if ($inc) { $inc.Console } else { [byte[]]@() }
    Check 'hang past the cap: half a cap from a quarter before the last answer, a note, the end' ($inc -and
        $c.Length -lt $cap + 1024 -and (Same (Part $c 0 $half) (Read-Log $h0 ($h0 + $half))) -and
        (Same (Part $c ($c.Length - $half) $half) (Read-Log ($end - $half) $end)) -and
        (Text $c).Contains('HSONSET line 0000000') -and (Text $c).Contains('are left out here') -and
        ($inc.Summary -contains "console_log_bytes=$h0-$($h0 + $half),$($end - $half)-$end of $log"))

    # 18. A run past the cap that ends in order: console-tail.log has the end console.log lacks.
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'OE' '0'
    Grow 'OERUN' 1100000
    Invoke-Poll
    $copied = (WatchOf 'OE').Copied
    Grow 'OEEND' 3000
    Invoke-Poll
    Unarm 'run'
    Invoke-Poll
    $end = Len
    $tl = Join-Path $r 'console-tail.log'
    Check 'orderly end past the cap: console-tail.log' ((Test-Path -LiteralPath $tl) -and
        (Same ([System.IO.File]::ReadAllBytes($tl)) (Read-Log ([Math]::Max($copied, $end - $cap)) $end)) -and
        ([System.IO.File]::ReadAllText($tl)).Contains('OEEND line 0000000') -and
        -not (Test-Path -LiteralPath (StateFile 'run')))

    # 19. The invariant: a run armed on a log that already holds a lot (other runs, their begin markers) gets none of
    # it in any copy (console.log, an incident's, console-tail.log), and no copy passes the cap. Its part begins at the
    # last poll before the arm: at most a poll before it.
    Invoke-Poll
    Grow 'beringia: run 20261126-100000 begins; OLDRUN' 1500000
    Grow 'beringia: run 20261201-100000 begins; OLDRUN' 1500000
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'INV' '0'
    Grow 'INVRUN' 1300000
    Invoke-Poll
    Grow 'INVEND' 3000
    Invoke-Poll
    Unarm 'run'
    Invoke-Poll
    $m = Mirror $r
    $tl = [System.IO.File]::ReadAllBytes((Join-Path $r 'console-tail.log'))
    Check 'invariant: console.log has no byte from before its part, and stops at the cap' (
        -not (Text $m).Contains('OLDRUN') -and $m.Length -le $cap + 1024 -and
        (Same (Part $m 0 $cap) (Read-Log $p ($p + $cap))))
    Check 'invariant: console-tail.log has no byte from before the part, and is at most the cap' (
        -not (Text $tl).Contains('OLDRUN') -and $tl.Length -le $cap -and (Text $tl).Contains('INVEND line 0000000'))
    Invoke-Poll
    Grow 'beringia: run 20261202-100000 begins; OLDRUN' 1500000
    Invoke-Poll
    $p = Len
    $r = Arm 'run' 'INV2' '0'
    Grow 'INV2RUN' 300000
    Invoke-Poll
    Grow 'INV2PANIC' 100
    $script:vm = '106'
    Invoke-Poll
    $inc = Incident $r
    Check 'invariant: an incident copy has only the run''s part' ($inc -and -not (Text $inc.Console).Contains('OLDRUN') -and
        (Same $inc.Console (Read-Log $p (Len))) -and $inc.Console.Length -le $cap -and
        -not (Text (Mirror $r)).Contains('OLDRUN'))

    Check 'no error in the watchdog log' (-not ((WdLog) -match '(?m)^\S+ \S+  error:'))
    Check 'no wsl.exe call but the probes' (-not ($script:wslCalls | Where-Object { $_ -notmatch '^-d Fake -e true$' }))

    # 11. Run as the scheduled task runs it: starts, polls once with nothing armed, ends.
    $st2 = Join-Path $tmp 'state2'
    New-Item -ItemType Directory -Path $st2 | Out-Null
    $wd2 = Join-Path $st2 'watchdog.log'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Watchdog -StateDir $st2 -ConsoleLog $log -LogFile $wd2 `
        -DryRun -Once | Out-Null
    $l2 = if (Test-Path -LiteralPath $wd2) { (Get-Content -LiteralPath $wd2) -join "`n" } else { '' }
    Check 'run with -File -Once: "watchdog v3 started", no error' ($l2 -match 'watchdog v3 started' -and
                                                                   $l2 -notmatch 'error:')
} catch {
    Write-Host "FAIL exception: $($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
    $script:fails++
} finally {
    $script:writer.Close()
    if ($Keep) { Write-Host "kept $tmp" }
    else { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}

Write-Host "$($script:checks) checks, $($script:fails) failed"
if ($script:fails) { exit 1 }
exit 0
