---
name: Bug Report
about: Report a bug, audio glitch, crash, or UI issue in AudTato
title: "[Bug]: "
labels: bug
assignees: ""
---

## Describe the Bug
A clear and concise description of what went wrong.

## Steps to Reproduce
1. Launch AudTato (`audtato.exe` / `cargo run`)
2. ...
3. Observe ...

## Expected Behavior
What you expected to happen.

## Environment
- **AudTato Version**: (e.g. `v0.3.1` or commit SHA)
- **Windows Version**: (e.g. Windows 11 24H2)
- **Audio Hardware / Interfaces**: (e.g. Focusrite Scarlett 2i2, IEMs, speakers)
- **Plugins / Virtual Drivers Involved**: (if any — VST3/VST2/CLAP, Elgato Wave Link, AudTatoVAD)
- **Workspace Mode**: (`Wave Link Matrix` / `Voicemeeter Potato` / `Mini Mode` / `Audiophile Mode` / `Low-Power Mode`)

## Logs or Screenshots
For sound problems, open **Settings**, click **Create Report** under Diagnostic Report, then **Copy Report** and paste it here.

If applicable, run with `$env:AUDTATO_LOG_FILTER = "audtato=debug"` and attach relevant output (remove any personal file paths if needed).
