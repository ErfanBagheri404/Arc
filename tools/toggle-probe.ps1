# isolate: launch arc directly with logs, then hotkey-toggle twice, report process state + log tail.
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
Get-Process arc -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400
$p = Start-Process -FilePath (Join-Path $root 'target\debug\arc.exe') -WorkingDirectory $root -RedirectStandardError "$root\toggle_err.log" -RedirectStandardOutput "$root\toggle_out.log" -PassThru
Start-Sleep -Seconds 3
"launched pid=$($p.Id) alive=$(-not $p.HasExited)"
$w = New-Object -ComObject WScript.Shell
$w.SendKeys('^+a'); Start-Sleep -Seconds 2
"after toggle1 alive=$(-not $p.HasExited)"
if (-not $p.HasExited) { $w.SendKeys('^+a'); Start-Sleep -Seconds 2; "after toggle2 alive=$(-not $p.HasExited)" }
if (-not $p.HasExited) { Start-Sleep -Seconds 1 }
"exitcode=$($p.ExitCode)"
"--- stderr tail"
Get-Content "$root\toggle_err.log" -Tail 12
