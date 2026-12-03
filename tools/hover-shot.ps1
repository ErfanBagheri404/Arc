# hover-shot.ps1 -- (re)launch-free: park cursor inside the island and capture while the pointer stays there.
param([string]$Out = 'hover.png', [string]$At = '425,24', [int]$Wait = 1200)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class HoverShot {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct PT { public int X,Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
}
"@
[HoverShot]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$h = [HoverShot]::FindWindow('ArcOverlayWindow', $null)
if ($h -eq [IntPtr]::Zero) { throw 'ArcOverlayWindow not found' }
$c = New-Object HoverShot+RC; [HoverShot]::GetClientRect($h, [ref]$c) | Out-Null
$p = New-Object HoverShot+PT; [HoverShot]::ClientToScreen($h, [ref]$p) | Out-Null
$w = [int]($c.r - $c.l); $hh = [int]($c.b - $c.t)
$x, $y = $At -split ','
[HoverShot]::SetCursorPos($p.X + [int]$x, $p.Y + [int]$y) | Out-Null
Start-Sleep -Milliseconds 250
[HoverShot]::mouse_event(0x0001, 0, 0, 0, [IntPtr]::Zero) | Out-Null   # tiny move to wake raw input
Start-Sleep -Milliseconds $Wait
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [HoverShot]::PrintWindow($h, $hdc, 2)   # PW_RENDERFULLCONTENT: sees the DComp surface
$g.ReleaseHdc($hdc); $g.Dispose()
if (-not $ok) { $bmp.Dispose(); throw 'PrintWindow failed' }
$dir = Join-Path $PSScriptRoot 'shots'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$path = Join-Path $dir $Out
$bmp.Save($path); $bmp.Dispose()
Write-Output "$path (${w}x${hh} at $($p.X),$($p.Y))"
