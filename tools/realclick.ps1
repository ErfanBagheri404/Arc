Add-Type @"
using System; using System.Runtime.InteropServices;
public class RC {
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint f,uint dx,uint dy,uint d,UIntPtr e);
}
"@
# screen coords: overlay client at 535,0 + logical point
$sx = 535 + [int]$args[0]; $sy = 0 + [int]$args[1]
[RC]::SetCursorPos($sx,$sy) | Out-Null
Start-Sleep -Milliseconds 500
[RC]::mouse_event(0x0002,0,0,0,[UIntPtr]::Zero)
Start-Sleep -Milliseconds 60
[RC]::mouse_event(0x0004,0,0,0,[UIntPtr]::Zero)
Start-Sleep -Milliseconds 500
