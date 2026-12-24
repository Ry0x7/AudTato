$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
}
'@
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { "resolution: $_" }
$data = "$env:LOCALAPPDATA\AudTato"; $app = "$env:LOCALAPPDATA\Programs\AudTato\audtato.exe"; $api = 'http://127.0.0.1:1824/api/v1'
$new = (Get-Item packages\AudTato-Setup-*-x64.exe).FullName
$script:bad = 0
function Check($what, $ok) { if ($ok) { "PASS $what" } else { "FAIL $what"; $script:bad++ } }
function Win {
  for ($i = 0; $i -lt 60; $i++) {
    $p = Get-Process audtato -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($p) { return $p.MainWindowHandle }
    Start-Sleep 1
  }
  Screen 'nowindow'; throw 'no AudTato window'
}
function Screen($name) {
  $b = New-Object Drawing.Bitmap 1920, 1080; [Drawing.Graphics]::FromImage($b).CopyFromScreen(0, 0, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Jpeg); $s = [Convert]::ToBase64String($m.ToArray())
  $(for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }) | Out-Host
}
function Shot($name) {
  $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap ($r.Rr - $r.L), ($r.B - $r.T)
  $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r.L, $r.T, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Jpeg)
  $s = [Convert]::ToBase64String($m.ToArray()); "SHOT $name $($b.Width)x$($b.Height)"
  for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }
}
function Click($x, $y) {
  $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  [void][W]::SetCursorPos($r.L + $x, $r.T + $y); Start-Sleep -Milliseconds 300
  [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 1200
}
function Next {
  $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap 1, 420; [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L + 868, $r.T + 340, 0, 0, $b.Size)
  for ($y = 419; $y -ge 0; $y--) { $c = $b.GetPixel(0, $y); if ($c.R -lt 40 -and $c.G -gt 80 -and $c.B -gt 200) { Click 904 (340 + $y - 14); return } }
  'no blue button found'
}
function Stop-App { Get-Process audtato -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2 }
function Install($exe, $more = '/SILENT') { $p = Start-Process $exe -ArgumentList $more, '/SILENT', '/CLOSEAPPLICATIONS', '/RESTARTAPPLICATIONS' -PassThru; $null = $p.Handle; if (-not $p.WaitForExit(60000)) { Screen 'hang'; throw 'setup hangs' }; "exit $($p.ExitCode)" }
function Settings { Get-Content "$data\settings.json" -Raw | ConvertFrom-Json -AsHashtable }


function Wheel($n) { $h = Win; $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r); [void][W]::SetCursorPos($r.L + 640, $r.T + 330); Start-Sleep -Milliseconds 300; 1..$n | ForEach-Object { [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 40 }; Start-Sleep 1 }
function Blue($x) {
  $h = Win; $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap 1, 600; [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L + $x, $r.T + 170, 0, 0, $b.Size)
  for ($y = 599; $y -ge 0; $y--) { $c = $b.GetPixel(0, $y); if ($c.R -lt 40 -and $c.G -gt 80 -and $c.B -gt 200) { return 170 + $y - 10 } }
  Shot 'noblue' | Out-Host; throw "no blue button at $x"
}
'== report card'
Install $new '/CURRENTUSER'; $null = Win; Start-Sleep 5; Stop-App
$s = Settings; $s.onboarding_completed = $true; $s | ConvertTo-Json -Depth 20 | Set-Content "$data\settings.json" -Encoding utf8NoBOM
Start-Process $app; $null = Win; Start-Sleep 5
Click 35 322; Click 333 165; Wheel 40; Shot 'r1-card'
$y = Blue 1120; Click 1120 $y; Start-Sleep 4; Wheel 40; Shot 'r2-report'
$y = Blue 200; Set-Clipboard 'empty'; Click 230 $y; Shot 'r3-copied'
$t = (Get-Clipboard) -join "`n"
Check 'copied report has the version and sections' ($t -match '0\.2\.9' -and $t -match 'Engine' -and $t -match 'Routing' -and $t -match 'Recent log')
Check 'report hides the Windows user folder' (-not $t.Contains($env:USERPROFILE))
$t
$save = "$env:USERPROFILE\Documents\audtato-report.txt"
Click 345 $y; Start-Sleep 3; Screen 'r4-dialog'; [Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep 3; Shot 'r5-saved'
Check 'report saved as a file' (Test-Path $save)
if (Test-Path $save) { Check 'saved file is the report' ((Get-Content $save -Raw) -match 'Recent log') }
"FAILED CHECKS: $script:bad"
exit $script:bad
