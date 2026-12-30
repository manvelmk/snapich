# Using a Windows desktop with a simulated keyboard and mouse. Shared by the other scripts.
# On the recording bar, Pause is 120 and Stop 40 pixels from the right edge.
Add-Type @"
using System; using System.Runtime.InteropServices;
public struct R { public int L, T, Right, B; } public struct P { public int X, Y; }
public static class U {
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder t, int n);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(P p);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool GetWindowDisplayAffinity(IntPtr h, out uint a);
}
"@
function Press([byte[]]$keys) {
  foreach ($k in $keys) { [U]::keybd_event($k, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 30 }
  [array]::Reverse($keys); foreach ($k in $keys) { [U]::keybd_event($k, 0, 2, [UIntPtr]::Zero) }
  Start-Sleep -Milliseconds 700
}
# Programs see a real movement, whose length Windows may change. After it, the mouse is put in the exact place.
function Move-To($x, $y) {
  [void][U]::SetCursorPos($x, $y); [U]::mouse_event(1, 1, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40
  [void][U]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 60
}
function Button($flag) { [U]::mouse_event($flag, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 80 }
function Click($x, $y) { Move-To $x $y; Button 2; Button 4; Start-Sleep -Milliseconds 300 }
function Bar { $h = [U]::FindWindowW('SnapichBar', [NullString]::Value); if ($h -eq [IntPtr]::Zero) { return $null }; $r = New-Object R; [void][U]::GetWindowRect($h, [ref]$r); $r }
$shots = Join-Path ([Environment]::GetFolderPath('MyPictures')) 'Snapich'
$capture = 0x11, 0x12, 0x53 # Ctrl+Alt+S
function Newest { Get-ChildItem $shots -Filter *.mp4 | Sort-Object LastWriteTime | Select-Object -Last 1 }
function Wait-Saved { foreach ($i in 1..40) { if (-not (Bar)) { return }; Start-Sleep -Milliseconds 250 }; $script:failed += 'the bar did not go away' }
function Take([string]$name, [double]$seconds) { $f = Newest; if ($f) { Move-Item $f.FullName "$out\$name.mp4" }; Check $name $seconds }
