# SPDX-License-Identifier: GPL-2.0-only
# A first-run install without the window, on a Windows PC: beringia-ui.exe --install into a new WSL distribution,
# then what a new user's machine must have afterwards. It uses no keyboard, pointer or window.
#
#   first-run-install.ps1 -Exe <beringia-ui.exe> -Package <beringia-runtime-....tar.zst> -KeyFile <key.txt> -Root D:\wsl
#
# The distribution (default BeringiaFirstRun) must not exist; the folder is <Root>\Beringia <two Chinese characters>
# (a space and non-ASCII characters on purpose; written by code point below, so this file stays ASCII: Windows
# PowerShell reads a script without a byte order mark in the system's code page). Apple's two downloads are fetched into <Dir>\downloads unless they are there
# already. Exit 0: every check passed; 1: one did not; 2: it could not start.
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$KeyFile,
    [string]$Package,
    [string]$Root = (Get-Location).Path,
    [string]$Dir,
    [string]$Distro = 'BeringiaFirstRun',
    [switch]$Resume          # the distribution may exist: go on with an install that stopped
)
$ErrorActionPreference = 'Stop'
$env:WSL_UTF8 = '1'
if (-not $Dir) { $Dir = Join-Path $Root ('Beringia ' + [char]0x6D4B + [char]0x8BD5) }
$failed = 0
function Check($name, $ok, $detail) {
    if ($ok) { Write-Output "PASS $name $detail" } else { Write-Output "FAIL $name $detail"; $script:failed++ }
}
$distros = @(wsl.exe -l -q) | ForEach-Object { $_.Trim() } | Where-Object { $_ }
if (($distros -contains $Distro) -and -not $Resume) { Write-Output "the distribution $Distro exists: remove it first, or pass -Resume"; exit 2 }
New-Item -ItemType Directory -Force $Dir | Out-Null
$log = Join-Path $Dir 'install-lines.jsonl'
$stamped = Join-Path $Dir 'install-lines-timed.txt'
Remove-Item $log -ErrorAction SilentlyContinue

$a = @('--install', '--dir', "`"$Dir`"", '--key-file', "`"$KeyFile`"", '--distro', $Distro, '--log', "`"$log`"")
if ($Package) { $a += @('--package', "`"$Package`"") }
$started = Get-Date
$p = Start-Process -FilePath $Exe -ArgumentList $a -PassThru -WindowStyle Hidden
# each line with the time it came; a build without --install opens its window and writes none
$seen = 0
while (-not $p.HasExited) {
    Start-Sleep -Seconds 5
    if (Test-Path $log) {
        $lines = @(Get-Content $log -Encoding UTF8)
        for (; $seen -lt $lines.Count; $seen++) { Add-Content $stamped ("{0:HH:mm:ss} {1}" -f (Get-Date), $lines[$seen]) -Encoding UTF8 }
    } elseif (((Get-Date) - $started).TotalSeconds -gt 20) {
        Stop-Process -Id $p.Id -Force
        Write-Output 'FAIL no --install: the program wrote no line in 20 s (it opened its window instead)'
        exit 1
    }
}
$lines = @(Get-Content $log -Encoding UTF8)
for (; $seen -lt $lines.Count; $seen++) { Add-Content $stamped ("{0:HH:mm:ss} {1}" -f (Get-Date), $lines[$seen]) -Encoding UTF8 }
$minutes = ((Get-Date) - $started).TotalMinutes
Check 'the install ends with exit 0' ($p.ExitCode -eq 0) "(exit $($p.ExitCode), $([int]$minutes) min)"

$last = @{}
foreach ($l in $lines) { $j = $l | ConvertFrom-Json; $last[$j.stage] = $j }
foreach ($s in 'runtime.fetch', 'runtime.import', 'memory', 'key', 'downloads', 'setup') {
    $st = if ($last[$s]) { $last[$s].state } else { 'no line' }
    Check "stage $s" ($st -eq 'done' -or $st -eq 'skipped') "($st$(if ($last[$s] -and $st -eq 'failed') { ': ' + $last[$s].message }))"
}
$key = ((Get-Content $KeyFile -Raw) -replace '\s', '')
Check 'the key is in no line' (-not ((Get-Content $log -Raw).Contains($key))) ''

if ($p.ExitCode -eq 0) {
    $stat = (wsl.exe -d $Distro -- sh -c 'stat -c %a:%s ~/beringia-work/secrets/dsmos-osk.txt') | Select-Object -First 1
    Check 'the key file is 64 bytes, its owner''s alone' ($stat -eq '600:64') "($stat)"
    $named = (wsl.exe -d $Distro -- beringia config get paths.osk_file) | Select-Object -First 1
    Check 'the configuration names the key file' ($named -like '*/beringia-work/secrets/dsmos-osk.txt') "($named)"
    $doctor = (wsl.exe -d $Distro -- beringia doctor --json) -join "`n"
    $bad = @()
    try { $bad = @(($doctor | ConvertFrom-Json) | Where-Object { $_.state -eq 'fail' } | ForEach-Object { "$($_.id): $($_.detail)" }) } catch { $bad = @('unreadable') }
    Check 'beringia doctor has no failed check' ($bad.Count -eq 0) "($($bad -join '; '))"
    $status = (wsl.exe -d $Distro -- beringia status --json) | Select-Object -First 1
    Check 'beringia answers, macOS is off' ($status -like '*stopped*') "($status)"
}
$size = (Get-ChildItem $Dir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
Write-Output ("the folder holds {0:N1} GB" -f ($size / 1GB))
Write-Output "lines with their times: $stamped"
if ($failed) { exit 1 } else { exit 0 }
