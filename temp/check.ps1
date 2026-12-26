$k = Add-Type -Name K -Namespace AudTato -PassThru -MemberDefinition '[DllImport("kernel32.dll")] public static extern IntPtr OpenThread(int a, bool b, int c); [DllImport("kernel32.dll")] public static extern int GetThreadDescription(IntPtr h, out IntPtr s); [DllImport("ntdll.dll")] public static extern int NtQueryInformationThread(IntPtr h, int c, ref long v, int l, IntPtr r);'
$p = Get-Process audtato; $m = $p.Modules; $a = @{}; $p.Threads | % { $a[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
Start-Sleep 10; $p.Refresh()
"AudTato $($p.MainModule.FileVersionInfo.FileVersion), Windows $([Environment]::OSVersion.Version), $env:NUMBER_OF_PROCESSORS CPU threads"
Get-CimInstance Win32_VideoController | % { "$($_.Name), $($_.CurrentRefreshRate) Hz" }
$p.Threads | % { $h = $k::OpenThread(0x40, $false, $_.Id); $s = [IntPtr]::Zero; $v = 0L
  [void]$k::GetThreadDescription($h, [ref]$s); [void]$k::NtQueryInformationThread($h, 9, [ref]$v, 8, [IntPtr]::Zero)
  $f = $m | ? { $v -ge $_.BaseAddress.ToInt64() -and $v -lt $_.BaseAddress.ToInt64() + $_.ModuleMemorySize }
  [pscustomobject]@{ Core = [math]::Round(($_.TotalProcessorTime.TotalMilliseconds - $a[$_.Id]) / 100, 1); Part = [Runtime.InteropServices.Marshal]::PtrToStringUni($s); File = $f.ModuleName }
} | sort Core -Descending | select -First 8 | ft
