# pw-shot.ps1 -- PrintWindow capture (catches layered/DX overlays GDI misses).
param(
  [string]$Out = "$env:TEMP\pw.png",
  [switch]$Attach
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class Pw {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
}
"@
[Pw]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$h = [Pw]::FindWindow('ArcOverlayWindow', $null)
if ($h -eq [IntPtr]::Zero) { throw 'ArcOverlayWindow not found' }
$r = [Pw+RC]::new(); [Pw]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.r - $r.l; $ht = $r.b - $r.t
$bmp = New-Object System.Drawing.Bitmap $w, $ht
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
[Pw]::PrintWindow($h, $hdc, 2) | Out-Null
$g.ReleaseHdc($hdc); $g.Dispose()
$bmp.Save($Out); $bmp.Dispose()
Write-Output "$Out ($w x $ht)"
