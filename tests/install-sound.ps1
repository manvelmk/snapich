# Installs VB-CABLE, a virtual sound card whose output comes back as a microphone.
# Only for throwaway test machines, such as those of GitHub Actions.
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'This installs a driver. Run it only on a test machine.' }
$dir = Join-Path $env:RUNNER_TEMP 'vbcable'
Invoke-WebRequest 'https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip' -OutFile "$dir.zip"
"SHA-256: $((Get-FileHash "$dir.zip").Hash)"
Expand-Archive "$dir.zip" $dir
$setup = "$dir\VBCABLE_Setup_x64.exe"
$signature = Get-AuthenticodeSignature $setup
"Signed by: $($signature.SignerCertificate.Subject) ($($signature.Status))"
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'BUREL|VB-AUDIO') { throw 'The installer is not signed by its maker.' }
# Trust the maker's drivers, or Windows would ask.
$store = New-Object Security.Cryptography.X509Certificates.X509Store 'TrustedPublisher', 'LocalMachine'
$store.Open('ReadWrite')
Get-ChildItem "$dir\*.cat" | ForEach-Object { $c = (Get-AuthenticodeSignature $_.FullName).SignerCertificate; if ($c) { $store.Add($c) } }
$store.Close()
$p = Start-Process $setup -ArgumentList '-i', '-h' -PassThru
if (-not $p.WaitForExit(90000)) { $p.Kill(); throw 'The installer did not finish.' }
Set-Service Audiosrv -StartupType Automatic
Start-Service Audiosrv
Start-Sleep 3
Get-CimInstance Win32_SoundDevice | Format-Table Name, Status
# Let programs use the microphone.
foreach ($k in 'HKLM:\SOFTWARE', 'HKCU:\Software') { foreach ($s in '', '\NonPackaged') {
  $key = "$k\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone$s"
  New-Item $key -Force -ErrorAction Ignore | Out-Null; Set-ItemProperty $key Value Allow -ErrorAction Ignore } }
