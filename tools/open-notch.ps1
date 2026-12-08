# open-notch.ps1 -- post the Ctrl+Shift+A toggle straight to the overlay window.
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class HK {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
$h = [HK]::FindWindow('ArcOverlayWindow', $null)
"hwnd=$h"
[HK]::PostMessage($h, 0x0312, [IntPtr]0xA1, [IntPtr]0) | Out-Null
Start-Sleep -Milliseconds 1200
