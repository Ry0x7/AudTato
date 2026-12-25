param($edition)
$ErrorActionPreference = 'Stop'
$page = @{ standard='index.htm'; banana='banana.htm'; potato='potato.htm' }[$edition]
$kind = @{ standard=1; banana=2; potato=3 }[$edition]
$html = (Invoke-WebRequest "https://vb-audio.com/Voicemeeter/$page" -UserAgent 'Mozilla/5.0').Content
$urls = [regex]::Matches($html, 'https?://[^"''\s<>]+?\.(zip|exe)') | ForEach-Object Value | Sort-Object -Unique
"LINKS on ${page}:"; $urls
$pat = @{ standard='/VoicemeeterSetup_v1'; banana='/VoicemeeterSetup_v2'; potato='/Voicemeeter8?Setup' }[$edition]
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
function Where-Saved($when) {
  "SAVED FILES ${when}:"
  $docs = [Environment]::GetFolderPath('MyDocuments')
  foreach ($r in $env:APPDATA, $env:LOCALAPPDATA, $docs, "$env:USERPROFILE\Documents") { Get-ChildItem $r -Recurse -Filter '*oice*eeter*' -ErrorAction SilentlyContinue | ForEach-Object { "  $($_.FullName) $($_.Length)" } }
}
Where-Saved 'after the install'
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
function Screen($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; $m = New-Object Drawing.Bitmap $b.Width, $b.Height
  [Drawing.Graphics]::FromImage($m).CopyFromScreen(0,0,0,0,$m.Size)
  $o = New-Object IO.MemoryStream; $m.Save($o, [Drawing.Imaging.ImageFormat]::Png); $t = [Convert]::ToBase64String($o.ToArray())
  for ($i = 0; $i -lt $t.Length; $i += 4000) { "IMG $name " + $t.Substring($i, [Math]::Min(4000, $t.Length - $i)) }
}
"login $([V]::VBVMR_Login())"; "run $([V]::VBVMR_RunVoicemeeter($kind))"; Start-Sleep 12
"login again $([V]::VBVMR_Logout()) $([V]::VBVMR_Login())"; Start-Sleep 2
$t = 0; $v = 0; "type $([V]::VBVMR_GetVoicemeeterType([ref]$t)) $t version $([V]::VBVMR_GetVoicemeeterVersion([ref]$v)) $($v -shr 24).$(($v -shr 16) -band 255).$(($v -shr 8) -band 255).$($v -band 255)"
"devices out $([V]::VBVMR_Output_GetDeviceNumber()) in $([V]::VBVMR_Input_GetDeviceNumber())"
Screen "$edition-start"
Where-Saved 'while it runs, nothing changed'
$hw = @{ standard=2; banana=3; potato=5 }[$edition]; $virt = @{ standard=1; banana=2; potato=3 }[$edition]
$a = @{ standard=1; banana=3; potato=5 }[$edition]; $b = $virt
function F($n, $x) { $r = [V]::VBVMR_SetParameterFloat($n, $x); if ($r) { "set $n = $x gave $r" }; "SET $n $x" }
function T($n, $x) { $r = [V]::VBVMR_SetParameterStringW($n, $x); if ($r) { "set $n = $x gave $r" }; "SET $n $x" }
$names = 'Müller''s Mic','Guitar & Amp','Capture <TV>','Phone','Spare','Desktop','Game','Chat'
for ($i = 0; $i -lt $hw + $virt; $i++) {
  T "Strip[$i].Label" $names[$(if ($i -lt $hw) { $i } else { 5 + $i - $hw })]
  F "Strip[$i].Gain" (-3.5 - 2 * $i); F "Strip[$i].Mute" ($i % 3 -eq 1)
  if ($edition -eq 'standard') { F "Strip[$i].A1" ($i -ne 1); F "Strip[$i].B1" ($i -ne 2) }
  else { for ($j = 1; $j -le $a; $j++) { F "Strip[$i].A$j" (($i + $j) % 2 -eq 0) }; for ($j = 1; $j -le $b; $j++) { F "Strip[$i].B$j" (($i + $j) % 3 -eq 0) } }
}
for ($i = 0; $i -lt $(if ($edition -eq 'standard') { 2 } else { $a + $b }); $i++) { F "Bus[$i].Gain" (-1.5 * $i - 1); F "Bus[$i].Mute" ($i -eq 1); T "Bus[$i].Label" "Mix $($i+1)" }
if ($edition -eq 'potato') { F 'Strip[2].GainLayer[1]' -20; F 'Strip[7].GainLayer[6]' -30 }
Start-Sleep 3; [void][V]::VBVMR_IsParametersDirty(); $x = 0.0
"READBACK Strip[0].Gain $([V]::VBVMR_GetParameterFloat('Strip[0].Gain', [ref]$x)) $x"
Screen "$edition-set"
T 'Command.Save' "$env:USERPROFILE\Documents\My $edition mix.xml"; Start-Sleep 3
Where-Saved 'after Command.Save'; Get-ChildItem "$env:USERPROFILE\Documents" -Recurse | ForEach-Object FullName
F 'Command.Shutdown' 1; Start-Sleep 8; [void][V]::VBVMR_Logout()
Get-Process *oicemeeter* -ErrorAction SilentlyContinue | ForEach-Object { "still running $($_.Name)" }
Where-Saved 'after closing it'
Get-ChildItem $env:APPDATA, "$env:USERPROFILE\Documents" -Recurse -Filter *.xml -ErrorAction SilentlyContinue | Where-Object { $_.Name -match 'oicemeeter|mix' } | ForEach-Object {
  $t = [Convert]::ToBase64String([IO.File]::ReadAllBytes($_.FullName)); $n = $_.FullName.Replace($env:USERPROFILE, '').Replace(' ', '_')
  for ($i = 0; $i -lt $t.Length; $i += 4000) { "XML $n " + $t.Substring($i, [Math]::Min(4000, $t.Length - $i)) }
}
# does a change made while it runs reach the file before it is closed?
$def = Get-Item "$env:APPDATA\VoiceMeeter*Default.xml" | Select-Object -First 1; $before = (Get-FileHash $def).Hash; $bt = $def.LastWriteTime
"login $([V]::VBVMR_Login())"; "run $([V]::VBVMR_RunVoicemeeter($kind))"; Start-Sleep 12; [void][V]::VBVMR_Logout(); [void][V]::VBVMR_Login(); Start-Sleep 1
F 'Strip[0].Gain' -33; Start-Sleep 25
"FILE WHILE RUNNING changed: $((Get-FileHash $def).Hash -ne $before)"
F 'Command.Shutdown' 1; Start-Sleep 8; [void][V]::VBVMR_Logout()
"FILE AFTER CLOSING has the change: $((Get-Content $def -Raw) -match "dblevel='-33.00'")"
