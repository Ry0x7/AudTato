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

'== A. first install of the new version'
Install $new '/CURRENTUSER'; $null = Win; Start-Sleep 6
Check 'new version installed' ((Get-Item $app).VersionInfo.FileVersion -like '0.2.9*')
Check 'answers on its local port' ((Invoke-RestMethod "$api/state") -ne $null)
Shot 'fresh-1'; Next; Shot 'fresh-2'; Next; Shot 'fresh-3'; Next; Shot 'fresh-4'; Next; Start-Sleep 3; Shot 'fresh-done'
Check 'wizard finished and remembered' ((Settings).onboarding_completed -eq $true)
Stop-App; Start-Process $app; $null = Win; Start-Sleep 5; Shot 'fresh-reopened'
Check 'wizard stays closed after reopening' ((Settings).onboarding_completed -eq $true)
Stop-App; Remove-Item $data -Recurse -Force

'== A2. wizard, coming from Voicemeeter'
New-Item -ItemType Directory -Force "$env:APPDATA\Elgato\WaveLink" | Out-Null
'{"inputs":[{"name":"Mic","effects":[{"name":"ReaEQ","pluginPath":"C:\\VST3\\ReaEQ.vst3"}]}]}' | Set-Content "$env:APPDATA\Elgato\WaveLink\MixerConfiguration.json"
Start-Process $app; $null = Win; Start-Sleep 5; Click 640 470; Shot 'vm-1'; Next; Next; Shot 'vm-3'; Next; Next; Start-Sleep 3; Shot 'vm-done'
Check 'Voicemeeter path finished and remembered' ((Settings).onboarding_completed -eq $true -and (Settings).voicemeeter_mode -eq $true)
Stop-App; Remove-Item $data -Recurse -Force

'== B. update from the released 0.2.8'
$old = "$env:RUNNER_TEMP\AudTato-Setup-0.2.8-x64.exe"
Invoke-WebRequest 'https://github.com/Ry0x7/AudTato/releases/download/v0.2.8/AudTato-Setup-0.2.8-x64.exe' -OutFile $old
$un = Get-Item "$env:LOCALAPPDATA\Programs\AudTato\unins000.exe"; Start-Process $un -ArgumentList '/VERYSILENT'; Start-Sleep 8
Install $old '/CURRENTUSER'; $null = Win; Start-Sleep 6
Check '0.2.8 installed' ((Get-Item $app).VersionInfo.FileVersion -like '0.2.8*')
Shot 'old-1'
$all = Invoke-RestMethod "$api/channels"; $ch = $all[0]
$null = Invoke-RestMethod "$api/channels/$($ch.id)" -Method Patch -ContentType application/json -Body '{"name":"Kept name"}'
$null = Invoke-RestMethod "$api/channels" -Method Post -ContentType application/json -Body '{"name":"Kept channel","kind":"custom"}'
Start-Sleep 6; Stop-App
$s = Settings; $s.onboarding_completed = $true; $s.theme_id = 'nord'; $s.accent_color = 'mint'; $s.close_to_tray = $true; $s.auto_update = $false
$s.keybinds[0].modifiers = 3; $s.keybinds[0].vk = 0x78; $s.keybinds[0].label = 'Ctrl+Alt+F9'
$s | ConvertTo-Json -Depth 20 | Set-Content "$data\settings.json" -Encoding utf8NoBOM
Start-Process $app; $null = Win; Start-Sleep 6; Shot 'old-in-use'
$before = Settings; $chBefore = Invoke-RestMethod "$api/channels" | ConvertTo-Json -Depth 30
Check '0.2.8 took the test settings' ($before.theme_id -eq 'nord' -and $chBefore -match 'Kept channel')
Install $new; $null = Win; Start-Sleep 8
Check 'updated while running and reopened' ((Get-Item $app).VersionInfo.FileVersion -like '0.2.9*')
$after = Settings; $chAfter = Invoke-RestMethod "$api/channels" | ConvertTo-Json -Depth 30
foreach ($k in $before.Keys) {
  $x = $before[$k] | ConvertTo-Json -Depth 20 -Compress; $y = $after[$k] | ConvertTo-Json -Depth 20 -Compress
  if ($x -ne $y) { "CHANGED $k : $x -> $y"; if ($k -ne 'support_prompt') { $script:bad++ } }
}
Check 'same channels after the update' ($chBefore -eq $chAfter)
if ($chBefore -ne $chAfter) { Compare-Object ($chBefore -split "`n") ($chAfter -split "`n") | Select-Object -First 30 | Out-String }
Check 'one AudTato running' (@(Get-Process audtato).Count -eq 1)
Shot 'updated'
'== C. diagnostic report'
Click 35 322; Start-Sleep 2; Shot 'settings'
"FAILED CHECKS: $script:bad"
exit $script:bad
