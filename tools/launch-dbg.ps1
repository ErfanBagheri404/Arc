# launch-dbg.ps1 -- restart the overlay with verbose logging to logs\dbg.log
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
Get-Process arc -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
$env:RUST_LOG = 'debug'
$out = Join-Path $root 'logs'; New-Item -ItemType Directory -Force -Path $out | Out-Null
$p = Start-Process -FilePath (Join-Path $root 'target\debug\arc.exe') -WorkingDirectory $root -RedirectStandardError "$out\dbg_err.log" -RedirectStandardOutput "$out\dbg_out.log" -PassThru
Start-Sleep -Seconds 3
"pid=$($p.Id) alive=$(-not $p.HasExited)"
Get-Content "$out\dbg_err.log" -Tail 5
