# Uses the image editor on a real Windows desktop and checks the saved files.
# Usage: tests/editor.ps1 path\to\snapich.exe
param([string]$exe)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path $exe).Path
. $PSScriptRoot/common.ps1
Add-Type -AssemblyName System.Drawing
$failed = @()

# A window that is red on the left and blue on the right.
$scene = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object Windows.Forms.Form -Property @{ Text='Halves: red / blue'; TopMost=$true; StartPosition='Manual'; Left=60; Top=60; Width=660; Height=460; BackColor='Blue' }
$f.Controls.Add((New-Object Windows.Forms.Panel -Property @{ BackColor='Red'; Left=0; Top=0; Width=300; Height=460 }))
[Windows.Forms.Application]::Run($f)
'@
Start-Sleep 5

function Editor { $h = [U]::FindWindowW('SnapichEditor', [NullString]::Value); if ($h -eq [IntPtr]::Zero) { return $null }; $h }
function Wait-Editor { foreach ($i in 1..40) { if (Editor) { Start-Sleep -Milliseconds 500; return }; Start-Sleep -Milliseconds 250 }; $script:failed += 'the editor did not open' }
function Tell([uint32]$message, [int]$wp, [int]$lp = 0) { [void][U]::PostMessageW([U]::FindWindowW([NullString]::Value, 'Snapich'), $message, [IntPtr]$wp, [IntPtr]$lp) }
# Finds where a point of the image is on the screen. The panels are 124, 208 and 88 pixels.
function At($x, $y) {
  $o = New-Object P; $r = New-Object R; $h = Editor
  [void][U]::ClientToScreen($h, [ref]$o); [void][U]::GetClientRect($h, [ref]$r)
  $left = [math]::Round((124 + $r.Right - 208 - $script:w) / 2); $top = [math]::Round((88 + $r.B - $script:h) / 2)
  ($o.X + $left + $x), ($o.Y + $top + $y)
}
function Drag($x1, $y1, $x2, $y2) {
  $a = At $x1 $y1; $b = At $x2 $y2
  Move-To $a[0] $a[1]; Button 2; Move-To (($a[0] + $b[0]) / 2) (($a[1] + $b[1]) / 2); Move-To $b[0] $b[1]; Button 4; Start-Sleep -Milliseconds 300
}
function Tap($x, $y) { $a = At $x $y; Click $a[0] $a[1] }
function Picture { $f = Get-ChildItem $shots -Filter *.png | Sort-Object LastWriteTime | Select-Object -Last 1; $s = [IO.File]::ReadAllBytes($f.FullName); New-Object Drawing.Bitmap (New-Object IO.MemoryStream (, $s)) }
function Pixel([string]$what, $image, $x, $y, [int[]]$want, [int]$near = 3) {
  $c = $image.GetPixel($x, $y); $got = $c.R, $c.G, $c.B; "  ${what}: $($got -join ',')"
  foreach ($i in 0..2) { if ([math]::Abs($got[$i] - $want[$i]) -gt $near) { $script:failed += "${what}: $($got -join ','), wanted $($want -join ',')"; return } }
}
function Layers { @(Get-ChildItem "$shots\Editable originals" -Filter *.snapich -ErrorAction Ignore).Count }

$app = Start-Process $exe -PassThru; Start-Sleep 3
'--- notification after a capture'
function Notice { $h = [U]::FindWindowW('SnapichNotice', [NullString]::Value); if ($h -ne [IntPtr]::Zero) { $r = New-Object R; [void][U]::GetWindowRect($h, [ref]$r); $r } }
function Wait-Notice { foreach ($i in 1..40) { $r = Notice; if ($r) { Start-Sleep -Milliseconds 300; return $r }; Start-Sleep -Milliseconds 100 }; $script:failed += 'no notification' }
Press $capture; Press 0x0D
$r = Wait-Notice
if ($r) {
  "  at $($r.L),$($r.T) to $($r.Right),$($r.B)"
  $a = 0; [void][U]::GetWindowDisplayAffinity([U]::FindWindowW('SnapichNotice', [NullString]::Value), [ref]$a); "  affinity $a"; if ($a -ne 0x11) { $failed += 'the notification would be in pictures' }
  # The next picture is taken while the notification is still there, and must be the same.
  $before = Picture; Press $capture; Press 0x0D; $r = Wait-Notice; $after = Picture; $n = 0
  foreach ($x in ($r.L + 4)..($r.Right - 4)) { foreach ($y in ($r.T + 4)..($r.B - 4)) { if ($before.GetPixel($x, $y) -ne $after.GetPixel($x, $y)) { $n++ } } }
  "  $n pixels differ there"; if ($n -gt 500) { $failed += 'the notification is in the next picture' }
  $newest = (Get-ChildItem $shots -Filter *.png | Sort-Object LastWriteTime | Select-Object -Last 1).Name
  Click ($r.L + 200) ($r.T + 50); Wait-Editor
  $title = New-Object Text.StringBuilder 200; [void][U]::GetWindowTextW((Editor), $title, 200); "  editor: $title"
  if ("$title" -ne "$newest - Snapich editor") { $failed += "the editor shows $title instead of $newest" }
  if (Notice) { $failed += 'the notification stayed after the click' }
  Press 0x11, 0x57; if (Editor) { $failed += 'the editor did not close' }
  Press $capture; Press 0x0D; if (Wait-Notice) { Move-To 20 20; Start-Sleep 7; if (Notice) { $failed += 'the notification did not go away' } }
}

