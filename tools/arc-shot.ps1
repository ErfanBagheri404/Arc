# arc-shot.ps1 -- launch Arc with env flags, park the cursor, capture the overlay client area.
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/arc-shot.ps1 -Env "ARC_DBG_LISTEN=1" -Out listen.png
#   ... -Attach           use the running arc.exe instead of relaunching
#   ... -Click "90,16"    click client coords after settling
#   ... -Crop "620,0,230,50" -Zoom 3    crop + nearest-neighbour upscale
#   ... -Wait 1500        extra settle time after the client rect stops changing
# Overlay class is ArcOverlayWindow; DPI awareness must be set before any rect math.
param(
  [string]$Exe = 'target\release\arc.exe',
  [string]$Env = '',
  [string]$Out = 'arc_shot.png',
  [int]$Wait = 800,
  [switch]$Attach,
  [string]$Click = '',
  [string]$Hover = '5,5',
  [string]$Crop = '',
  [int]$Zoom = 1,
  [int]$PostWait = 900,
  [string]$Dir = "$PSScriptRoot\shots"
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Dir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class ArcShot {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct PT { public int X,Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint f);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, uint d, IntPtr e);
}
"@
[ArcShot]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

if (-not $Attach) {
  Get-Process arc -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep -Milliseconds 300
  $saved = @{}
  foreach ($kv in ($Env -split ';' | Where-Object { $_ })) {
    $k, $v = $kv -split '=', 2
    $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
    [Environment]::SetEnvironmentVariable($k, $v, 'Process')
  }
  # ponytail: no log redirection; add -RedirectStandardOutput here if a shot needs stderr.
  Start-Process -FilePath (Join-Path (Split-Path $PSScriptRoot -Parent) $Exe) -WorkingDirectory (Split-Path $PSScriptRoot -Parent) | Out-Null
  foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process') }
}

function Rect {
  $h = [ArcShot]::FindWindow('ArcOverlayWindow', $null)
  if ($h -eq [IntPtr]::Zero) { throw 'ArcOverlayWindow not found' }
  $c = New-Object ArcShot+RC; [ArcShot]::GetClientRect($h, [ref]$c) | Out-Null
  $p = New-Object ArcShot+PT; [ArcShot]::ClientToScreen($h, [ref]$p) | Out-Null
  @{ X = [int]$p.X; Y = [int]$p.Y; W = [int]($c.r - $c.l); H = [int]($c.b - $c.t); Hwnd = $h }
}

# Settle: wait for the window, then until the client rect holds steady.
$deadline = (Get-Date).AddSeconds(15)
do { Start-Sleep -Milliseconds 100 } until ([ArcShot]::FindWindow('ArcOverlayWindow', $null) -ne [IntPtr]::Zero -or (Get-Date) -gt $deadline)
$prev = ''; $same = 0
while ($same -lt 5) {
  Start-Sleep -Milliseconds 100
  $r = Rect; $key = "$($r.W)x$($r.H)"
  if ($key -eq $prev) { $same++ } else { $same = 0; $prev = $key }
}
Start-Sleep -Milliseconds $Wait

$r = Rect
if ($Hover) { $hx, $hy = $Hover -split ','; [ArcShot]::SetCursorPos($r.X + [int]$hx, $r.Y + [int]$hy) | Out-Null; Start-Sleep -Milliseconds 600 }

# Several clicks: a collapsed pill must be expanded first, then the tile inside it.
# Deliver clicks with PostMessage so a window in front of the topmost overlay
# can't swallow them; the app hit-tests the lParam coordinates directly.
foreach ($c in ($Click -split ';' | Where-Object { $_ })) {
  $cx, $cy = $c -split ','
  $lp = [IntPtr]((([int]$cy -shl 16) -bor ([int]$cx -band 0xFFFF)))
  [ArcShot]::SetCursorPos($r.X + [int]$cx, $r.Y + [int]$cy) | Out-Null
  [ArcShot]::PostMessage($r.Hwnd, 0x0200, [IntPtr]::Zero, $lp) | Out-Null
  Start-Sleep -Milliseconds 100
  [ArcShot]::PostMessage($r.Hwnd, 0x0201, [IntPtr](1), $lp) | Out-Null
  Start-Sleep -Milliseconds 40
  [ArcShot]::PostMessage($r.Hwnd, 0x0202, [IntPtr]::Zero, $lp) | Out-Null
  Start-Sleep -Milliseconds 700
  $r = Rect
}
if ($Click -and $PostWait -gt 0) { Start-Sleep -Milliseconds $PostWait; $r = Rect }

# Grab the client area. PrintWindow(PW_RENDERFULLCONTENT) is the one that sees
# the DirectComposition surface; CopyFromScreen captures whatever sits under the
# transparent overlay (a desktop widget dashboard, not Arc).
if ($r.W -le 0 -or $r.H -le 0) { throw "overlay has no client area ($($r.W)x$($r.H))" }
$bmp = New-Object System.Drawing.Bitmap $r.W, $r.H
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [ArcShot]::PrintWindow($r.Hwnd, $hdc, 2)
$g.ReleaseHdc($hdc); $g.Dispose()
if (-not $ok) { $bmp.Dispose(); throw 'PrintWindow failed' }

if ($Crop) {
  $cx, $cy, $cw, $ch = $Crop -split ','
  $rect = New-Object System.Drawing.Rectangle ([int]$cx), ([int]$cy), ([int]$cw), ([int]$ch)
  $sub = $bmp.Clone($rect, $bmp.PixelFormat); $bmp.Dispose()
  if ($Zoom -gt 1) {
    $z = New-Object System.Drawing.Bitmap ($sub.Width * $Zoom), ($sub.Height * $Zoom)
    $zg = [System.Drawing.Graphics]::FromImage($z)
    $zg.InterpolationMode = 'NearestNeighbor'; $zg.PixelOffsetMode = 'Half'
    $zg.DrawImage($sub, 0, 0, $z.Width, $z.Height); $zg.Dispose(); $sub.Dispose()
    $sub = $z
  }
  $bmp = $sub
}

$path = Join-Path $Dir $Out
$bmp.Save($path); $bmp.Dispose()
Write-Output "$path ($($r.W)x$($r.H) client at $($r.X),$($r.Y))"
