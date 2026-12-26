param($exe, $set = 'hide')
$ErrorActionPreference = 'Stop'
$app = if ($exe) { (Get-Item $exe).FullName }; $data = "$env:LOCALAPPDATA\AudTato"
Add-Type @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.Runtime.InteropServices; using System.Text; using System.Threading;
public class T {
  [DllImport("kernel32")] static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32")] static extern int GetThreadDescription(IntPtr h, out IntPtr s);
  [DllImport("kernel32")] static extern uint SuspendThread(IntPtr h);
  [DllImport("kernel32")] static extern uint ResumeThread(IntPtr h);
  [DllImport("kernel32")] static extern bool GetThreadContext(IntPtr h, IntPtr c);
  [DllImport("kernel32")] static extern bool ReadProcessMemory(IntPtr p, IntPtr a, byte[] b, IntPtr n, out IntPtr r);
  [DllImport("user32")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] public static extern bool SetForegroundWindow(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  public static string Name(int id) { IntPtr h = OpenThread(0x0800, false, (uint)id); if (h == IntPtr.Zero) return "?"; IntPtr s; GetThreadDescription(h, out s); string n = Marshal.PtrToStringUni(s); CloseHandle(h); return n; }
  // Instruction pointer plus every stack word that points into a module: enough to name the loop.
  public static List<ulong[]> Sample(int pid, int tid, int count) {
    var o = new List<ulong[]>(); IntPtr h = OpenThread(0x000A, false, (uint)tid); IntPtr raw = Marshal.AllocHGlobal(1300); IntPtr c = new IntPtr((raw.ToInt64() + 15) & ~15L); var p = Process.GetProcessById(pid); var buf = new byte[8192];
    for (int i = 0; i < count; i++) { SuspendThread(h); Marshal.WriteInt32(c, 0x30, 0x100001); bool ok = GetThreadContext(h, c); ulong rip = (ulong)Marshal.ReadInt64(c, 0xF8), rsp = (ulong)Marshal.ReadInt64(c, 0x98); IntPtr r; ReadProcessMemory(p.Handle, new IntPtr((long)rsp), buf, new IntPtr(buf.Length), out r); ResumeThread(h);
      if (ok) { var l = new List<ulong> { rip }; for (int k = 0; k + 8 <= r.ToInt64(); k += 8) l.Add(BitConverter.ToUInt64(buf, k)); o.Add(l.ToArray()); } Thread.Sleep(7); }
    CloseHandle(h); return o; }
}
'@
"CPUS $env:NUMBER_OF_PROCESSORS"
# --- a sound device: Voicemeeter's driver (approved for this machine) ---
$html = (Invoke-WebRequest 'https://vb-audio.com/Voicemeeter/index.htm' -UserAgent 'Mozilla/5.0').Content
$url = [regex]::Matches($html, 'https?://[^"''\s<>]+?\.(zip|exe)') | ForEach-Object Value | Sort-Object -Unique | Where-Object { $_ -match '/VoicemeeterSetup_v1' } | Sort-Object { $_ -match '\.zip$' } -Descending | Select-Object -First 1
if (([uri]$url).Host -notmatch '(^|\.)vb-audio\.com$') { throw "unexpected host $url" }
$d = "$env:RUNNER_TEMP\vm"; mkdir $d | Out-Null; $f = "$d\" + ([uri]$url).Segments[-1]; Invoke-WebRequest $url -OutFile $f
if ($f -match '\.zip$') { Expand-Archive $f $d; $f = (Get-ChildItem $d -Recurse -Filter *.exe | Select-Object -First 1).FullName }
$s = Get-AuthenticodeSignature $f; if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'BUREL|VB-?AUDIO') { throw 'unexpected signer' }
Start-Service audiosrv, AudioEndpointBuilder
$p = Start-Process $f -ArgumentList '-i','-h' -PassThru; [void]$p.WaitForExit(90000); Start-Sleep 5
Get-PnpDevice -Class AudioEndpoint -Status OK | ForEach-Object { "ENDPOINT $($_.FriendlyName)" }
# --- a steady tone from another app ---
$wav = "$env:RUNNER_TEMP\tone.wav"; $n = 48000 * 4; $m = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $m
$w.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $w.Write([int](36 + $n * 4)); $w.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $w.Write(16); $w.Write([int16]1); $w.Write([int16]2); $w.Write(48000); $w.Write(192000); $w.Write([int16]4); $w.Write([int16]16); $w.Write([Text.Encoding]::ASCII.GetBytes('data')); $w.Write([int]($n * 4))
for ($i = 0; $i -lt $n; $i++) { $v = [int16](9000 * [Math]::Sin($i * 2 * [Math]::PI * 440 / 48000) * (0.6 + 0.4 * [Math]::Sin($i * 2 * [Math]::PI / 48000))); $w.Write($v); $w.Write($v) }
[IO.File]::WriteAllBytes($wav, $m.ToArray())
function Tone($on) { if ($on) { $script:tone = Start-Process pwsh -ArgumentList '-NoProfile','-Command',"`$p = New-Object Media.SoundPlayer '$wav'; `$p.PlayLooping(); Start-Sleep 3600" -PassThru -WindowStyle Hidden; Start-Sleep 4 } elseif ($script:tone) { Stop-Process $script:tone -Force; $script:tone = $null; Start-Sleep 4 } }
function Times { $script:proc.Refresh(); $h = @{}; foreach ($t in $script:proc.Threads) { try { $h[$t.Id] = $t.TotalProcessorTime.TotalMilliseconds } catch {} }; $h }
$syms = [ordered]@{}
function Locate($a) { foreach ($m in $script:mods) { if ($a -ge $m.b -and $a -lt $m.e) { return "$($m.n)+0x$(($a - $m.b).ToString('x'))" } }; $null }
function Gauge($what, $sec = 8) {
  $a = Times; $p0 = $script:proc.TotalProcessorTime.TotalMilliseconds; $sw = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep $sec
  $b = Times; $el = $sw.Elapsed.TotalMilliseconds; $tot = ($script:proc.TotalProcessorTime.TotalMilliseconds - $p0) / $el * 100
  "RESULT {0,-34} {1,6:n2}% of one core  visible={2}" -f $what, $tot, [T]::IsWindowVisible($script:hwnd)
  $rows = $b.Keys | ForEach-Object { [pscustomobject]@{ id = $_; pct = ($b[$_] - [double]$a[$_]) / $el * 100 } } | Sort-Object pct -Descending | Select-Object -First 7
  foreach ($r in $rows) { if ($r.pct -gt 0.05) { "    {0,6:n2}%  {1}" -f $r.pct, [T]::Name($r.id) } }
  if ($rows[0].pct -gt 25) {
    $script:mods = $script:proc.Modules | ForEach-Object { [pscustomobject]@{ n = $_.ModuleName; b = [uint64]$_.BaseAddress.ToInt64(); e = [uint64]($_.BaseAddress.ToInt64() + $_.ModuleMemorySize) } }
    "  HOT THREAD $([T]::Name($rows[0].id))"
    $sm = [T]::Sample($script:proc.Id, $rows[0].id, 60)
    $sm | ForEach-Object { Locate $_[0] } | Group-Object | Sort-Object Count -Descending | Select-Object -First 8 | ForEach-Object { "    IP $($_.Count) $($_.Name)" }
    $sm | ForEach-Object { $seen = @{}; foreach ($x in $_) { $q = Locate $x; if ($q -and $q -like 'audtato*') { $seen[$q] = 1 } }; $seen.Keys } | Group-Object | Sort-Object Count -Descending | Select-Object -First 60 | ForEach-Object { "    ST $($_.Count) $($_.Name)" }
  }
}
function Launch($more = @{}, $argv = @()) {
  Get-Process audtato -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2; Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue; mkdir $data | Out-Null
  $set = @{ onboarding_completed = $true }; foreach ($k in $more.Keys) { $set[$k] = $more[$k] }
  $set | ConvertTo-Json | Set-Content "$data\settings.json"
  $si = @{ FilePath = $app; PassThru = $true }; if ($argv) { $si.ArgumentList = $argv }
  $script:proc = Start-Process @si; $script:hwnd = [IntPtr]::Zero
  for ($i = 0; $i -lt 30 -and -not $argv; $i++) { Start-Sleep 1; $script:proc.Refresh(); if ($script:proc.MainWindowHandle -ne 0) { $script:hwnd = $script:proc.MainWindowHandle; break } }
  Start-Sleep 8
  try { $st = Invoke-RestMethod 'http://127.0.0.1:1824/health' -TimeoutSec 3; "ENGINE $($st | ConvertTo-Json -Compress -Depth 5)" } catch { "no status: $_" }
}
function Tray { [void][T]::PostMessageW($script:hwnd, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); Start-Sleep 4 }
function Show { [void][T]::ShowWindow($script:hwnd, 5); [void][T]::SetForegroundWindow($script:hwnd); Start-Sleep 4 }

