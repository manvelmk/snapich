# Records a window that flashes every second while a beep plays every second, and checks that both come out
# together. Usage: tests/sound.ps1 path\to\snapich.exe output-folder
param([string]$exe, [string]$out)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $out | Out-Null
$out = (Resolve-Path $out).Path; $exe = (Resolve-Path $exe).Path
. $PSScriptRoot/common.ps1
$failed = @()
function Check([string]$name, [double]$seconds) { }
function Measure-Sync([string]$name, [string[]]$rules) {
  python "$PSScriptRoot/sound.py" "$out\$name.mp4" @rules | Out-Host
  if ($LASTEXITCODE) { $script:failed += $name }
}
python "$PSScriptRoot/sound.py" beep "$out\beep.wav"
$env:BEEP = "$out\beep.wav"
$scene = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-Command', @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$f = New-Object Windows.Forms.Form -Property @{ Text='Flash'; StartPosition='Manual'; Left=150; Top=120; Width=500; Height=360; TopMost=$true; BackColor='Black' }
$p = New-Object Media.SoundPlayer $env:BEEP; $p.Load()
$w = New-Object Diagnostics.Stopwatch; $script:was = $false
$t = New-Object Windows.Forms.Timer -Property @{ Interval=1 }
$t.add_Tick({
  if (-not $w.IsRunning) { $p.Play(); $w.Start() }
  $on = $w.ElapsedMilliseconds % 1000 -lt 200
  if ($on -ne $script:was) { $script:was = $on; $f.BackColor = if ($on) { 'White' } else { 'Black' }; $f.Refresh() }
}); $t.Start()
[Windows.Forms.Application]::Run($f)
'@
Start-Sleep 5
$o = New-Object P; [void][U]::ClientToScreen([U]::FindWindowW([NullString]::Value, 'Flash'), [ref]$o)
$settings = "$env:APPDATA\Snapich\settings.txt"
New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
function Start-App([int]$sound, [int]$microphone) {
  "sound=$sound`r`nmicrophone=$microphone" | Set-Content $settings
  $script:app = Start-Process $exe -PassThru -ArgumentList '--background'; Start-Sleep 3
}
function Record-Area {
  Press $capture; Press 0x56
  Move-To ($o.X + 20) ($o.Y + 20); Button 2; Move-To ($o.X + 200) ($o.Y + 200); Move-To ($o.X + 420) ($o.Y + 300); Button 4
}
function Stop-Recording { Press $capture; Wait-Saved }

"--- the computer's sound, with a pause"
Start-App 1 0; Record-Area; Start-Sleep 5
$r = Bar; Click ($r.Right - 120) ($r.T + 20); Start-Sleep -Milliseconds 2300; Click ($r.Right - 120) ($r.T + 20)
Start-Sleep 4; Stop-Recording; Take sound 9
Measure-Sync sound 'beeps=7', 'sync'

'--- the sound switched off halfway'
Record-Area; Start-Sleep 4; $r = Bar; Click ($r.L + 135) ($r.T + 20); Start-Sleep 4; Stop-Recording; Take switched 8
Measure-Sync switched 'beeps=3', 'quiet-after=6'
if (-not (Select-String -Quiet 'sound=0' $settings)) { $failed += 'the switch was not remembered' }
$app.Kill(); Start-Sleep 1

'--- parts of it'
Start-Process $exe -Wait -ArgumentList '--trim', "$out\sound.mp4", 'cut', '1.5-4.3', '6.1-8.9'; Get-Content "$out\cut.txt" -ErrorAction Ignore
Measure-Sync cut 'beeps=4'

'--- the microphone only'
Start-App 0 1; Record-Area; Start-Sleep 5; Stop-Recording; Take microphone 5
Measure-Sync microphone 'beeps=4', 'sync'
$app.Kill(); Start-Sleep 1

'--- both, straight from the command line'
Start-Process $exe -Wait -ArgumentList '--record', "$out\both.mp4", '5', 'Flash', 'mic'
Get-Content "$out\both.txt" 
Measure-Sync both 'beeps=3', 'echo'

$scene.Kill()
if ($failed) { ''; 'FAILED:'; $failed; exit 1 }
'All sound is right.'
