# Cuts a video in the video editor on a real Windows desktop and checks the new video.
# Usage: tests/trim.ps1 path\to\snapich.exe output-folder
param([string]$exe, [string]$out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $out, "$([Environment]::GetFolderPath('MyPictures'))\Snapich" | Out-Null
$out = (Resolve-Path $out).Path; $exe = (Resolve-Path $exe).Path
. $PSScriptRoot/common.ps1
Add-Type -AssemblyName System.Drawing
pip install --quiet imageio-ffmpeg
$failed = @()
$video = "$shots\Colors #1 50%.mp4"
python "$PSScriptRoot/trim.py" make $video
function Check-Parts([string]$what, [string]$file, [string[]]$parts) {
  if (-not (Test-Path $file)) { $script:failed += "${what}: no file"; Get-ChildItem (Split-Path $file) | Out-Host; return }
  python "$PSScriptRoot/trim.py" $file @parts | Out-Host
  if ($LASTEXITCODE) { $script:failed += $what }
}

'--- from the command line'
$w = [Diagnostics.Stopwatch]::StartNew()
Start-Process $exe -Wait -ArgumentList '--trim', "`"$video`"", 'parts', '1.5-3.2', '5-6.5', '6.5-7', '9.01-12'
"  took $($w.ElapsedMilliseconds) ms"; Get-Content "$shots\parts.txt" -ErrorAction Ignore
Check-Parts 'command line' "$shots\parts.mp4" '1.5-3.2', '5-7', '9.01-12'
Remove-Item "$shots\parts.*"; (Get-Item $video).LastWriteTime = Get-Date

'--- in the editor'
$app = Start-Process $exe -PassThru -ArgumentList '--background'; Start-Sleep 3
function Editor { $h = [U]::FindWindowW('SnapichVideoEditor', [NullString]::Value); if ($h -eq [IntPtr]::Zero) { return $null }; $h }
[void][U]::PostMessageW([U]::FindWindowW([NullString]::Value, 'Snapich'), 0x111, [IntPtr]9, [IntPtr]::Zero)
foreach ($i in 1..40) { if (Editor) { break }; Start-Sleep -Milliseconds 250 }; Start-Sleep 5
if (-not (Editor)) { 'FAILED: the editor did not open'; $app.Kill(); exit 1 }
$o = New-Object P; $r = New-Object R; [void][U]::ClientToScreen((Editor), [ref]$o); [void][U]::GetClientRect((Editor), [ref]$r)
"  $($r.Right)x$($r.B) at $($o.X),$($o.Y)"
$wide = $r.Right - 28; $strip = $o.Y + $r.B - 42
# The place of a time on the timeline, and the exact time of that place.
function X([double]$t) { [int]($o.X + 14 + [math]::Round($t / 12 * $wide)) }
function T([double]$t) { ((X $t) - $o.X - 14) / $wide * 12 }
function Shade($x, $y) { $b = New-Object Drawing.Bitmap 1, 1; $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($x, $y, 0, 0, $b.Size); $c = $b.GetPixel(0, 0); $g.Dispose(); $b.Dispose(); $c.G }
function Light([int]$second) { [math]::Round((20 + 18 * $second - 16) * 255 / 219) }
function Video { Shade ($o.X + $r.Right / 2) ($o.Y + 250) }
# Waits for the right picture, and says how long that took.
function Shows([string]$what, [int]$second) {
  $w = [Diagnostics.Stopwatch]::StartNew()
  do { $v = Video; $good = [math]::Abs($v - (Light $second)) -le 8; if (-not $good) { Start-Sleep -Milliseconds 10 } } until ($good -or $w.ElapsedMilliseconds -gt 4000)
  "  ${what}: $v, wanted $(Light $second), after $($w.ElapsedMilliseconds) ms"; if (-not $good) { $script:failed += "$what shows $v" }
}
Shows 'first picture' 0
$s = Shade (X 10.5) $strip; "  timeline at 10.5 s: $s, wanted $(Light 10)"; if ([math]::Abs($s - (Light 10)) -gt 12) { $failed += 'no pictures on the timeline' }
foreach ($s in (6, 1, 11, 4, 9, 3, 8, 5, 7, 2) * 6) { Move-To (X ($s + 0.5)) $strip; Button 2; Button 4; Shows "at $s.5 s" $s }
Start-Sleep 1; Shows 'a second later' 2
# Starting to play must not show any other picture in between.
$w = [Diagnostics.Stopwatch]::StartNew(); $seen = @(); Press 0x20; while ($w.ElapsedMilliseconds -lt 700) { $seen += Video }; $odd = @($seen | Where-Object { $_ -lt (Light 2) - 8 -or $_ -gt (Light 3) + 8 })
"  starting to play: $($seen.Count) looks, $($odd.Count) wrong: $odd"; if ($odd) { $failed += "starting to play shows $odd" }
Start-Sleep -Milliseconds 600; $v = Video; Press 0x20
Start-Sleep 1; $p = Video; "  paused: $p"; if ([math]::Abs($p - $v) -gt 24) { $failed += "pausing jumps from $v to $p" }
"  after playing for 2 s from 2.5 s: $v"; if ($v -lt (Light 3) - 8 -or $v -gt (Light 5) + 8) { $failed += 'it does not play' }

# Two cuts and Delete take out what is between them. Then the end is dragged from 12 to 10.3 s.
Click (X 3.3) $strip; Press 0x53; Click (X 8.2) $strip; Press 0x53; Press 0x2E
Move-To ((X 12) - 4) $strip; Button 2; Move-To (X 11) $strip; Move-To ((X 10.3) - 4) $strip; Shows 'while dragging the end' 10; Button 4
Click (X 2.5) $strip; Press 0x20; Start-Sleep -Milliseconds 700; $v = Video; "  playing over the gap: $v"; if ($v -lt (Light 8) - 8) { $failed += 'the gap was played' }
Start-Sleep 3; $a = Video; "  at the end: $a"; if ([math]::Abs($a - (Light 10)) -gt 8) { $failed += 'it did not stop at the end' }
$result = "$shots\Colors #1 50% edited.mp4"
$w.Restart(); Press 0x11, 0x53
foreach ($i in 1..120) { if (Test-Path $result) { break }; Start-Sleep -Milliseconds 250 }; "  saved after $($w.ElapsedMilliseconds) ms"
Start-Sleep 1; $parts = "0-$(T 3.3)", "$(T 8.2)-$(T 10.3)"; "  parts: $parts"
Check-Parts 'editor' $result $parts
Press 0x11, 0x57; if (Editor) { $failed += 'the editor did not close' }
$left = @(Get-ChildItem $shots -Filter *.part).Count; if ($left) { $failed += 'an unfinished file was left' }
if ($app.HasExited) { $failed += 'the app crashed' } else { $app.Kill() }
Remove-Item $result, $video -ErrorAction Ignore
if ($failed) { ''; 'FAILED:'; $failed; exit 1 }
'The video editor works.'
