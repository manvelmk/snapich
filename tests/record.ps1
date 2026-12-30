# Records real video on a real Windows desktop and checks it with ffmpeg.
# Usage: tests/record.ps1 path\to\snapich.exe output-folder
param([string]$exe, [string]$out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $out | Out-Null
$out = (Resolve-Path $out).Path; $exe = (Resolve-Path $exe).Path
pip install --quiet imageio-ffmpeg
$ffmpeg = python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())"

# A window with colour bars and a counter that changes all the time.
$scene = Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-Command', @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object Windows.Forms.Form -Property @{ Text='Scene'; StartPosition='Manual'; Left=150; Top=120; Width=500; Height=360 }
$x = 0
foreach ($c in 'Red','Lime','Blue','White','Black') {
  $f.Controls.Add((New-Object Windows.Forms.Panel -Property @{ BackColor=$c; Left=$x; Top=150; Width=90; Height=120 })); $x += 95 }
$l = New-Object Windows.Forms.Label -Property @{ Left=20; Top=20; Width=440; Height=100; Font='Consolas,40' }
$f.Controls.Add($l); $w = [Diagnostics.Stopwatch]::StartNew()
$t = New-Object Windows.Forms.Timer -Property @{ Interval=15 }
$t.add_Tick({ $l.Text = '{0:N2}' -f $w.Elapsed.TotalSeconds }); $t.Start()
[Windows.Forms.Application]::Run($f)
'@
Start-Sleep 6

$failed = @()
function Check([string]$name, [double]$seconds) {
  $file = "$out\$name.mp4"
  if (-not (Test-Path $file)) { $script:failed += "${name}: no file"; Get-Content "$out\$name.txt" -ErrorAction Ignore; return }
  $info = cmd /c "`"$ffmpeg`" -hide_banner -i `"$file`" -map 0:v -f null - 2>&1"
  $info | Select-String 'Duration|Stream|frame=|rror' | ForEach-Object { "  $_" }
  Get-Content "$out\$name.txt" -ErrorAction Ignore
  $d = [regex]::Match("$info", 'Duration: 00:00:([\d.]+)').Groups[1].Value
  if (-not $d -or [math]::Abs([double]$d - $seconds) -gt 1.2) { $script:failed += "${name}: duration $d, wanted $seconds" }
  cmd /c "`"$ffmpeg`" -loglevel error -y -ss 1.5 -i `"$file`" -frames:v 1 `"$out\$name.png`" 2>&1"
  "  $((Get-Item $file).Length) bytes"
}
'--- screen'; Start-Process $exe -Wait -ArgumentList '--record', "$out\screen.mp4", '5'; Check screen 5
'--- window'; Start-Process $exe -Wait -ArgumentList '--record', "$out\window.mp4", '5', 'Scene'; Check window 5
'--- crash'
$p = Start-Process $exe -PassThru -ArgumentList '--record', "$out\crash.mp4", '30'
Start-Sleep 9; $p.Kill(); Start-Sleep 1
"  left behind: $((Get-Item "$out\crash.part.mp4").Length) bytes"
Copy-Item "$out\crash.part.mp4" "$out\raw.mp4"
Start-Process $exe -Wait -ArgumentList '--recover', "$out\crash.part.mp4", "$out\crash.mp4"; Get-Content "$out\crash.mp4.txt" -ErrorAction Ignore
Check crash 7.5
$scene.Kill()
if ($failed) { $failed; exit 1 }
