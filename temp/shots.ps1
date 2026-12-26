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
$data = "$env:LOCALAPPDATA\AudTato"; $app = (Get-Item packages\audtato.exe).FullName; $api = 'http://127.0.0.1:1824/api/v1'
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
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $s = [Convert]::ToBase64String($m.ToArray())
  $(for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }) | Out-Host
}
function Shot($name) {
  $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  $b = New-Object Drawing.Bitmap ($r.Rr - $r.L), ($r.B - $r.T)
  $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r.L, $r.T, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png)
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


$env:AUDTATO_AUDIO_BACKEND = 'mock'
function Run($h) {
  Stop-App
  $s = Settings; $s.onboarding_completed = $true; $s.quickstart_tips_dismissed = $true; $s.support_prompt.dismissed_forever = $true
  foreach ($k in $h.Keys) { $s[$k] = $h[$k] }
  $s | ConvertTo-Json -Depth 20 | Set-Content "$data\settings.json" -Encoding utf8NoBOM
  Start-Process $app; $w = Win; Start-Sleep 4
  if (-not $h.mini_mode) { [void][W]::MoveWindow($w, 200, 60, 1296, 828, $true) }
  Start-Sleep 2
}
function Park { [void][W]::SetCursorPos(5, 1070); Start-Sleep -Milliseconds 700 }
function Patch($path, $body) { $null = Invoke-RestMethod "$api$path" -Method Patch -ContentType application/json -Body $body }
function Put($path, $body) { try { $null = Invoke-RestMethod "$api$path" -Method Put -ContentType application/json -Body $body } catch { "PUT $path $_" } }
Start-Process $app; $null = Win; Start-Sleep 8; Stop-App
Run @{}
$c = Invoke-RestMethod "$api/channels"; $c | ConvertTo-Json -Depth 30 -Compress
$by = @{}; foreach ($x in $c) { $by[$x.kind] = $x.id }
Patch "/channels/$($by.game)" '{"monitor_gain_db":-3,"stream_gain_db":-9}'
Put "/channels/$($by.game)/source" '{"type":"application","process_name":"VALORANT-Win64-Shipping.exe","isolated_device_id":"cable","isolated_device_name":"CABLE Input (VB-Audio Virtual Cable)"}'
Patch "/channels/$($by.music)" '{"monitor_gain_db":-6,"stream_gain_db":-6}'
Put "/channels/$($by.music)/source" '{"type":"application","process_name":"Spotify.exe","isolated_device_id":"cable","isolated_device_name":"CABLE Input (VB-Audio Virtual Cable)"}'
Patch "/channels/$($by.voice_chat)" '{"monitor_gain_db":-1,"stream_gain_db":-6}'
Put "/channels/$($by.voice_chat)/source" '{"type":"application","process_name":"Discord.exe","isolated_device_id":"cable","isolated_device_name":"CABLE Input (VB-Audio Virtual Cable)"}'
Patch "/channels/$($by.browser)" '{"monitor_gain_db":-8,"stream_gain_db":-18}'
Put "/channels/$($by.browser)/source" '{"type":"application","process_name":"chrome.exe","isolated_device_id":"cable","isolated_device_name":"CABLE Input (VB-Audio Virtual Cable)"}'
Patch "/channels/$($by.mic)" '{"route_to_stream":true,"stream_gain_db":0}'
try { $null = Invoke-RestMethod "$api/channels/$($by.mic)/preset" -Method Post -ContentType application/json -Body '{"preset":"broadcast"}' } catch { "preset $_" }
foreach ($k in 'game', 'music', 'voice_chat', 'browser') { Patch "/channels/$($by[$k])" '{"route_to_monitor":true,"route_to_stream":true}' }
Patch "/channels/$($by.music)" '{"stream_muted":true}'
$null = Invoke-RestMethod "$api/channels/$($by.system)" -Method Delete
Invoke-RestMethod "$api/channels" | ConvertTo-Json -Depth 30 -Compress
Start-Sleep 6; Park; Shot 'mixer'
Click 35 226; Start-Sleep 1; Click 640 150; Start-Sleep 7; Park; Shot 'effects'
Click 35 130; Park; Shot 'soundboard'
foreach ($t in 'catppuccin_mocha', 'catppuccin_macchiato', 'catppuccin_frappe', 'catppuccin_latte', 'tokyo_night', 'nord', 'dracula', 'gruvbox_dark', 'rose_pine', 'everforest_dark', 'wave_charcoal', 'studio_light', 'midnight_slate', 'warm_carbon', 'emerald_console', 'rosewood_studio') { Run @{ theme_id = $t }; Park; Shot "theme-$t" }
Run @{ theme_id = 'obsidian_pro' }; Click 1118 90; Start-Sleep 3; Park; Shot 'potato'
'done'
