param($edition)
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
$data = "$env:LOCALAPPDATA\AudTato"; $app = (Get-Item app\target\debug\audtato.exe).FullName
# $vmFile = "$env:APPDATA\VoiceMeeterBananaDefault.xml"; $wlDir = "$env:LOCALAPPDATA\Packages\Elgato.WaveLink_g54w8ztgkx496"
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
$inst = if ($edition -eq 'all') { 'potato' } else { $edition }
$page = @{ standard='index.htm'; banana='banana.htm'; potato='potato.htm' }[$inst]
$kind = @{ standard=1; banana=2; potato=3 }[$inst]
$html = (Invoke-WebRequest "https://vb-audio.com/Voicemeeter/$page" -UserAgent 'Mozilla/5.0').Content
$urls = [regex]::Matches($html, 'https?://[^"''\s<>]+?\.(zip|exe)') | ForEach-Object Value | Sort-Object -Unique
"LINKS on ${page}:"; $urls
$pat = @{ standard='/VoicemeeterSetup_v1'; banana='/VoicemeeterSetup_v2'; potato='/Voicemeeter8?Setup' }[$inst]
$url = $urls | Where-Object { $_ -match $pat } | Sort-Object { $_ -match '\.zip$' } -Descending | Select-Object -First 1
if (-not $url) { throw "no installer link for $edition" }
if (([uri]$url).Host -notmatch '(^|\.)vb-audio\.com$') { throw "unexpected host $url" }
"USING $url"
$d = "$env:RUNNER_TEMP\vm"; mkdir $d | Out-Null
$f = "$d\" + ([uri]$url).Segments[-1]; Invoke-WebRequest $url -OutFile $f
if ($f -match '\.zip$') { Expand-Archive $f $d; $f = (Get-ChildItem $d -Recurse -Filter *.exe | Select-Object -First 1).FullName }
$s = Get-AuthenticodeSignature $f; "$($s.Status) $($s.SignerCertificate.Subject)"
if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'BUREL|VB-?AUDIO') { throw 'unexpected signer' }
Start-Service audiosrv, AudioEndpointBuilder
$p = Start-Process $f -ArgumentList '-i','-h' -PassThru; if (-not $p.WaitForExit(90000)) { 'installer still open' }; Start-Sleep 5
$dir = 'C:\Program Files (x86)\VB\Voicemeeter'
Get-ChildItem $dir | Select-Object -Expand Name | Out-String
Add-Type @"
using System; using System.Runtime.InteropServices;
public class V { const string D = @"C:\Program Files (x86)\VB\Voicemeeter\VoicemeeterRemote64.dll";
 [DllImport(D)] public static extern int VBVMR_Login();
 [DllImport(D)] public static extern int VBVMR_Logout();
 [DllImport(D)] public static extern int VBVMR_RunVoicemeeter(int k);
 [DllImport(D)] public static extern int VBVMR_GetVoicemeeterType(ref int k);
 [DllImport(D)] public static extern int VBVMR_GetVoicemeeterVersion(ref int k);
 [DllImport(D)] public static extern int VBVMR_IsParametersDirty();
 [DllImport(D, CharSet=CharSet.Ansi)] public static extern int VBVMR_SetParameterFloat(string n, float v);
 [DllImport(D, CharSet=CharSet.Ansi)] public static extern int VBVMR_GetParameterFloat(string n, ref float v);
 [DllImport(D)] public static extern int VBVMR_SetParameterStringW([MarshalAs(UnmanagedType.LPStr)] string n, [MarshalAs(UnmanagedType.LPWStr)] string v);
 [DllImport(D)] public static extern int VBVMR_Output_GetDeviceNumber();
 [DllImport(D)] public static extern int VBVMR_Input_GetDeviceNumber();
}
"@

Add-Type @'
using System; using System.Runtime.InteropServices;
public class Q { [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
 [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int t, bool r); }
'@
function Emit($name, $b) {
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $s = [Convert]::ToBase64String($m.ToArray()); "SHOT $name $($b.Width)x$($b.Height)"
  for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }
}
$kinds = @{ standard=1; banana=2; potato=3 }
$exes = @{ standard='voicemeeter','voicemeeter_x64'; banana='voicemeeterpro','voicemeeterpro_x64'; potato='voicemeeter8','voicemeeter8x64' }
function VmStart($e) { [void][V]::VBVMR_Login(); [void][V]::VBVMR_RunVoicemeeter($kinds[$e]); Start-Sleep 12; [void][V]::VBVMR_Logout(); [void][V]::VBVMR_Login(); Start-Sleep 2; $k = 0; [void][V]::VBVMR_GetVoicemeeterType([ref]$k); $v = 0; [void][V]::VBVMR_GetVoicemeeterVersion([ref]$v); "REAL APP $e type $k version $($v -shr 24).$(($v -shr 16) -band 255).$(($v -shr 8) -band 255).$($v -band 255)" }
function VmStop { [void][V]::VBVMR_SetParameterFloat('Command.Shutdown', 1); Start-Sleep 8; [void][V]::VBVMR_Logout(); Get-Process $exes.Values.ForEach({ $_ }) -ErrorAction SilentlyContinue | ForEach-Object { "still running $($_.Name)" } }
function VmShot($e, $name) { $p = Get-Process $exes[$e] -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1; if (-not $p) { 'no Voicemeeter window'; return }
  $r = New-Object W+R; [void][W]::GetWindowRect($p.MainWindowHandle, [ref]$r); "window $($r.L) $($r.T) $($r.Rr) $($r.B)"; if ($r.Rr - $r.L -lt 100) { return }
  $b = New-Object Drawing.Bitmap ($r.Rr - $r.L), ($r.B - $r.T); $g = [Drawing.Graphics]::FromImage($b); $dc = $g.GetHdc(); [void][Q]::PrintWindow($p.MainWindowHandle, $dc, 2); $g.ReleaseHdc($dc); Emit $name $b }
