# gpui-pre-windows 0.3.16, with one change

This is the Windows part of GPUI, the library that draws AudTato's window. It is a copy of
[gpui-pre-windows 0.3.16](https://crates.io/crates/gpui-pre-windows/0.3.16) (Apache-2.0, see
`LICENSE-APACHE`).

The original wakes on every screen refresh and asks every window to draw, even a window that is
minimized or hidden in the tray. This copy parks the `VSyncProvider` thread indefinitely on a
condvar (0 wakes/sec, zero D3D11/DWM work) while all windows are hidden or minimized and wakes
immediately from Win32 `WM_SHOWWINDOW`, `WM_SIZE`, `WM_ACTIVATE`, window open, or shutdown. When a
window is shown and unminimized but DWM-cloaked (e.g. on another virtual desktop), it uses a 200 ms
fallback check without touching D3D11 until uncloaked. Windows on screen behave as before.

The changes are in `src/platform.rs`, `src/events.rs`, and `src/window.rs`. To see them, compare
those files with the original.

Delete this folder and the `[patch.crates-io]` lines in the main `Cargo.toml` once AudTato moves to
a GPUI release that rests while its windows are hidden.
