# SPDX-License-Identifier: GPL-2.0-only
# boot-visual-shots.ps1 - the Windows capture's PNGs and frames.tsv (tools/debug/shots.cs), with no viewer window
# (Windows PowerShell 5.1+).
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\run\boot-visual-shots.ps1 [-Keep]
# Loads shots.cs as tools/debug/boot-visual.ps1 does and hands it bitmaps (32-bpp ARGB, as the capture's) and raw BGRA
# rows: each PNG is 8-bit RGBA, not interlaced, and GDI+ decodes it to the source's pixels, alpha included; a frame
# with the pixels and size of the one before is a frames.tsv line ("=prev") and no file; frames.tsv is the header
# "epoch_ms<TAB>file<TAB>sha256<TAB>width<TAB>height" and a line per frame, LF line ends and no byte-order mark, the
# sha256 that of the R, G, B, A bytes, rows top-down (computed here from the pixels set, not by shots.cs); a name that
# exists is not written over, and a write that fails leaves no temporary file. Exit status 1 if a check fails.
param(
    [string]$Shots = (Join-Path $PSScriptRoot '..\..\tools\debug\shots.cs'),
    [switch]$Keep
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -Path $Shots -ReferencedAssemblies System.Drawing

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('beringia-shots-test-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $tmp | Out-Null

$script:checks = 0
$script:fails = 0
function Check([string]$What, [bool]$Ok) {
    $script:checks++
    if ($Ok) { Write-Host "ok   $What" } else { Write-Host "FAIL $What"; $script:fails++ }
}

# A pixel (A, R, G, B) for each (x, y): every channel varies, alpha 0 and 255 among the rest.
function Argb([int]$x, [int]$y, [int]$salt) {
    $a = @(0, 1, 128, 255, 77)[($x + $y) % 5]
    return @($a, (($x * 37 + $y + $salt) % 256), (($y * 53 + 7) % 256), (($x * $y + 101) % 256))
}
function New-Picture([int]$w, [int]$h, [int]$salt) {
    $b = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    for ($y = 0; $y -lt $h; $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $p = Argb $x $y $salt
            $b.SetPixel($x, $y, [System.Drawing.Color]::FromArgb($p[0], $p[1], $p[2], $p[3]))
        }
    }
    return $b
}
# The R, G, B, A bytes of the picture's pixels, rows top-down, and their SHA-256 in lower-case hex.
function Rgba-Sha([int]$w, [int]$h, [int]$salt) {
    $bytes = New-Object byte[] ($w * $h * 4)
    $i = 0
    for ($y = 0; $y -lt $h; $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $p = Argb $x $y $salt
            $bytes[$i] = $p[1]; $bytes[$i + 1] = $p[2]; $bytes[$i + 2] = $p[3]; $bytes[$i + 3] = $p[0]
            $i += 4
        }
    }
    $sha = [System.Security.Cryptography.SHA256]::Create().ComputeHash($bytes)
    return (($sha | ForEach-Object { $_.ToString('x2') }) -join '')
}
# The PNG decoded by GDI+, compared with the pixels set.
function Same-Pixels([string]$path, [int]$w, [int]$h, [int]$salt) {
    $img = New-Object System.Drawing.Bitmap($path)
    try {
        if ($img.Width -ne $w -or $img.Height -ne $h) { return $false }
        for ($y = 0; $y -lt $h; $y++) {
            for ($x = 0; $x -lt $w; $x++) {
                $p = Argb $x $y $salt
                $c = $img.GetPixel($x, $y)
                if ($c.A -ne $p[0]) { return $false }
                # a fully transparent pixel's colour is the PNG's, but GDI+ need not keep it: compare where alpha > 0
                if ($p[0] -ne 0 -and ($c.R -ne $p[1] -or $c.G -ne $p[2] -or $c.B -ne $p[3])) { return $false }
            }
        }
        return $true
    } finally { $img.Dispose() }
}
# IHDR's bit depth, colour type, compression, filter and interlace bytes.
function Ihdr([string]$path) {
    $b = [System.IO.File]::ReadAllBytes($path)
    return (@($b[24], $b[25], $b[26], $b[27], $b[28]) -join ',')
}