function Click($fromRight, $y) { $r = New-Object T+R; [void][T]::GetWindowRect($script:hwnd, [ref]$r); [void][T]::SetForegroundWindow($script:hwnd); $x = if ($fromRight -gt 0) { $r.Rr - $fromRight } else { $r.L - $fromRight }; [void][T]::SetCursorPos($x, $r.T + $y); Start-Sleep -Milliseconds 300; [T]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [T]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); Start-Sleep 3 }
$api = 'http://127.0.0.1:1824/api/v1'
function Api($method, $path, $body) { try { Invoke-RestMethod "$api$path" -Method $method -ContentType 'application/json' -Body ($body | ConvertTo-Json -Depth 20) -TimeoutSec 20 } catch { "API $method $path failed: $($_.ErrorDetails.Message) $_" | Out-Host } }
function Both($what) { Show; Gauge "$what, open"; Tray; Gauge "$what, tray" }
if ($set -eq 'hide') {
  Launch; Tone $true; Gauge 'sound, open'; Click 24 22; Gauge 'sound, closed with the X button'
  Show; Gauge 'sound, shown again'; Click 24 22; Gauge 'sound, X button again'
  Start-Sleep 40; Gauge 'sound, a minute later'
  Launch @{ minimize_to_tray = $true }; Click 116 22; Gauge 'sound, minimize button to tray'; Show; Click 116 22; Gauge 'sound, minimize button again'
  Tone $false; Gauge 'silent after that'
  Launch @{ mini_mode = $true }; Tone $true; Gauge 'mini, sound, open'; Tray; Gauge 'mini, sound, tray'
}
if ($set -eq 'setups') {
  Launch; Tone $true
  $devs = Api GET '/devices'; $outs = @($devs | Where-Object direction -eq 'output'); $ins = @($devs | Where-Object direction -eq 'input')
  $devs | ForEach-Object { "DEV $($_.direction) default=$($_.is_default) $($_.name)" }
  $def = $outs | Where-Object is_default; $other = @($outs | Where-Object { -not $_.is_default })
  # Like someone who moved over from Wave Link: several mixes on virtual devices, apps on their own channels, some not running, and devices that are gone.
  $mix = @(); foreach ($k in 0..3) { $mix += Api POST '/mixes' @{ name = "Mix $k"; kind = $(if ($k % 2) { 'virtual' } else { 'hardware' }); output_device_id = $other[$k].id } }
  Both 'four mixes on real devices'
  $ch = Api GET '/channels'
  $src = @{ type = 'application'; process_name = 'pwsh.exe' }, @{ type = 'application'; process_name = 'Spotify.exe' }, @{ type = 'application'; process_name = 'Discord.exe' }
  foreach ($k in 0..2) { [void](Api PUT "/channels/$($ch[$k + 1].id)/source" $src[$k]) }
  Both 'plus app channels'
  [void](Api PUT "/channels/$($ch[1].id)/source" @{ type = 'application'; process_name = 'pwsh.exe'; isolated_device_id = $other[4].id; isolated_device_name = $other[4].name })
  Both 'plus one app sent to its own device'
  [void](Api PUT "/channels/$($ch[4].id)/source" @{ type = 'loopback_device'; device_id = '{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}' })
  Both 'plus a source device that is gone'
  [void](Api POST '/mixes' @{ name = 'Gone'; kind = 'virtual'; output_device_id = '{0.0.0.00000000}.{11111111-2222-3333-4444-666666666666}' })
  Both 'plus a mix device that is gone'
  [void](Api POST '/presets/discord-stream-safe' @{ enabled = $true }); Start-Sleep 5
  Both 'plus Discord Stream Safe'
}
if ($set -eq 'engine') {
  Launch; Tone $true
  foreach ($c in @(64, $false, $false), @(128, $true, $false), @(64, $true, $false), @(256, $false, $true)) {
    [void](Api PUT '/engine/config' @{ sample_rate = 48000; buffer_frames = $c[0]; exclusive_mode = $c[1]; safe_buffer_mode = $c[2] }); Start-Sleep 4
    Both "buffer $($c[0]) exclusive $($c[1]) safe $($c[2])"
  }
  [void](Api PUT '/engine/config' @{ sample_rate = 48000; buffer_frames = 256; exclusive_mode = $false; safe_buffer_mode = $false })
  [void](Api POST '/presets/voicemeeter-potato' @{}); Start-Sleep 5; Both 'Voicemeeter layout'
}
if ($set -eq 'check') { Launch; Tone $true; Tray; Start-Sleep 3; powershell -NoProfile -ExecutionPolicy Bypass -File temp/check.ps1; Show; powershell -NoProfile -ExecutionPolicy Bypass -File temp/check.ps1 }
if ($set -eq 'odd') {
  Add-Type 'using System; using System.Runtime.InteropServices; public class M { [DllImport("user32")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr r); }'
  function MonitorPower($n) { $r = [IntPtr]::Zero; [void][M]::SendMessageTimeoutW([IntPtr]0xffff, 0x112, [IntPtr]0xF170, [IntPtr]$n, 2, 2000, [ref]$r); Start-Sleep 4 }
  Launch; Tone $true; Tray; Gauge 'tray'
  MonitorPower 2; Gauge 'tray, monitor asleep'; MonitorPower -1; Gauge 'tray, monitor awake again'
  try { Set-DisplayResolution -Width 1920 -Height 1080 -Force; Start-Sleep 3 } catch { "resolution: $_" }; Gauge 'tray, screen size changed'
  Stop-Process -Name explorer -Force -ErrorAction SilentlyContinue; Start-Sleep 5; Gauge 'tray, taskbar restarted'
  $ep = Get-PnpDevice -Class AudioEndpoint -Status OK | Where-Object FriendlyName -like 'Speakers*' | Select-Object -First 1
  foreach ($e in (Get-PnpDevice -Class AudioEndpoint -Status OK | Where-Object FriendlyName -like 'Speakers*')) { Disable-PnpDevice $e.InstanceId -Confirm:$false -ErrorAction SilentlyContinue }; Start-Sleep 4; Gauge 'tray, every speaker unplugged'
  foreach ($e in (Get-PnpDevice -Class AudioEndpoint | Where-Object FriendlyName -like 'Speakers*')) { Enable-PnpDevice $e.InstanceId -Confirm:$false -ErrorAction SilentlyContinue }; Start-Sleep 6; Gauge 'tray, speakers back'
  Restart-Service audiosrv -Force; Start-Sleep 8; Gauge 'tray, Windows audio restarted'
  $ws = New-Object Net.WebSockets.ClientWebSocket; $ws.ConnectAsync([uri]'ws://127.0.0.1:1824/api/v1/ws', [Threading.CancellationToken]::None).Wait(); Start-Sleep 1; Gauge 'tray, a remote control connected'
}

