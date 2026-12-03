# open-water.ps1 -- make sure the island is expanded, click the Water tab, capture.
# Usage: open-water.ps1 [-Tab "water"] [-Out water_tab.png]
param([string]$Tab = 'water', [string]$Out = 'water_tab.png')
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class OpenWater {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct PT { public int X,Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
}
"@
function Get-Rect {
  $h = [OpenWater]::FindWindow('ArcOverlayWindow', $null)
  if ($h -eq [IntPtr]::Zero) { throw 'ArcOverlayWindow not found' }
  $c = New-Object OpenWater+RC; [OpenWater]::GetClientRect($h, [ref]$c) | Out-Null
  $p = New-Object OpenWater+PT; [OpenWater]::ClientToScreen($h, [ref]$p) | Out-Null
  @{ X = [int]$p.X; Y = [int]$p.Y; W = [int]($c.r - $c.l); H = [int]($c.b - $c.t) }
}
function HoverAt($x, $y) { $r = Get-Rect; [OpenWater]::SetCursorPos($r.X + [int]$x, $r.Y + [int]$y) | Out-Null }
function Click($x, $y) {
  HoverAt $x $y; Start-Sleep -Milliseconds 250
  [OpenWater]::mouse_event(0x0001, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 80
  [OpenWater]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
  [OpenWater]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 700
}
# Open the island if it is collapsed: park over the pill until the panel springs out.
Move 425 24
Start-Sleep -Milliseconds 1200
$r = Get-Rect
"island=$($r.W)x$($r.H)"
# Tab positions are read from the panel: screenshot first, then click by label.
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'tools\arc-shot.ps1') -Attach -Out 'pre_click.png' -Hover '425,120' -Wait 400 | Out-Null
"ready"
