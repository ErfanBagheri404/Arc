# launch-state.ps1 -- restart Arc at a fixed verification state and capture it.
# Usage: launch-state.ps1 [-Tab 6] [-Out water.png] [-Env "ARC_DEMO_MEDIA=1"]
param([int]$Tab = 6, [string]$Out = 'state.png', [string]$Env = '')
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
Get-Process arc -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400
$env:ARC_FORCE_EXPANDED = '1'
$env:ARC_START_TAB = "$Tab"
if ($Env) { foreach ($kv in $Env.Split(';')) { $k, $v = $kv.Split('=', 2); Set-Item "Env:$k" $v } }
$p = Start-Process -FilePath (Join-Path $root 'target\debug\arc.exe') -WorkingDirectory $root -PassThru
Start-Sleep -Seconds 2
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'tools\hover-shot.ps1') -Out $Out -At '768,124' -Wait 1200
"pid=$($p.Id) alive=$(-not $p.HasExited)"
