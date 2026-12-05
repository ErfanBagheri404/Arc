Add-Type -AssemblyName System.Windows.Forms
[System.Windows.Forms.SendKeys]::SendWait('^%n')
Start-Sleep -Milliseconds 1500
