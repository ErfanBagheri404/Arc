# snap-attach.ps1 -- capture the overlay client area, no relaunch, no cursor park.
param([string]$Out = 'snap.png')
$root = Split-Path $PSScriptRoot -Parent
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'tools\arc-shot.ps1') -Attach -Out $Out -Wait 600
