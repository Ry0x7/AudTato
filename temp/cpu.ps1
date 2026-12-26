param($exe)
$ErrorActionPreference = 'Stop'
$app = (Get-Item $exe).FullName; $data = "$env:LOCALAPPDATA\AudTato"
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
  public static string Name(int id) { IntPtr h = OpenThread(0x1000, false, (uint)id); if (h == IntPtr.Zero) return "?"; IntPtr s; GetThreadDescription(h, out s); string n = Marshal.PtrToStringUni(s); CloseHandle(h); return n; }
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
function Where($a) { foreach ($m in $script:mods) { if ($a -ge $m.b -and $a -lt $m.e) { return "$($m.n)+0x$(($a - $m.b).ToString('x'))" } }; $null }
function Measure($what, $sec = 15) {
  $a = Times; $p0 = $script:proc.TotalProcessorTime.TotalMilliseconds; $sw = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep $sec
  $b = Times; $el = $sw.Elapsed.TotalMilliseconds; $tot = ($script:proc.TotalProcessorTime.TotalMilliseconds - $p0) / $el * 100
  "RESULT {0,-34} {1,6:n2}% of one core  visible={2}" -f $what, $tot, [T]::IsWindowVisible($script:hwnd)
  $rows = $b.Keys | ForEach-Object { [pscustomobject]@{ id = $_; pct = ($b[$_] - [double]$a[$_]) / $el * 100 } } | Sort-Object pct -Descending | Select-Object -First 7
  foreach ($r in $rows) { if ($r.pct -gt 0.05) { "    {0,6:n2}%  {1}" -f $r.pct, [T]::Name($r.id) } }
  if ($rows[0].pct -gt 25) {
    $script:mods = $script:proc.Modules | ForEach-Object { [pscustomobject]@{ n = $_.ModuleName; b = [uint64]$_.BaseAddress.ToInt64(); e = [uint64]($_.BaseAddress.ToInt64() + $_.ModuleMemorySize) } }
    "  HOT THREAD $([T]::Name($rows[0].id))"
    $sm = [T]::Sample($script:proc.Id, $rows[0].id, 60)
    $sm | ForEach-Object { Where $_[0] } | Group-Object | Sort-Object Count -Descending | Select-Object -First 8 | ForEach-Object { "    IP $($_.Count) $($_.Name)" }
    $sm | ForEach-Object { $seen = @{}; foreach ($x in $_) { $q = Where $x; if ($q -and $q -like 'audtato*') { $seen[$q] = 1 } }; $seen.Keys } | Group-Object | Sort-Object Count -Descending | Select-Object -First 60 | ForEach-Object { "    ST $($_.Count) $($_.Name)" }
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
Launch; Measure 'open, silent'; Tray; Measure 'tray, silent'; Tone $true; Measure 'tray, sound started in tray'
Show; Measure 'open, sound'; Tray; Measure 'tray, sound'; Tone $false; Measure 'tray, sound stopped'
[void][T]::ShowWindow($hwnd, 6); Start-Sleep 3; Measure 'minimized, silent'; Tone $true; Measure 'minimized, sound'; Tone $false
Launch @{} @('--minimized'); Measure 'started in tray, silent'; Tone $true; Measure 'started in tray, sound'; Tone $false
Stop-Process $script:proc -Force
