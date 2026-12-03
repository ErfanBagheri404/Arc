# start tone.wav in the default player, list candidate players
param([string]$Wav = "$PSScriptRoot\shots\tone.wav")
Invoke-Item $Wav
Start-Sleep -Seconds 6
Get-Process | Where-Object { $_.Name -match 'Media|Player|vlc|mpv|msedge|chrome' } |
  Select-Object -First 8 Name, Id | Format-Table -HideTableHeaders | Out-String
