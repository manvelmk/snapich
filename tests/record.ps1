# Records real video on a real Windows desktop and checks it with ffmpeg.
# Usage: tests/record.ps1 path\to\snapich.exe output-folder
param([string]$exe, [string]$out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $out | Out-Null
$out = (Resolve-Path $out).Path; $exe = (Resolve-Path $exe).Path
pip install --quiet imageio-ffmpeg
$ffmpeg = python -c "import imageio_ffmpeg; print(imageio_ffmpeg.get_ffmpeg_exe())"

# A window with colour bars and a counter that changes all the time.
$scene = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object Windows.Forms.Form -Property @{ Text='Scene'; TopMost=$true; StartPosition='Manual'; Left=150; Top=120; Width=500; Height=360 }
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

. $PSScriptRoot/common.ps1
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

# The colours of a video at given points, as they look 1.5 seconds in.
function Colours([string]$file, $points, [string]$at = '1.5') {
  $raw = "$out\frame.bmp"; Remove-Item $raw -ErrorAction Ignore
  cmd /c "`"$ffmpeg`" -loglevel error -y -ss $at -i `"$file`" -frames:v 1 `"$raw`" 2>&1" | Out-Host
  if (-not (Test-Path $raw)) { return @('-1,-1,-1') * 6 }
  $b = [Drawing.Bitmap]::FromFile($raw)
  foreach ($p in $points) { $c = $b.GetPixel($p[0], $p[1]); "$($c.R),$($c.G),$($c.B)" }
  "$($b.Width)x$($b.Height)"; $b.Dispose()
}
function Near([string]$what, $got, $want) {
  "  ${what}: $($got -join ' | ')"
  for ($i = 0; $i -lt $want.Count; $i++) {
    $g = $got[$i] -split ','; $w = $want[$i] -split ','
    for ($k = 0; $k -lt $w.Count; $k++) { if ([math]::Abs([int]$g[$k] - [int]$w[$k]) -gt 12) { $script:failed += "${what}: point $i is $($got[$i]), wanted $($want[$i])"; break } }
  }
}
Add-Type -AssemblyName System.Drawing
$bars = '255,0,0', '0,255,0', '0,0,255', '255,255,255', '0,0,0'
$o = New-Object P; [void][U]::ClientToScreen([U]::FindWindowW([NullString]::Value, 'Scene'), [ref]$o)
$onScreen = 0..4 | ForEach-Object { , @(($o.X + 45 + 95 * $_), ($o.Y + 210)) }
Near 'screen colours' (Colours "$out\screen.mp4" $onScreen) $bars

# Now the app itself, used with the keyboard and mouse.
$app = Start-Process $exe -PassThru; Start-Sleep 3
'--- area, with a pause'
Press $capture; Press 0x56
Move-To ($o.X + 2) ($o.Y + 152); Button 2; Move-To ($o.X + 200) ($o.Y + 200); Move-To ($o.X + 402) ($o.Y + 252); Button 4
Start-Sleep 3
$r = Bar; if (-not $r) { $failed += 'no recording bar' } else {
  "  bar at $($r.L),$($r.T) to $($r.Right),$($r.B)"
  foreach ($c in 'SnapichBar', 'SnapichOutline') { $a = 0; [void][U]::GetWindowDisplayAffinity([U]::FindWindowW($c, [NullString]::Value), [ref]$a); "  $c affinity $a"; if ($a -ne 0x11) { $failed += "$c would be recorded" } }
  $q = New-Object P; $q.X = $r.Right - 120; $q.Y = $r.T + 20
  if ([U]::WindowFromPoint($q) -ne [U]::FindWindowW('SnapichBar', [NullString]::Value)) { $failed += 'the bar is covered' }
  Click ($r.Right - 120) ($r.T + 20); Start-Sleep 3; Click ($r.Right - 120) ($r.T + 20); Start-Sleep 2
  Click ($r.Right - 40) ($r.T + 20)
}
Wait-Saved
# The notification leads to the video editor.
$n = $null; foreach ($i in 1..40) { $h = [U]::FindWindowW('SnapichNotice', [NullString]::Value); if ($h -ne [IntPtr]::Zero) { $n = New-Object R; [void][U]::GetWindowRect($h, [ref]$n); break }; Start-Sleep -Milliseconds 100 }
if ($n) {
  Start-Sleep -Milliseconds 300; Click ($n.L + 200) ($n.T + 50); Start-Sleep 2; $h = [U]::FindWindowW('SnapichVideoEditor', [NullString]::Value)
  if ($h -eq [IntPtr]::Zero) { $failed += 'the notification did not open the video editor' } else { '  the video editor opened'; Press 0x11, 0x57 }
  if ([U]::FindWindowW('SnapichVideoEditor', [NullString]::Value) -ne [IntPtr]::Zero) { $failed += 'the video editor did not close' }
} else { $failed += 'no notification after the recording' }
Take area 5.5
$inArea = 0..3 | ForEach-Object { , @((43 + 95 * $_), 50) }
Near 'area colours' (Colours "$out\area.mp4" $inArea) $bars[0..3]
Near 'area, first frame' (Colours "$out\area.mp4" $inArea '0') $bars[0..3]

'--- window by click, stopped with the shortcut'
Press $capture; Press 0x56; Click ($o.X + 200) ($o.Y + 20); Start-Sleep 3; Press $capture; Wait-Saved; Take clicked 3.5

'--- app killed while recording a screen, then started again'
Press $capture; Press 0x56; Press 0x0D; Start-Sleep 5
$app.Kill(); Start-Sleep 1; $app = Start-Process $exe -PassThru; Start-Sleep 4; Take recovered 5
$left = @(Get-ChildItem "$env:LOCALAPPDATA\Snapich\recording").Count; "  work files left: $left"; if ($left) { $failed += 'a work file was left' }

'--- app closed while recording'
Press $capture; Press 0x56; Press 0x0D; Start-Sleep 3
[void][U]::PostMessageW([U]::FindWindowW([NullString]::Value, 'Snapich'), 0x10, [IntPtr]::Zero, [IntPtr]::Zero); if (-not $app.WaitForExit(8000)) { $failed += 'the app did not close'; $app.Kill() }
Take closed 3.5

"--- another version started while one records"
$copy = "$out\other.exe"; Copy-Item $exe $copy
$app = Start-Process $exe -PassThru; Start-Sleep 3
Press $capture; Press 0x56; Press 0x0D; Start-Sleep 3
$new = Start-Process $copy -PassThru
if (-not $app.WaitForExit(8000)) { $failed += 'the old version did not close' }
Start-Sleep 3; if ($new.HasExited) { $failed += 'the new version did not take over' }
Take replaced 3.5
$again = Start-Process $copy -PassThru; Start-Sleep 2; $again.Kill()
if ($new.HasExited) { $failed += 'the same version replaced itself' } else { $new.Kill() }

$scene.Kill()
if ($failed) { ''; 'FAILED:'; $failed; exit 1 }
'All recordings are right.'
