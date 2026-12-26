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
$data = "$env:LOCALAPPDATA\AudTato"; $app = (Get-Item new.exe).FullName
$v = (Get-Item $app).VersionInfo
"NAME description='$($v.FileDescription)' product='$($v.ProductName)' version='$($v.FileVersion)'"
function Win { for ($i = 0; $i -lt 60; $i++) { $p = Get-Process old, new -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1; if ($p) { return $p.MainWindowHandle }; Start-Sleep 1 }; throw 'no AudTato window' }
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
  Get-Process old, new -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2
  Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
  Start-Process $app; $h = Win; Start-Sleep 6; [void][W]::MoveWindow($h, 100, 10, 1280, 1000, $true); Start-Sleep 2
}
function Blue {
  $r = Rect; $t = $r.B - $r.T; $b = New-Object Drawing.Bitmap 1, $t; [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L + 930, $r.T, 0, 0, $b.Size)
  for ($y = $t - 1; $y -ge 0; $y--) { $c = $b.GetPixel(0, $y); if ($c.R -lt 40 -and $c.G -gt 80 -and $c.B -gt 200) { return ($y - 12) } }
  throw 'no blue button'
}
foreach ($round in 1..3) { foreach ($b in 'old', 'new') {
  $app = (Get-Item "$b.exe").FullName
  Get-Process old, new -ErrorAction SilentlyContinue | Stop-Process -Force
  Fresh; foreach ($k in 1..4) { Click 905 (Blue) 1500 }
  Start-Sleep 5; $p = Get-Process $b; $a = $p.TotalProcessorTime.TotalSeconds; Start-Sleep 10; $p.Refresh()
  "NAME cpu round $round $b $([Math]::Round(($p.TotalProcessorTime.TotalSeconds - $a) * 10, 1))% of one core"
} }
