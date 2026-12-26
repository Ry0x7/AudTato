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
$new = ''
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

'== update from inside 0.2.9'
$old = "$env:RUNNER_TEMP\AudTato-Setup-0.2.9-x64.exe"
Invoke-WebRequest 'https://github.com/Ry0x7/AudTato/releases/download/v0.2.9/AudTato-Setup-0.2.9-x64.exe' -OutFile $old
Install $old '/CURRENTUSER'; $null = Win; Start-Sleep 5; Stop-App
Check '0.2.9 installed' ((Get-Item $app).VersionInfo.FileVersion -like '0.2.9*')
$s = Settings; $s.onboarding_completed = $true; $s.auto_update = $true; $s | ConvertTo-Json -Depth 20 | Set-Content "$data\settings.json" -Encoding utf8NoBOM
Start-Process $app; $null = Win; Start-Sleep 6
$null = Invoke-RestMethod "$api/channels" -Method Post -ContentType application/json -Body '{"name":"Kept channel","kind":"custom"}'; Start-Sleep 5
Click 35 322; Click 606 143; Wheel 40; Shot 'u1-found'
$y = Blue 1120; Click 1120 $y; Start-Sleep 2; Shot 'u2-pressed'
for ($i = 0; $i -lt 60; $i++) { Start-Sleep 1; if ((Get-Item $app -ErrorAction SilentlyContinue).VersionInfo.FileVersion -like '0.3.0*') { break } }
Start-Sleep 8; $null = Win
Check 'AudTato updated itself to 0.3.0 and reopened' ((Get-Item $app).VersionInfo.FileVersion -like '0.3.0*')
Check 'channels kept' ((Invoke-RestMethod "$api/channels" | ConvertTo-Json -Depth 30) -match 'Kept channel')
Check 'settings kept' ((Settings).onboarding_completed -and (Settings).auto_update)
Shot 'u3-updated'
"FAILED CHECKS: $script:bad"
exit $script:bad
