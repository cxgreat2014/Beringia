param(
  [string]$OutDir = "C:\Users\solar\xnu-work\boot-visual",
  [int]$Seconds = 320,
  [int]$IntervalMs = 1000,
  [string]$TitlePrefix = "Beringia "
)
# Captures the live viewer's client area once per interval into $OutDir as cap-<epoch-ms>.bmp, plus
# captures.log (epoch-ms, fps from the window title, title). The viewer window is found by its title
# prefix, restored, and kept topmost so the frames show it whatever else is in front. Run through
# scripts/run/boot-visual.sh, which copies this file next to the frames for Windows to execute.
Add-Type -AssemblyName System.Drawing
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
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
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
$deadline = (Get-Date).AddSeconds(120)
$hwnd = [IntPtr]::Zero
while ((Get-Date) -lt $deadline -and $hwnd -eq [IntPtr]::Zero) {
  $hwnd = [WinCap]::FindByTitle($TitlePrefix)
  if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 500 }
}
if ($hwnd -eq [IntPtr]::Zero) { Write-Output "no viewer window with prefix '$TitlePrefix'"; exit 1 }
[void][WinCap]::ShowWindow($hwnd, 9)
# Keep the viewer above other windows for the whole capture: the frames must show the viewer, not whatever is in front.
[void][WinCap]::SetWindowPos($hwnd, [IntPtr](-1), 0, 0, 0, 0, 0x0003)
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
  if ($title -match ' - (\d+) fps') { $fps = $Matches[1] }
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
  $path = Join-Path $OutDir ("cap-{0}.bmp" -f $ms)
  $small.Save($path, [System.Drawing.Imaging.ImageFormat]::Bmp)
  $small.Dispose()
  "$ms`t$fps`t$title" | Add-Content -Path $log
  $i++
  $el = $sw.Elapsed.TotalMilliseconds
  $sleep = $IntervalMs - ($el % $IntervalMs)
  if ($sleep -gt 0) { Start-Sleep -Milliseconds ([int]$sleep) }
}
Write-Output "capture done: $OutDir ($i frames)"
