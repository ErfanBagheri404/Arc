# toggle + capture in one PS session so SendKeys lands in the real foreground app.
param([string]$Out = 'toggle.png', [string]$Hover = '425,120')
$ErrorActionPreference = 'Stop'
$p = $PSScriptRoot
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $p 'keys.ps1') '^+a' | Out-Null
Start-Sleep -Milliseconds 700
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $p 'arc-shot.ps1') -Attach -Out $Out -Hover $Hover -Wait 900 | Write-Output
