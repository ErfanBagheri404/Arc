$cut = (Get-Date).AddHours(-2)
Get-WinEvent -FilterHashtable @{LogName='Application'; StartTime=$cut} |
  Where-Object { $_.Message -match 'arc\.exe' } |
  Select-Object -First 8 TimeCreated, Id, ProviderName, Message |
  Format-List
