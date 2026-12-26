Lower CPU use in the tray, zero hidden window wakeups, and fixes for the Audio Enhancer, Voice Enhancer, and DSP pipeline.

Your channels, routing and settings carry over when you update.

### Less CPU use in the tray

- Channels routed only to unassigned outputs (such as a mic sent to Stream with no Stream output set) now pause DSP and metering while the window is hidden, resuming immediately when you open the window, assign an output, audition, or record.
- Noise removal (RNNoise) no longer stays permanently doubled on 2-channel USB microphones, skips deep silence, and stays off at 0% strength.
- The hidden window refresh thread now sleeps completely while AudTato is in the tray (0 wakeups/sec instead of 20/sec) and wakes immediately on restore.
- Reduced WASAPI capture polling, added silent output fast-paths, skipped flat 0 dB EQ bands, and capped background API worker threads.
- In our 6-channel Windows 11 tray test, CPU use dropped by ~70% (`3.78%` to `1.13%` of one core) with 10 fewer threads and ~11 MB less RAM.

### Enhancer and DSP fixes

- Audio Enhancer: cleaner high-frequency clarity exciter (no midrange phase distortion), smooth -60 dB Night Mode onset, soft peak limiting instead of hard clipping, Linkwitz-Riley bass-mono crossover without a 140 Hz notch, and much lower CPU use.
- Voice Enhancer: smoother breath reduction and plosive onset, lower CPU use, and instant defaults when toggled on from zero.
- Fixed Audio Enhancer and Voice Enhancer toggles not clearing DSP bypass, Voice Enhancer sliders not enabling the stage, missing enhancer status dots on mixer strips, and Effects popover entries.
- Fixed right-channel echo cancellation partition constraints, feedback notch Q clamping, compressor initial makeup gain, and 192 kHz spatial reflection taps.
- Diagnostic reports now show both configured and active Exclusive Mode, Routing labels unassigned secondary buses as "Not assigned", and onboarding now applies the default Natural voice preset.

### Install or update

In AudTato, open **Settings** and click **Check for Updates**. Or download and run `AudTato-Setup-0.3.1-x64.exe` below.
