# SPDX-License-Identifier: GPL-2.0-only
param(
  [string]$OutDir = (Join-Path $env:USERPROFILE "xnu-work\boot-visual"),  # %USERPROFILE%\xnu-work, as beringia.exe (crates/winhost/src/wslconfig.rs)
  [int]$Seconds = 320,
  [int]$IntervalMs = 1000,
  [string]$TitlePrefix = "Beringia"
)
# Captures the desktop's window's client area (beringia-windows.exe) once per interval into $OutDir as cap-<epoch-ms>.png (lossless,
# 640 pixels wide) with a line in $OutDir\frames.tsv (clock epoch_ms), plus captures.log (epoch-ms, fps
# from the window title, title). A capture with the pixels of the one before is its frames.tsv line alone
# ("=prev"), not a file (shots.cs, the format of crates/shots/src/lib.rs). The window is found by its
# title prefix and brought to the front once; it is NOT kept topmost (that made the desktop unusable). If
# the window is covered, the frames show what covers it — the window's own frame dump (BERINGIA_WINDOWS_DUMP,
# exported by beringia debug boot-visual) is the occlusion-free source. Run through
# beringia debug boot-visual, which copies this file and shots.cs next to the frames for Windows to execute.
Add-Type -AssemblyName System.Drawing
Add-Type -Path (Join-Path $PSScriptRoot 'shots.cs') -ReferencedAssemblies System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class WinCap {
  public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }
  public static IntPtr FindByTitle(string prefix) {
    IntPtr found = IntPtr.Zero;
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      if (!IsWindowVisible(h)) return true;
      StringBuilder sb = new StringBuilder(256);
      GetWindowText(h, sb, 256);
      if (sb.ToString().StartsWith(prefix)) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$shots = New-Object Beringia.Shots($OutDir, 'epoch_ms')
$deadline = (Get-Date).AddSeconds(120)
$hwnd = [IntPtr]::Zero
while ((Get-Date) -lt $deadline -and $hwnd -eq [IntPtr]::Zero) {
  $hwnd = [WinCap]::FindByTitle($TitlePrefix)
  if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 500 }
}
if ($hwnd -eq [IntPtr]::Zero) { Write-Output "no window with prefix '$TitlePrefix'"; exit 1 }
[void][WinCap]::ShowWindow($hwnd, 9)
[void][WinCap]::SetForegroundWindow($hwnd)
Start-Sleep -Milliseconds 300
$log = Join-Path $OutDir "captures.log"
$sw = [Diagnostics.Stopwatch]::StartNew()
$i = 0
while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
  $r = New-Object WinCap+RECT
  [void][WinCap]::GetClientRect($hwnd, [ref]$r)
  $pt = New-Object WinCap+POINT
  $pt.X = 0; $pt.Y = 0
  [void][WinCap]::ClientToScreen($hwnd, [ref]$pt)
  $w = $r.R - $r.L; $h = $r.B - $r.T
  if ($w -le 0 -or $h -le 0) { Start-Sleep -Milliseconds $IntervalMs; continue }
  $sb = New-Object System.Text.StringBuilder 256
  [void][WinCap]::GetWindowText($hwnd, $sb, 256)
  $title = $sb.ToString()
  $fps = ""
  if ($title -match ' - ([\d.]+) fps') { $fps = $Matches[1] }
  $bmp = New-Object System.Drawing.Bitmap($w, $h)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($pt.X, $pt.Y, 0, 0, (New-Object System.Drawing.Size($w, $h)))
  $g.Dispose()
  $scale = 640.0 / $w
  $dw = 640; $dh = [int][math]::Round($h * $scale)
  $small = New-Object System.Drawing.Bitmap($dw, $dh)
  $g2 = [System.Drawing.Graphics]::FromImage($small)
  $g2.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g2.DrawImage($bmp, 0, 0, $dw, $dh)
  $g2.Dispose(); $bmp.Dispose()
  $ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  [void]$shots.Frame($ms, ("cap-{0}.png" -f $ms), $small)
  $small.Dispose()
  "$ms`t$fps`t$title" | Add-Content -Path $log
  $i++
  $el = $sw.Elapsed.TotalMilliseconds
  $sleep = $IntervalMs - ($el % $IntervalMs)
  if ($sleep -gt 0) { Start-Sleep -Milliseconds ([int]$sleep) }
}
Write-Output "capture done: $OutDir ($i frames)"
