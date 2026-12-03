# hover-rec.ps1 -- record the Arc pill through hover transitions at ~30 fps.
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/hover-rec.ps1 -Seconds 6
# Captures client crop (310,0,230,60) -- the pill -- while toggling the cursor
# in/out of the pill every 1.5 s. Uses the RUNNING arc.exe.
param(
  [int]$Seconds = 6,
  [string]$OutDir = "$PSScriptRoot\shots\frames"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class ArcHover {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct PT { public int X,Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
}
"@
[void][ArcHover]::SetProcessDpiAwarenessContext([IntPtr](-4))
$h = [ArcHover]::FindWindow('ArcOverlayWindow', $null)
if ($h -eq [IntPtr]::Zero) { throw 'ArcOverlayWindow not found' }
$r = New-Object ArcHover+RC
[void][ArcHover]::GetClientRect($h, [ref]$r)
$pt = New-Object ArcHover+PT
[void][ArcHover]::ClientToScreen($h, [ref]$pt)
if (Test-Path $OutDir) { Remove-Item $OutDir -Recurse -Force }
New-Item -ItemType Directory $OutDir | Out-Null
$rect = New-Object System.Drawing.Rectangle ($pt.X + 310), $pt.Y, 230, 60
$cx = $pt.X + 425; $cy = $pt.Y + 16   # pill centre
[void][ArcHover]::SetCursorPos($cx, $cy + 150)   # start out
$bmp = New-Object System.Drawing.Bitmap 230, 60
$g = [System.Drawing.Graphics]::FromImage($bmp)
$n = $Seconds * 30
$sw = [System.Diagnostics.Stopwatch]::StartNew()
for ($i = 0; $i -lt $n; $i++) {
  $in = ([math]::Floor($i / 45) % 2) -eq 0
  if ($in) { [void][ArcHover]::SetCursorPos($cx, $cy) } else { [void][ArcHover]::SetCursorPos($cx, $cy + 150) }
  $g.CopyFromScreen($rect.X, $rect.Y, 0, 0, $rect.Size)
  $bmp.Save("$OutDir\f$('{0:d4}' -f $i).png", [System.Drawing.Imaging.ImageFormat]::Png)
  $targetMs = ($i + 1) * 33.3
  $sleep = [int]($targetMs - $sw.Elapsed.TotalMilliseconds)
  if ($sleep -gt 0) { Start-Sleep -Milliseconds $sleep }
}
$g.Dispose(); $bmp.Dispose()
"wrote $n frames to $OutDir in $([int]$sw.Elapsed.TotalSeconds)s"
