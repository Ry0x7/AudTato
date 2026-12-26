Fixes sustained loud static across all audio (including Realtek/USB Exclusive outputs), adds automatic recovery after Windows format changes or sleep/wake, blocks virtual-cable feedback loops, and hardens DSP and plugin hosts.

Your channels, routing and settings carry over when you update.

### Static and WASAPI Exclusive fixes

- Realtek and USB audio devices (and implicit Discord Safe Exclusive Mode) now use the device's native default period (`>= 10 ms`) and match the endpoint's native Windows bit depth (preferring 24-bit PCM before 32-bit PCM/Float) instead of forcing a 5.33 ms / 32-bit Exclusive stream.
- Added hardware-period overrun detection, faster Exclusive stall recovery, `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` retry, F32 output clamping, and automatic fallback to Shared Mode if an Exclusive driver repeatedly fails.
- AudTato now listens to Windows endpoint format/state/disconnect notifications and detects sleep/wake resume so open audio streams rebuild cleanly instead of outputting static.

### Feedback, capture, DSP, and plugin hardening

- Blocked feedback loops from `DefaultSystemLoopback` falling back to exclude-self while an external mixer (`Voicemeeter`, `Wave Link`, `SteelSeries Sonar`) is playing back, and refused virtual-cable capture twins (VB-Cable, Voicemeeter) and `Stereo Mix` when capturing an active AudTato output.
- Sanitized capture ingress with automatic stream reopen on sustained corrupt packets, hardened jitter/resampler state and bus mixing against non-finite values, and capped soundboard/dB gains.
- Fixed Anti-Feedback echo canceller weight divergence, guarded RNNoise (48 kHz) against corrupt frames and `NaN` aborts, and pre-zeroed VST3/CLAP output buffers while honoring silence/sleep flags and rejecting `NaN` parameter edits.

### Install or update

In AudTato, open **Settings** and click **Check for Updates**. Or download and run `AudTato-Setup-0.3.2-x64.exe` below.
