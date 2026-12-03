# press the media play/pause key (VK_MEDIA_PLAY_PAUSE)
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class MediaKey {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, IntPtr dwExtraInfo);
}
"@
[MediaKey]::keybd_event(0xB3, 0, 0, [IntPtr]::Zero)
[MediaKey]::keybd_event(0xB3, 0, 2, [IntPtr]::Zero)
"sent"
