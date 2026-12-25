param($which)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
public class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
}
'@
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { "resolution: $_" }
$env:AUDTATO_AUDIO_BACKEND = 'mock'
$data = "$env:LOCALAPPDATA\AudTato"; $app = (Get-Item app\target\debug\audtato.exe).FullName
$vmFile = "$env:APPDATA\VoiceMeeterBananaDefault.xml"; $wlDir = "$env:LOCALAPPDATA\Packages\Elgato.WaveLink_g54w8ztgkx496"
$script:bad = 0
function Check($what, $ok) { if ($ok) { "PASS $what" } else { "FAIL $what"; $script:bad++ } }
function Win { for ($i = 0; $i -lt 60; $i++) { $p = Get-Process audtato -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1; if ($p) { return $p.MainWindowHandle }; Start-Sleep 1 }; throw 'no AudTato window' }
function Rect { $h = Win; [void][W]::SetForegroundWindow($h); $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r); $r }
function Shot($name) {
  $r = Rect; $b = New-Object Drawing.Bitmap ($r.Rr - $r.L), ($r.B - $r.T)
  [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L, $r.T, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $s = [Convert]::ToBase64String($m.ToArray())
  "SHOT $name $($b.Width)x$($b.Height)"
  for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }
}
function Click($x, $y, $wait = 1500) {
  $r = Rect; [void][W]::SetCursorPos($r.L + $x, $r.T + $y); Start-Sleep -Milliseconds 300
  [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds $wait
}
function Scroll($x, $y) { $r = Rect; [void][W]::SetCursorPos($r.L + $x, $r.T + $y); for ($i = 0; $i -lt 15; $i++) { [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 60 }; Start-Sleep 1 }
function Esc { [void](Rect); [Windows.Forms.SendKeys]::SendWait('{ESC}'); Start-Sleep 1 }
function Fresh($keep) {
  Get-Process audtato -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2
  if (-not $keep) { Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue }
  Start-Process $app; [void](Win); Start-Sleep 7
}
function Blue {
  $r = Rect; $b = New-Object Drawing.Bitmap 1, 760; [Drawing.Graphics]::FromImage($b).CopyFromScreen($r.L + 930, $r.T, 0, 0, $b.Size)
  for ($y = 759; $y -ge 0; $y--) { $c = $b.GetPixel(0, $y); if ($c.R -lt 40 -and $c.G -gt 80 -and $c.B -gt 200) { return ($y - 14) } }
  throw 'no blue button'
}
function Seed { python tools\temp\samples.py "$env:USERPROFILE" }
function State { Start-Sleep 3; Get-Content "$data\state.json" -Raw }
function Names($text) { ($text | ConvertFrom-Json -AsHashtable) | ConvertTo-Json -Depth 40 }

Seed; Remove-Item $wlDir -Recurse -Force
if ($which -eq 'before') {
  Fresh; Shot 'vm-1-wizard'; Click 640 480; Shot 'vm-2-wizard'
  Scroll 640 500; Shot 'vm-3-wizard'; Click 488 620 1200; Shot 'vm-4-result'
  Remove-Item $vmFile; Seed; Remove-Item $vmFile
  Fresh; Click 430 480; Shot 'wl-1-wizard'
  Seed; Fresh; Esc; Click 27 322; Click 431 162; Scroll 640 600; Shot 'settings'
  exit 0
}
Fresh; Shot 'vm-1-wizard'; Click 858 254 2500; Shot 'vm-2-review'; Scroll 640 500; Shot 'vm-3-review'
Click 905 (Blue) 4000; Click 440 (Blue) 3000; Shot 'vm-6-undone'
$u = (State | ConvertFrom-Json -AsHashtable).mixer; $k = (Get-Content "$data\profiles\Before Voicemeeter Import.json" -Raw | ConvertFrom-Json -AsHashtable).snapshot
$same = $true; foreach ($n in $k.Keys) { if (($k[$n] | ConvertTo-Json -Depth 40) -ne ($u[$n] | ConvertTo-Json -Depth 40)) { $same = $false; "differs: $n" } }
Check 'undo gives back exactly the old mixer' $same
Click 858 254 2500; Click 905 (Blue) 4000; Shot 'vm-4-next'; Esc; Start-Sleep 2; Shot 'vm-5-mixer'
$s = State; Check 'Voicemeeter names, umlaut included, came over' ($s -match "M.ller's Mic" -and $s -match 'Desktop')
Check 'Voicemeeter console is on' ($s -match '"voicemeeter_mode":\s*true')
Check 'old mixer saved' (Test-Path "$data\profiles\Before Voicemeeter Import.json")
Remove-Item $vmFile; Seed; Remove-Item $vmFile
Fresh; Shot 'wl-1-wizard'; Click 858 254 2500; Shot 'wl-2-review'; Scroll 640 500; Shot 'wl-3-review'
Click 905 (Blue) 6000; Shot 'wl-4-next'
$s = State; Check 'Wave Link apps came over' ($s -match 'Discord.exe' -and $s -match 'Spotify.exe')
Esc; Shot 'wl-5-mixer'
# over an existing setup, then undo, then damaged files, from Settings
Seed; Fresh $true; Click 27 322; Click 431 162; Scroll 640 600; Shot 'settings'
Check 'a second import on top of a setup keeps both' (Test-Path "$data\profiles\Before Wave Link 3 Import.json")
Set-Content $vmFile 'not a setup'; Remove-Item $wlDir -Recurse -Force; Fresh; Click 858 254 2500; Shot 'damaged'
"FAILED CHECKS: $script:bad"; exit $script:bad
