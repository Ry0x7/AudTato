$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int t, bool p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
}
'@
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { "resolution: $_" }
Start-Sleep 2
$env:AUDTATO_AUDIO_BACKEND = 'mock'
$data = "$env:LOCALAPPDATA\AudTato"; $app = (Get-Item app\target\debug\audtato.exe).FullName
$v = (Get-Item $app).VersionInfo
"NAME description='$($v.FileDescription)' product='$($v.ProductName)' version='$($v.FileVersion)'"
function Win { for ($i = 0; $i -lt 60; $i++) { $p = Get-Process audtato -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1; if ($p) { return $p.MainWindowHandle }; Start-Sleep 1 }; throw 'no AudTato window' }
function Rect { $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r); $r }
function Emit($name, $x, $y, $w, $t) {
  $b = New-Object Drawing.Bitmap $w, $t
  [Drawing.Graphics]::FromImage($b).CopyFromScreen($x, $y, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $s = [Convert]::ToBase64String($m.ToArray())
  "SHOT $name $($b.Width)x$($b.Height)"
  for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }
}
function Shot($name) { $r = Rect; Emit $name $r.L $r.T ($r.Rr - $r.L) ($r.B - $r.T) }
function Click($x, $y, $wait = 1200) {
  $r = Rect; [void][W]::SetCursorPos($r.L + $x, $r.T + $y); Start-Sleep -Milliseconds 250
  [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 150
  [void][W]::SetCursorPos($r.L + 700, $r.T + 4); Start-Sleep -Milliseconds $wait
}
function Scroll($n = 6) { $r = Rect; [void][W]::SetCursorPos($r.L + 640, $r.T + 700); for ($i = 0; $i -lt $n; $i++) { [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 60 }; Start-Sleep 1 }
function Key($k) { [void](Rect); [Windows.Forms.SendKeys]::SendWait($k); Start-Sleep 1 }
function Fresh {
  Get-Process audtato -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2
  Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
  Start-Process $app; $h = Win; Start-Sleep 6; [void][W]::MoveWindow($h, 100, 10, 1280, 1000, $true); Start-Sleep 2
}
function Blue {
  $r = Rect; $t = $r.B - $r.T; $b = New-Object Drawing.Bitmap 1, $t; [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L + 930, $r.T, 0, 0, $b.Size)
  for ($y = $t - 1; $y -ge 0; $y--) { $c = $b.GetPixel(0, $y); if ($c.R -lt 40 -and $c.G -gt 80 -and $c.B -gt 200) { return ($y - 12) } }
  throw 'no blue button'
}
Fresh
Shot 'wizard-1'
foreach ($n in 2..4) { Click 905 (Blue) 1500; Shot "wizard-$n" }
Click 905 (Blue) 3000; Shot 'mixer-wavelink'
$page = @{ soundboard = 131; recorder = 179; effects = 227; routing = 275; settings = 322 }
Click 27 131; Shot 'soundboard'
Click 27 179; Shot 'recorder'
Click 27 275; Shot 'routing-1'; Scroll 8; Shot 'routing-2'; Scroll 8; Shot 'routing-3'
Click 27 322; Start-Sleep 1; Shot 'settings-1'
foreach ($n in 2..7) { Scroll 7; Shot "settings-$n" }
Click 27 227; Shot 'effects-1'; foreach ($n in 2..5) { Scroll 6; Shot "effects-$n" }
Key '{F1}'; Shot 'help-1'
foreach ($x in 544, 650, 750, 842) { Click $x 294; Shot "help-x$x" }
Key '{ESC}'
Click 27 83; Click 1090 91 4000; Shot 'mixer-potato'; Click 700 4
Click 27 275; Shot 'routing-potato'; Click 27 83
# what Windows itself shows
Start-Process taskmgr; Start-Sleep 8
$t = Get-Process taskmgr | Select-Object -First 1; "TASKMGR $($t.MainWindowTitle)"
Emit 'taskmgr' 0 0 1920 1080
