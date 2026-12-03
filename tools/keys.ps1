# keys.ps1 -- send a chord to the desktop: .\keys.ps1 "^+a"
param([Parameter(Mandatory=$true)][string]$Keys)
$w = New-Object -ComObject WScript.Shell
$w.SendKeys($Keys)
Start-Sleep -Milliseconds 300
Write-Output "sent $Keys"
