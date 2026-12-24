Clearer first-time setup, a fix for a loud buzz with Voicemeeter, keyboard shortcut fixes, and no more double audio from Spotifast.

Your channels, routing and settings carry over when you update.

### New setup wizard

- It now starts with a short explanation of channels, My Mix and Stream Mix, and how apps are kept separate.
- Coming from Voicemeeter or Wave Link? It tells you what to do with the old app: keep it installed, close it, and turn off its auto-start. AudTato can then use its virtual audio devices.
- It finds microphone plugin chains saved by Wave Link, Cantabile or Light Host and can import them in one click. It also shows where each app keeps the file. Settings has the same help.
- The last step lists what to do next.
- After setup, or after this update, a quick start tip sits above the mixer until you click **Got it**.

Already using AudTato? Open **Settings** and click **Re-run Setup Wizard** to see it.

### Fixed

- System Audio no longer loops into a loud buzz when Voicemeeter's app plays AudTato's sound back. AudTato pauses System Audio while that happens, tells you why, and brings it back when Voicemeeter closes.
- Spotifast no longer gets two channels, which made it play twice. Helper programs of Steam, Discord and other apps now stay with their app too. If you already have a double channel, click **Fix Overlap**.
- Settings now tells you when another app is already using one of your shortcuts, and has a **Retry** button.
- You can record shortcuts with Shift and a number or symbol, the number pad, Pause, Print Screen, Scroll Lock and media keys.
- Recording a shortcut no longer sets off the one it already had. If two actions get the same keys, the newer one keeps them.
- Shortcuts inside AudTato keep working after you click a button or slider.
- The mic mute shortcut now also mutes the A2, A3 and B2 outputs.
- The show/hide shortcut brings AudTato to the front when it is behind another window, and the Mini Mode shortcut opens it when it is hidden.

### Diagnostic report

Buzzing, crackling or no sound? Open **Settings > Audio** and click **Create Report**. You can read it first, then copy it, save it as a file or post it publicly on GitHub. Nothing leaves your PC until you send it.

### Install or update

In AudTato, open **Settings** and click **Check for Updates**. Or download and run `AudTato-Setup-0.2.9-x64.exe` below.