if ($set -eq 'ba') {
  Add-Type @"
using System; using System.Runtime.InteropServices;
public class C {
  [DllImport("kernel32")] static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32")] static extern IntPtr GetCurrentThread();
  [DllImport("kernel32")] static extern bool QueryThreadCycleTime(IntPtr h, out ulong c);
  [DllImport("kernel32")] static extern bool QueryProcessCycleTime(IntPtr h, out ulong c);
  public static ulong Th(int id) { IntPtr h = OpenThread(0x0800, false, (uint)id); ulong c; QueryThreadCycleTime(h, out c); CloseHandle(h); return c; }
  public static ulong Pr(IntPtr h) { ulong c; QueryProcessCycleTime(h, out c); return c; }
  public static double PerMs() { ulong a, b; var w = System.Diagnostics.Stopwatch.StartNew(); QueryThreadCycleTime(GetCurrentThread(), out a); while (w.ElapsedMilliseconds < 1000) { } QueryThreadCycleTime(GetCurrentThread(), out b); return (b - a) / w.Elapsed.TotalMilliseconds; }
}
"@
  Add-Type -AssemblyName System.Drawing
  $per = (1..5 | ForEach-Object { [C]::PerMs() } | Measure-Object -Maximum).Maximum; "cycles per ms $per"
  $dwm = @(Get-Process dwm)[0]
  function Fine($what, $sec = 20) {
    $script:proc.Refresh(); $a = @{}; foreach ($t in $script:proc.Threads) { $a[$t.Id] = [C]::Th($t.Id) }; $p = [C]::Pr($script:proc.Handle); $sw = [Diagnostics.Stopwatch]::StartNew()
    $cs = { $r = @{}; Get-CimInstance Win32_PerfRawData_PerfProc_Thread -Filter "IDProcess=$($script:proc.Id)" | ForEach-Object { $r[[int]$_.IDThread] = [uint64]$_.ContextSwitchesPersec }; $r }
    Start-Sleep $sec
    $p2 = [C]::Pr($script:proc.Handle); $el = $sw.Elapsed.TotalMilliseconds; $script:proc.Refresh()
    $rows = foreach ($t in $script:proc.Threads) { if ($a.ContainsKey($t.Id)) { [pscustomobject]@{ id = $t.Id; pct = ([C]::Th($t.Id) - $a[$t.Id]) / $per / $el * 100 } } }
    $w = [Diagnostics.Stopwatch]::StartNew(); $c1 = & $cs; Start-Sleep 3; $c2 = & $cs; $s = $w.Elapsed.TotalSeconds
    "FINE $tag | {0,-26} | {1,6:n3}% of one core" -f $what, (($p2 - $p) / $per / $el * 100)
    $rows | Sort-Object pct -Descending | Select-Object -First 5 | ForEach-Object { "    {0,6:n3}%  {1}  {2:n0} wakes/s" -f $_.pct, [T]::Name($_.id), (($c2[$_.id] - $c1[$_.id]) / 3.0) }
  }
  function Snap($n) { $b = New-Object Drawing.Bitmap 1024, 768; $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0, 0, 0, 0, $b.Size); mkdir shots -Force | Out-Null; $b.Save("$PWD\shots\$tag-$n.png"); $g.Dispose(); $b.Dispose() }
  foreach ($tag in 'before', 'after', 'before', 'after') {
    $app = (Get-Item "app-$tag\audtato.exe").FullName
    Launch; Fine 'silent, open' 10; Tray; Fine 'silent, tray'
    Tone $true; Fine 'sound, tray'; [void][T]::ShowWindow($script:hwnd, 5); Start-Sleep 2; [void][T]::ShowWindow($script:hwnd, 6); Start-Sleep 3; Fine 'sound, minimized'
    [void][T]::ShowWindow($script:hwnd, 9); Start-Sleep 3; Fine 'sound, open' 10; Snap 'open'; Tray
    $c = (Api GET '/channels')[1]; [void](Api PATCH "/channels/$($c.id)" @{ name = 'RENAMED' }); Start-Sleep 1
    [void][T]::ShowWindow($script:hwnd, 5); [void][T]::SetForegroundWindow($script:hwnd); Start-Sleep -Milliseconds 400; Snap 'shown-0.4s'; Start-Sleep 2; Snap 'shown-2.4s'
    Tone $false; try { "HEALTH $tag " + (Invoke-RestMethod 'http://127.0.0.1:1824/health' | ConvertTo-Json -Compress -Depth 6); "ENGINE $tag " + ((Api GET '/diagnostics/routing') | ConvertTo-Json -Compress -Depth 6) } catch { "$_" }
  }
}

