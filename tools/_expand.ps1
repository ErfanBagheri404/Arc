
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class S2 {
  [StructLayout(LayoutKind.Sequential)] public struct RC { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct PT { public int X,Y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RC r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
}
"@
function Get-R2 { $h=[S2]::FindWindow('ArcOverlayWindow',$null); $c=New-Object S2+RC; [S2]::GetClientRect($h,[ref]$c)|Out-Null; $p=New-Object S2+PT; [S2]::ClientToScreen($h,[ref]$p)|Out-Null; @{X=[int]$p.X;Y=[int]$p.Y;W=[int]($c.r-$c.l);H=[int]($c.b-$c.t);Hwnd=$h} }
function Shot($path){ $r=Get-R2; $bmp=New-Object System.Drawing.Bitmap $r.W,$r.H; $g=[System.Drawing.Graphics]::FromImage($bmp); $hdc=$g.GetHdc(); [S2]::PrintWindow($r.Hwnd,$hdc,2)|Out-Null; $g.ReleaseHdc($hdc); $g.Dispose(); $bmp.Save($path); $bmp.Dispose(); Write-Output "$path $($r.W)x$($r.H)" }
$r = Get-R2; [S2]::SetCursorPos($r.X+[int]($r.W/2), $r.Y+24)|Out-Null; Start-Sleep -Milliseconds 2500
Shot 'E:\Dev\Projects\Arc\tools\shots\shelf_panel.png'
