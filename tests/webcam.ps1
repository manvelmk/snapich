# Records with a webcam on a real Windows desktop. Needs a program built with `--features test-camera`,
# whose camera is red on the left and green on the right.
# Usage: tests/webcam.ps1 path\to\snapich.exe output-folder
param([string]$exe, [string]$out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $out | Out-Null
$out = (Resolve-Path $out).Path; $exe = (Resolve-Path $exe).Path
pip install --quiet imageio-ffmpeg
. $PSScriptRoot/common.ps1
Add-Type 'using System; using System.Runtime.InteropServices; public static class M { [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f); }'
$failed = @()

$scene = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[Windows.Forms.Application]::Run((New-Object Windows.Forms.Form -Property @{ Text='Scene'; TopMost=$true; StartPosition='Manual'; Left=100; Top=40; Width=800; Height=560; BackColor=[Drawing.Color]::FromArgb(90, 90, 90) }))
'@
Start-Sleep 5
$form = [U]::FindWindowW([NullString]::Value, 'Scene')
$o = New-Object P; [void][U]::ClientToScreen($form, [ref]$o)
function Webcam { $h = [U]::FindWindowW('SnapichWebcam', [NullString]::Value); if ($h -eq [IntPtr]::Zero) { return $null }; $r = New-Object R; [void][U]::GetWindowRect($h, [ref]$r); $r }
function Wait-Webcam { foreach ($i in 1..50) { $r = Webcam; if ($r -and $r.Right - $r.L -gt 1) { break }; Start-Sleep -Milliseconds 100 }; "  webcam at $($r.L),$($r.T), $($r.Right - $r.L)x$($r.B - $r.T)" | Out-Host; if (-not $r) { $script:failed += 'no webcam'; $r = New-Object R }; $r }
# Seconds from the start, or from the end if negative. 'on' or 'off' says whether the webcam is there.
function Look([string]$file, [double]$at, [string]$want, $r, $x, $y) {
  python "$PSScriptRoot/webcam.py" $file $at $want ($r.L - $x) ($r.T - $y) ($r.Right - $r.L) ($r.B - $r.T) | Out-Host
  if ($LASTEXITCODE) { $script:failed += "$file at ${at}: webcam not $want" }
}

$app = Start-Process $exe -PassThru -ArgumentList '--background'; Start-Sleep 3
'--- an area'
Press $capture; Press 0x56; Press 0x43
Move-To ($o.X + 10) ($o.Y + 10); Button 2; Move-To ($o.X + 200) ($o.Y + 200); Move-To ($o.X + 709) ($o.Y + 409); Button 4
$a = Wait-Webcam
$n = 0; [void][U]::GetWindowDisplayAffinity([U]::FindWindowW('SnapichWebcam', [NullString]::Value), [ref]$n); "  affinity $n"; if ($n -ne 0x11) { $failed += 'the webcam window would be recorded' }
Start-Sleep 3
$x = [int](($a.L + $a.Right) / 2); $y = [int](($a.T + $a.B) / 2)
$q = New-Object P; $q.X = $x; $q.Y = $y
if ([U]::WindowFromPoint($q) -ne [U]::FindWindowW('SnapichWebcam', [NullString]::Value)) { $failed += 'the webcam is covered' }
Move-To $x $y; Button 2; Move-To ($x - 100) ($y - 50); $m = Webcam; "  on the way at $($m.L),$($m.T)"; Move-To ($x - 300) ($y - 150); Button 4; Move-To ($o.X + 5) ($o.Y + 480)
$b = Webcam; "  moved to $($b.L),$($b.T)"; if ($b.L -ne $a.L - 300 -or $b.T -ne $a.T - 150) { $failed += 'the webcam did not follow the mouse' }
Start-Sleep 3
$bar = Bar; Click ($bar.Right - 210) ($bar.T + 20); if (Webcam) { $failed += 'the webcam did not turn off' }
Start-Sleep 2; Click ($bar.Right - 40) ($bar.T + 20); Wait-Saved
$file = (Newest).FullName; $x = $o.X + 10; $y = $o.Y + 10
Look $file 0 on $a $x $y; Look $file 1.5 on $a $x $y; Look $file -3.8 on $b $x $y; Look $file -3.8 off $a $x $y; Look $file -0.8 off $b $x $y
Remove-Item $file

'--- a window that moves'
Start-Sleep 6; Press $capture; Press 0x56; Press 0x43; Click ($o.X + 300) ($o.Y + 200)
$a = Wait-Webcam; Start-Sleep 2
[void][M]::SetWindowPos($form, [IntPtr]::Zero, 160, 90, 0, 0, 5); Start-Sleep 3
$b = Webcam; "  moved to $($b.L),$($b.T)"; if ($b.L -ne $a.L + 60 -or $b.T -ne $a.T + 50) { $failed += 'the webcam did not follow the window' }
$bar = Bar; Click ($bar.Right - 40) ($bar.T + 20); Wait-Saved
# The visible part of the window begins beside its invisible border of 7 pixels.
$file = (Newest).FullName; Look $file 1 on $a 107 40; Look $file -0.5 on $b 167 90
Remove-Item $file
if (Webcam) { $failed += 'the webcam stayed' }
if ($app.HasExited) { $failed += 'the app crashed' } else { $app.Kill() }
$scene.Kill()
if ($failed) { ''; 'FAILED:'; $failed; exit 1 }
'The webcam works.'
