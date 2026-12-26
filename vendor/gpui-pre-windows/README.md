# gpui-pre-windows 0.3.16, with one change

This is the Windows part of GPUI, the library that draws AudTato's window. It is a copy of
[gpui-pre-windows 0.3.16](https://crates.io/crates/gpui-pre-windows/0.3.16) (Apache-2.0, see
`LICENSE-APACHE`).

The original wakes on every screen refresh and asks every window to draw, even a window that is
minimized or hidden in the tray. This copy checks 20 times a second while no window is on screen,
and asks only windows on screen to draw. Windows on screen behave as before.

The change is in `begin_vsync_thread` in `src/platform.rs`. To see it, compare that file with the
original.

Delete this folder and the `[patch.crates-io]` lines in the main `Cargo.toml` once AudTato moves to
a GPUI release that rests while its windows are hidden.
