Add-Type -AssemblyName System.Windows.Forms
[System.Windows.Forms.SendKeys]::SendWait('{F11}')
Start-Sleep -Milliseconds 1200
