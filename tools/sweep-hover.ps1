Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class ArcCur {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
}
'@
# park away from the notch
[ArcCur]::SetCursorPos(1700, 500)
Start-Sleep -Milliseconds 900
# sweep onto the pill at top centre (client 535,0 -> centre x 960, y 16)
for ($i = 0; $i -le 20; $i++) {
  $x = [int](1700 + (960 - 1700) * $i / 20)
  $y = [int](500 + (16 - 500) * $i / 20)
  [ArcCur]::SetCursorPos($x, $y)
  Start-Sleep -Milliseconds 30
}
Start-Sleep -Milliseconds 1600
# leave again
for ($i = 0; $i -le 20; $i++) {
  $x = [int](960 + (1700 - 960) * $i / 20)
  $y = [int](16 + (500 - 16) * $i / 20)
  [ArcCur]::SetCursorPos($x, $y)
  Start-Sleep -Milliseconds 30
}
Start-Sleep -Milliseconds 1500
Write-Output "cursor sweep done"