$o = New-Object P; [void][U]::ClientToScreen([U]::FindWindowW([NullString]::Value, 'Halves: red / blue'), [ref]$o)
'--- captures named after the window'
function Named([string]$what, [string]$start) {
  Start-Sleep 1; $n = (Get-ChildItem $shots -Filter *.png | Sort-Object LastWriteTime | Select-Object -Last 1).Name; "  ${what}: $n"
  if ($n -notmatch "^$start \d{4}-\d\d-\d\d \d\d-\d\d-\d\d( \(\d+\))?\.png$") { $script:failed += "$what is named $n" }
}
Press $capture; Click ($o.X + 100) ($o.Y + 100); Named 'window' 'Halves red blue'
Press $capture; [U]::keybd_event(0x10, 0, 0, [UIntPtr]::Zero)
Move-To ($o.X + 50) ($o.Y + 50); Button 2; Move-To ($o.X + 150) ($o.Y + 150); Move-To ($o.X + 250) ($o.Y + 200); Button 4
[U]::keybd_event(0x10, 0, 2, [UIntPtr]::Zero); Named 'part of the window' 'Halves red blue'
Press $capture; Move-To ($o.X + 50) ($o.Y + 50); Button 2; Move-To ($o.X + 150) ($o.Y + 150); Move-To ($o.X + 250) ($o.Y + 200); Button 4; Named 'area' 'Snapich'

'--- click on the tray icon'
Tell 0x8001 0 0x202; Start-Sleep 2; $l = [U]::FindWindowW([NullString]::Value, 'Snapich library')
if ($l -eq [IntPtr]::Zero) { $failed += 'the library did not open' } else { '  the library opened'; [void][U]::PostMessageW($l, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); Start-Sleep 1 }

'--- capture into the editor'
Press $capture; Press 0x45
Move-To ($o.X + 50) ($o.Y + 50); Button 2; Move-To ($o.X + 300) ($o.Y + 200); Move-To ($o.X + 550) ($o.Y + 350); Button 4
Wait-Editor; $scene.Kill()
$p = Picture; $w = $p.Width; $h = $p.Height; "  picture is ${w}x$h"
if ($w -ne 501 -or $h -ne 301) { $failed += 'wrong size' } # both ends of the drag belong to it

'--- box, blur and text'
Press 0x52; Drag 50 50 200 150
Press 0x42; Drag 200 180 300 280
Press 0x54; Tap 320 60; Press 0x48; Press 0x49; Press 0x11, 0x0D
Press 0x11, 0x53; Start-Sleep 1
$p = Picture
Pixel 'edge of the box' $p 50 100 (0xe5, 0x39, 0x35)
Pixel 'inside the box' $p 125 100 (255, 0, 0)
Pixel 'blurred border' $p 250 230 (128, 0, 128) 70
Pixel 'next to the blur' $p 190 230 (255, 0, 0)
$n = 0; foreach ($x in 315..370) { foreach ($y in 40..85) { if ($p.GetPixel($x, $y).R -gt 180) { $n++ } } }
"  text covers $n pixels"; if ($n -lt 30) { $failed += 'no text' }
if ((Layers) -ne 1) { $failed += "$(Layers) files with layers after saving" }

'--- open again, delete the box, crop'
Press 0x11, 0x57; if (Editor) { $failed += 'the editor did not close' }
Tell 0x111 9; Wait-Editor
Tap 50 100; Press 0x2E
Press 0x43; Drag 10 20 410 290; Press 0x0D; Press 0x11, 0x53; Start-Sleep 1
$p = Picture; "  picture is $($p.Width)x$($p.Height)"
if ($p.Width -ne 400 -or $p.Height -ne 270) { $failed += 'wrong size after cropping' }
Pixel 'where the box was' $p 40 80 (255, 0, 0)
Pixel 'the blur is still there' $p 240 210 (128, 0, 128) 70
if ((Layers) -ne 1) { $failed += "$(Layers) files with layers after saving again" }

'--- bubble, turned around its middle'
$w = 400; $h = 270
Press 0x55; Drag 330 60 330 120; Press 0x48; Press 0x49; Press 0x11, 0x0D; Press 0x11, 0x53; Start-Sleep 1
$p = Picture
Pixel 'tail above' $p 330 80 (0xe5, 0x39, 0x35)
Pixel 'no tail at the right' $p 370 120 (0, 0, 255)
Drag 330 174 250 120; Press 0x11, 0x53; Start-Sleep 1
$p = Picture
Pixel 'no tail above' $p 330 80 (0, 0, 255)
Pixel 'tail at the right' $p 370 120 (0xe5, 0x39, 0x35)

'--- closed with unsaved changes'
Press 0x4E; Tap 60 200
Tell 0x10 0; if (-not $app.WaitForExit(8000)) { $failed += 'the app did not close'; $app.Kill() }
Pixel 'the number was saved' (Picture) 45 200 (0xe5, 0x39, 0x35)

if ($failed) { ''; 'FAILED:'; $failed; exit 1 }
'The editor works.'
