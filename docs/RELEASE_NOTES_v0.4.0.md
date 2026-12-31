Adds a centered vertical Simple Mixer for single-mic setups, an adaptive always-on-top Mini Mode, split Mic and Audio Effects tabs with room cleanup presets and smooth 8-band EQ dragging, cleaner RNNoise and noise gate processing, and lower idle and DSP CPU usage.

Your channels, routing and settings carry over when you update.

### Simple Mixer and Adaptive Mini Mode

- **Simple Mixer (`Auto | Simple | Full`):** automatically presents a centered 3-strip vertical console (`Mic | My Mix | Stream Mix`) with aligned `0 dB` faders, recessed stereo VU meters, and gated status badges whenever you have a single hardware mic and two outputs, without altering your underlying routing or channels.
- **Adaptive Mini Mode (`400×560`):** automatically switches between a 3-strip vertical mini-console for Simple setups and sleek multi-channel hardware rows for larger mixes, adding a Win32 always-on-top **Pin** button, 1-click **Clean** mic toggle, direct **FX** jump, unity-reset readouts, and full keyboard fader navigation.

### Effects, Mic Cleanup, and Smooth 8-Band EQ

- **Split Mic & Audio tabs:** separates mic cleanup and voice tools from playback enhancers, ducking, and spatial controls while sharing the 8-band EQ, VST3/VST2/CLAP plugin rack, and dynamics across both tabs and the quick FX sheet.
- **Mic cleanup & DSP improvements:** adds `Gentle`, `Balanced`, and `Noisy room` cleanup presets, full gate timing/hysteresis/range controls, live output meter and gate status, 10 ms RNNoise strength slewing with zero-delay 0% bypass and speech-tracking residual hiss attenuation, and a faster decoupled noise gate detector down to `-96 dB`.
- **Smooth 8-band EQ graph:** continuous log-frequency and dB dragging with stable grab offset, locked band crossing, outside-window release capture, VSync-coalesced live audio updates, precomputed curve evaluation, auto-flipping HUD readout, and keyboard tuning.

### Lower Idle and DSP CPU Usage

- **On-demand spectrum & occlusion-aware meters:** gates the local 2048-pt master FFT to visible spectrum widgets (scaling hop at `>= 88.2 kHz`), aligns UI meter redraws to `30/10 Hz` normal (`12/5 Hz` Eco) with `DWMWA_CLOAKED` virtual-desktop and opaque-window occlusion (`0 Hz` when hidden or covered), fixes a minimize-wake race, and diffs each live meter/badge/spectrum widget so silent controls skip repaints.
- **Lighter audio, DSP, and plugins:** batches secondary output writes once per hardware wake, caches ducking coefficients, adds a silent far-end AEC fast path with hoisted NLMS normalization and fast notch-bank math, raises USB-mic stereo latching to `-54 dBFS` with mono recovery in RNNoise and AEC, deactivates bypassed VST3/VST2/CLAP slots off the real-time thread (unless an editor window is open), and enriches `audtato-report.txt` with privacy-safe DSP, input-mode, and plugin-count diagnostics.

### Install or update

In AudTato, open **Settings** and click **Check for Updates**. Or download and run `AudTato-Setup-0.4.0-x64.exe` below.
