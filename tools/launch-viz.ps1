
$env:ARC_SPECTRUM_ALWAYS = '1'
$env:ARC_DBG_VIZ = '1'
Start-Process -FilePath 'E:\Dev\Projects\Arc\target\release\arc.exe' -ArgumentList '--no-first-run' -RedirectStandardError 'E:\Dev\Projects\Arc\tools\shots\viz.log' -RedirectStandardOutput 'E:\Dev\Projects\Arc\tools\shots\arc_out.log'
"launched"