try {
    $d = Join-Path $tmp 'cap'
    New-Item -ItemType Directory -Path $d | Out-Null
    $s = New-Object Beringia.Shots($d, 'epoch_ms')
    $a = New-Picture 7 5 0
    $b = New-Picture 7 5 9
    $r1 = $s.Frame(1000, 'cap-1000.png', $a)
    $r2 = $s.Frame(1250, 'cap-1250.png', $a)
    $r3 = $s.Frame(1500, 'cap-1500.png', $b)
    Check "Frame returns the file, =prev, the file (got $r1, $r2, $r3)" ($r1 -eq 'cap-1000.png' -and $r2 -eq '=prev' -and
                                                                        $r3 -eq 'cap-1500.png')
    $names = @(Get-ChildItem -LiteralPath $d | ForEach-Object { $_.Name } | Sort-Object)
    Check "files: cap-1000.png, cap-1500.png, frames.tsv (got $($names -join ' '))" (
        ($names -join ' ') -eq 'cap-1000.png cap-1500.png frames.tsv')
    Check 'IHDR: 8-bit, RGBA, compression 0, filter 0, not interlaced' ((Ihdr (Join-Path $d 'cap-1000.png')) -eq '8,6,0,0,0')
    Check 'cap-1000.png decodes (GDI+) to the first picture, alpha included' (Same-Pixels (Join-Path $d 'cap-1000.png') 7 5 0)
    Check 'cap-1500.png decodes (GDI+) to the second picture' (Same-Pixels (Join-Path $d 'cap-1500.png') 7 5 9)
    $sa = Rgba-Sha 7 5 0
    $sb = Rgba-Sha 7 5 9
    $tsvBytes = [System.IO.File]::ReadAllBytes((Join-Path $d 'frames.tsv'))
    $tsv = [System.Text.Encoding]::ASCII.GetString($tsvBytes)
    $want = "epoch_ms`tfile`tsha256`twidth`theight`n" +
            "1000`tcap-1000.png`t$sa`t7`t5`n" +
            "1250`t=prev`t$sa`t7`t5`n" +
            "1500`tcap-1500.png`t$sb`t7`t5`n"
    Check 'frames.tsv: header and three lines, LF, no BOM' ($tsv -ceq $want)
    if ($tsv -cne $want) { Write-Host "  got:`n$tsv  want:`n$want" }

    # Raw BGRA rows top-down with a padded stride (bytes as LockBits gives them): the same pixels as $a
    $w = 7; $h = 5; $stride = $w * 4 + 8
    $raw = New-Object byte[] ($stride * $h)
    for ($i = 0; $i -lt $raw.Length; $i++) { $raw[$i] = 0xee }
    for ($y = 0; $y -lt $h; $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $p = Argb $x $y 0
            $o = $y * $stride + 4 * $x
            $raw[$o] = $p[3]; $raw[$o + 1] = $p[2]; $raw[$o + 2] = $p[1]; $raw[$o + 3] = $p[0]
        }
    }
    $d2 = Join-Path $tmp 'raw'
    New-Item -ItemType Directory -Path $d2 | Out-Null
    $s2 = New-Object Beringia.Shots($d2, 'epoch_ms')
    $q1 = $s2.Frame(7, 'cap-7.png', $raw, $w, $h, $stride)
    $q2 = $s2.Frame(8, 'cap-8.png', $a)
    Check "raw rows: a file, then the same pixels as a bitmap =prev (got $q1, $q2)" ($q1 -eq 'cap-7.png' -and $q2 -eq '=prev')
    Check 'raw rows decode to the pixels, no padding' (Same-Pixels (Join-Path $d2 'cap-7.png') 7 5 0)
    # A writer started again on the same directory: one header, and its first frame is a file
    $s3 = New-Object Beringia.Shots($d2, 'epoch_ms')
    $q3 = $s3.Frame(9, 'cap-9.png', $a)
    $lines = ([System.IO.File]::ReadAllText((Join-Path $d2 'frames.tsv'))).TrimEnd("`n").Split("`n")
    Check "reopened: its first frame is a file (got $q3), one header" ($q3 -eq 'cap-9.png' -and $lines.Count -eq 4 -and
                                                                       $lines[0] -ceq "epoch_ms`tfile`tsha256`twidth`theight")
    # A name that exists (a directory written into before) is never written over: the frame is refused and leaves no
    # line, so the line that names the file still holds its picture's hash
    $before = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $d2 'cap-7.png')))
    $refused = $false
    try { [void]$s3.Frame(10, 'cap-7.png', $b) } catch { $refused = $true }
    $after = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $d2 'cap-7.png')))
    $lines = ([System.IO.File]::ReadAllText((Join-Path $d2 'frames.tsv'))).TrimEnd("`n").Split("`n")
    Check "a frame under an existing name is refused, the file and frames.tsv unchanged (refused $refused)" (
        $refused -and $before -ceq $after -and $lines.Count -eq 4)
    # A PNG that cannot be put in place leaves no temporary file behind
    $d3 = Join-Path $tmp 'tmp'
    New-Item -ItemType Directory -Path $d3 | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $d3 'x.png') | Out-Null
    $failed = $false
    try { [Beringia.Shots]::WritePng((Join-Path $d3 'x.png'), (New-Object byte[] 16), 2, 2) } catch { $failed = $true }
    $names = @(Get-ChildItem -LiteralPath $d3 | ForEach-Object { $_.Name })
    Check "a failed PNG write leaves no temporary (failed $failed, files: $($names -join ' '))" (
        $failed -and ($names -join ' ') -eq 'x.png')
    $a.Dispose(); $b.Dispose()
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