function F($n, $x) { $r = [V]::VBVMR_SetParameterFloat($n, $x); if ($r) { "set $n = $x gave $r" } }
function T($n, $x) { $r = [V]::VBVMR_SetParameterStringW($n, $x); if ($r) { "set $n = $x gave $r" } }
$names = 'Müller''s Mic','Guitar & Amp','Capture <TV>','Phone','Spare','Desktop','Game','Chat <3'
function VmFill($e) {
  $hw = @{ standard=2; banana=3; potato=5 }[$e]; $virt = $kinds[$e]; $a = @{ standard=1; banana=3; potato=5 }[$e]; $b = $virt
  for ($i = 0; $i -lt $hw + $virt; $i++) {
    T "Strip[$i].Label" $names[$(if ($i -lt $hw) { $i } else { 5 + $i - $hw })]
    F "Strip[$i].Gain" (-3.5 - 2 * $i); F "Strip[$i].Mute" ($i % 3 -eq 1)
    if ($e -eq 'standard') { F "Strip[$i].A1" ($i -ne 1); F "Strip[$i].B1" ($i -ne 2) }
    else { for ($j = 1; $j -le $a; $j++) { F "Strip[$i].A$j" (($i + $j) % 2 -eq 0) }; for ($j = 1; $j -le $b; $j++) { F "Strip[$i].B$j" (($i + $j) % 3 -eq 0) } }
  }
  for ($i = 0; $i -lt $(if ($e -eq 'standard') { 2 } else { $a + $b }); $i++) { F "Bus[$i].Gain" (-1.5 * $i - 1); F "Bus[$i].Mute" ($i -eq 1); T "Bus[$i].Label" "Mix $($i+1)" }
  if ($e -eq 'potato') { F 'Strip[2].GainLayer[1]' -20; F 'Strip[7].GainLayer[6]' -30 }
  Start-Sleep 3
}
$def = @{ standard="$env:APPDATA\VoiceMeeterDefault.xml"; banana="$env:APPDATA\VoiceMeeterBananaDefault.xml"; potato="$env:APPDATA\VoiceMeeterPotatoDefault.xml" }
function Same($file, $what) { Start-Sleep 3; $o = python tools\temp\compare.py state $file "$data\state.json"; $ok = $LASTEXITCODE -eq 0; $o | Where-Object { $_ -notmatch '^\{' }; Check $what $ok }
function State { Start-Sleep 3; Get-Content "$data\state.json" -Raw }
$want = 'Voicemeeter Input','Voicemeeter AUX Input','Voicemeeter VAIO3 Input'
function Devices($n) {
  $ends = Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render' | ForEach-Object { $q = Get-ItemProperty "$($_.PSPath)\Properties"; [pscustomobject]@{ id = "{0.0.0.00000000}.$($_.PSChildName)".ToLower(); name = $q.'{a45c254e-df1c-4efd-8020-67d146a850e0},2' } }
  $virt = (Get-Content "$data\state.json" -Raw | ConvertFrom-Json).mixer.channels | Select-Object -Last $n
  $i = 0; foreach ($c in $virt) { $id = "$($c.source.device_id)".ToLower(); $name = ($ends | Where-Object { $id -and $_.id -eq $id } | Select-Object -First 1).name; Check "$($c.name) plays $name" ("$name".Equals($want[$i])); $i++ }
}
function UndoSame($what) {
  $u = (State | ConvertFrom-Json -AsHashtable).mixer; $k = (Get-Content "$data\profiles\Before Voicemeeter Import.json" -Raw | ConvertFrom-Json -AsHashtable).snapshot
  $same = $true; foreach ($n in $k.Keys) { if (($k[$n] | ConvertTo-Json -Depth 40) -ne ($u[$n] | ConvertTo-Json -Depth 40)) { $same = $false; "differs: $n" } }; Check $what $same
}
"ENDPOINTS"; Get-PnpDevice -Class AudioEndpoint -Status OK | ForEach-Object { "  $($_.FriendlyName)" }
"READY $(Get-Date -Format HH:mm:ss)"
if ($edition -eq 'all') {
  foreach ($e in 'standard','banana','potato') { VmStart $e; VmFill $e; VmStop }
  Copy-Item $def.banana "$env:USERPROFILE\Documents\Late night.xml"
  Set-Content "$env:USERPROFILE\Documents\Voicemeeter\MacroButtonConfig.xml" '<MacroButtonMap/>'
  Get-ChildItem $env:APPDATA, "$env:USERPROFILE\Documents" -Recurse -Filter *.xml | ForEach-Object FullName
  Fresh; Shot 'all-wizard'; Click 27 322; Esc; Click 27 322; Click 431 162; Scroll 640 600; Shot 'all-settings'
  # each row in the wizard in turn
  $files = $def.potato, $def.banana, $def.standard, "$env:USERPROFILE\Documents\Late night.xml"
  $ys = 181, 231, 281, 331
  for ($n = 0; $n -lt 4; $n++) { Fresh; Click 858 $ys[$n] 3000; Shot "all-review-$n"; Click 905 (Blue) 4000; Same $files[$n] "row $($n+1) is $([IO.Path]::GetFileNameWithoutExtension($files[$n]))"; Click 440 (Blue) 3000; UndoSame "undo of row $($n+1)" }
  # their own file, picked by hand from another place
  New-Item 'C:\setups' -ItemType Directory | Out-Null; Copy-Item $def.potato 'C:\setups\my old mixer.xml'
  Fresh; Click 27 322; Esc; Click 27 322; Click 431 162; Scroll 640 600; Click 1095 328 4000; [Windows.Forms.SendKeys]::SendWait('C:\setups\my old mixer.xml{ENTER}'); Start-Sleep 4; Shot 'all-picked'; Click 905 (Blue) 4000; Same 'C:\setups\my old mixer.xml' 'a file picked by hand from C:\setups'
  "PROFILES $((Get-ChildItem "$data\profiles").Name -join ', ')"
  "FAILED CHECKS: $script:bad"; exit $script:bad
}
Get-ChildItem $env:APPDATA, "$env:USERPROFILE\Documents" -Recurse -Filter '*oicemeeter*.xml' -ErrorAction SilentlyContinue | ForEach-Object { "already there: $($_.FullName)" }
Fresh; Shot "$edition-1-never-saved"
VmStart $edition; VmFill $edition; VmShot $edition "$edition-0-real"; VmStop
Check 'the real app wrote its file' (Test-Path $def[$edition])
Click 858 254 2000; Shot "$edition-2-found"
Click 858 254 3000; Shot "$edition-3-review"; Scroll 640 500; Shot "$edition-4-review"
Click 905 (Blue) 4000; Same $def[$edition] 'everything in the file is in AudTato'; Devices $kinds[$edition]; Shot "$edition-5-done"
Click 440 (Blue) 3000; Shot "$edition-6-undone"; UndoSame 'undo gives back exactly the old mixer'
Click 858 254 3000; Click 905 (Blue) 4000; Click 905 (Blue) 2000
[void][Q]::MoveWindow((Win), 20, 20, 1880, 980, $true); Start-Sleep 2; Shot "$edition-7-mixer"
# the real app is open again and has newer changes
VmStart $edition; F 'Strip[0].Gain' -33; Start-Sleep 2; Fresh; Click 858 254 3000; Shot "$edition-8-open"
VmStop; Shot "$edition-9-closed"
Check 'the newer change reached the file on closing' ((Get-Content $def[$edition] -Raw) -match "dblevel='-33.00'")
Click 888 207 4000; Shot "$edition-10-reread"; Click 905 (Blue) 4000; Same $def[$edition] 'read again brings the newer change'
# damaged file, and a backup under Voicemeeter's own name from another place
New-Item 'C:\setups' -ItemType Directory | Out-Null; Copy-Item $def[$edition] "C:\setups\$(Split-Path $def[$edition] -Leaf)"; (Get-Content $def[$edition] -Raw).Replace("dblevel='-33.00'", "dblevel='-44.00'").Replace("layer1='-33.00'", "layer1='-44.00'") | Set-Content "C:\setups\$(Split-Path $def[$edition] -Leaf)" -NoNewline
Fresh; Click 27 322; Esc; Click 27 322; Click 431 162; Scroll 640 600; Shot "$edition-11-settings"; Click 1099 $(if ($edition) { 474 }) 4000; [Windows.Forms.SendKeys]::SendWait("C:\setups\$(Split-Path $def[$edition] -Leaf){ENTER}"); Start-Sleep 4; Shot "$edition-12-picked"; Click 905 (Blue) 4000; Same "C:\setups\$(Split-Path $def[$edition] -Leaf)" 'a backup with the same name is taken, not the one on this PC'
"FAILED CHECKS: $script:bad"; exit $script:bad