if ($set -eq 'look') {
  Add-Type -AssemblyName System.Drawing
  function Snap($n) { $g0 = New-Object Drawing.Bitmap 1024, 768; $g = [Drawing.Graphics]::FromImage($g0); $g.CopyFromScreen(0, 0, 0, 0, $g0.Size); $ms = New-Object IO.MemoryStream; $enc = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object MimeType -eq 'image/jpeg'; $ep = New-Object Drawing.Imaging.EncoderParameters 1; $ep.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), 55L; $g0.Save($ms, $enc, $ep); $t = [Convert]::ToBase64String($ms.ToArray()); for ($i = 0; $i -lt $t.Length; $i += 4000) { "IMG $n " + $t.Substring($i, [Math]::Min(4000, $t.Length - $i)) } }
  Launch; Tone $true; $ch = Api GET '/channels'; $c = $ch[1]
  Tray; [void](Api PATCH "/channels/$($c.id)" @{ name = 'FROM TRAY' }); Start-Sleep 1
  [void][T]::ShowWindow($script:hwnd, 5); [void][T]::SetForegroundWindow($script:hwnd); Start-Sleep -Milliseconds 300; Snap 'tray1'; Start-Sleep 1; Snap 'tray2'
  [void][T]::ShowWindow($script:hwnd, 6); Start-Sleep 3; [void](Api PATCH "/channels/$($c.id)" @{ name = 'FROM MIN' }); Start-Sleep 1
  [void][T]::ShowWindow($script:hwnd, 9); Start-Sleep -Milliseconds 300; Snap 'min1'; Start-Sleep 1; Snap 'min2'
}
try { Api GET '/diagnostics/routing' | ConvertTo-Json -Depth 6 -Compress } catch {}
Get-Content "$data\*.log" -Tail 25 -ErrorAction SilentlyContinue
Stop-Process $script:proc -Force
