//! Zero-polling Windows global hotkeys engine (`RegisterHotKey` + `GetMessageW` worker thread)
//! plus keybind label formatting and GPUI-key-to-Win32-VK mapping helpers.

use crate::system::settings::{
    HotkeyAction, KeybindEntry, HOTKEY_MOD_ALT, HOTKEY_MOD_CTRL, HOTKEY_MOD_SHIFT, HOTKEY_MOD_WIN,
};

/// Extra Win32 virtual keys that `gpui-pre-windows` does not forward to `on_key_down`
/// (numpad, Pause, PrintScreen, ScrollLock, volume/media keys), polled strictly while
/// the user is actively recording a keybind in Settings.
pub const EXTRA_RECORDABLE_VKS: &[u32] = &[
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, // Num0..=Num9
    0x6A, 0x6B, 0x6D, 0x6E, 0x6F, // Num*, Num+, Num-, Num., Num/
    0x13, // Pause
    0x2C, // PrintScreen
    0x91, // ScrollLock
    0xAD, 0xAE, 0xAF, // VolumeMute, VolumeDown, VolumeUp
    0xB0, 0xB1, 0xB2, 0xB3, // MediaNext, MediaPrev, MediaStop, MediaPlayPause
];

/// Formats a modifier bitmask (`1=Alt, 2=Ctrl, 4=Shift, 8=Win`) + Win32 virtual key into a
/// human-readable label such as `"Ctrl+Shift+M"` or `"Alt+F12"`.
pub fn format_hotkey_label(modifiers: u32, vk: u32) -> String {
    if vk == 0 {
        return "Unbound".to_owned();
    }
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if modifiers & HOTKEY_MOD_CTRL != 0 {
        parts.push("Ctrl".to_owned());
    }
    if modifiers & HOTKEY_MOD_ALT != 0 {
        parts.push("Alt".to_owned());
    }
    if modifiers & HOTKEY_MOD_SHIFT != 0 {
        parts.push("Shift".to_owned());
    }
    if modifiers & HOTKEY_MOD_WIN != 0 {
        parts.push("Win".to_owned());
    }
    parts.push(vk_to_label(vk));
    parts.join("+")
}

fn vk_to_label(vk: u32) -> String {
    match vk {
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "Num*".to_owned(),
        0x6B => "Num+".to_owned(),
        0x6C => "NumSep".to_owned(),
        0x6D => "Num-".to_owned(),
        0x6E => "Num.".to_owned(),
        0x6F => "Num/".to_owned(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x13 => "Pause".to_owned(),
        0x1B => "Esc".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        0x2C => "PrintScreen".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x5D => "Menu".to_owned(),
        0x91 => "ScrollLock".to_owned(),
        0xA6 => "BrowserBack".to_owned(),
        0xA7 => "BrowserForward".to_owned(),
        0xAD => "VolumeMute".to_owned(),
        0xAE => "VolumeDown".to_owned(),
        0xAF => "VolumeUp".to_owned(),
        0xB0 => "MediaNext".to_owned(),
        0xB1 => "MediaPrev".to_owned(),
        0xB2 => "MediaStop".to_owned(),
        0xB3 => "MediaPlayPause".to_owned(),
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("VK_0x{other:02X}"),
    }
}

/// Maps a GPUI keystroke key name (e.g. `"m"`, `"f9"`, `"!"`, `"space"`, `"numpad1"`) to its
/// `(VK_*, implied_shift)` pair. `gpui-pre-windows` converts shifted US digits/punctuation
/// to `"!"`, `"_"`, `"?"`, etc. while clearing `modifiers.shift`, so `implied_shift` lets
/// the recorder restore `HOTKEY_MOD_SHIFT`.
pub fn gpui_key_to_vk_with_shift(key: &str) -> Option<(u32, bool)> {
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty() {
        return None;
    }
    if k.len() == 1 {
        let b = k.as_bytes()[0];
        return match b {
            b'a'..=b'z' => Some((u32::from(b.to_ascii_uppercase()), false)),
            b'0'..=b'9' => Some((u32::from(b), false)),
            b'!' => Some((0x31, true)),
            b'@' => Some((0x32, true)),
            b'#' => Some((0x33, true)),
            b'$' => Some((0x34, true)),
            b'%' => Some((0x35, true)),
            b'^' => Some((0x36, true)),
            b'&' => Some((0x37, true)),
            b'*' => Some((0x38, true)),
            b'(' => Some((0x39, true)),
            b')' => Some((0x30, true)),
            b'~' => Some((0xC0, true)),
            b'_' => Some((0xBD, true)),
            b'+' => Some((0xBB, true)),
            b'{' => Some((0xDB, true)),
            b'}' => Some((0xDD, true)),
            b'|' => Some((0xDC, true)),
            b':' => Some((0xBA, true)),
            b'"' => Some((0xDE, true)),
            b'<' => Some((0xBC, true)),
            b'>' => Some((0xBE, true)),
            b'?' => Some((0xBF, true)),
            b';' => Some((0xBA, false)),
            b'=' => Some((0xBB, false)),
            b',' => Some((0xBC, false)),
            b'-' => Some((0xBD, false)),
            b'.' => Some((0xBE, false)),
            b'/' => Some((0xBF, false)),
            b'`' => Some((0xC0, false)),
            b'[' => Some((0xDB, false)),
            b'\\' => Some((0xDC, false)),
            b']' => Some((0xDD, false)),
            b'\'' => Some((0xDE, false)),
            b' ' => Some((0x20, false)),
            _ => None,
        };
    }
    if let Some(num) = k.strip_prefix('f') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some((0x6F + n, false));
            }
        }
    }
    if let Some(rest) = k
        .strip_prefix("numpad_")
        .or_else(|| k.strip_prefix("numpad"))
        .or_else(|| k.strip_prefix("num_"))
        .or_else(|| k.strip_prefix("num"))
    {
        let vk = match rest {
            "0" => 0x60,
            "1" => 0x61,
            "2" => 0x62,
            "3" => 0x63,
            "4" => 0x64,
            "5" => 0x65,
            "6" => 0x66,
            "7" => 0x67,
            "8" => 0x68,
            "9" => 0x69,
            "*" | "multiply" => 0x6A,
            "+" | "add" => 0x6B,
            "-" | "subtract" => 0x6D,
            "." | "decimal" => 0x6E,
            "/" | "divide" => 0x6F,
            _ => return None,
        };
        return Some((vk, false));
    }
    let vk = match k.as_str() {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "pause" => 0x13,
        "escape" | "esc" => 0x1B,
        "space" => 0x20,
        "pageup" | "page_up" => 0x21,
        "pagedown" | "page_down" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" | "arrowleft" => 0x25,
        "up" | "arrowup" => 0x26,
        "right" | "arrowright" => 0x27,
        "down" | "arrowdown" => 0x28,
        "printscreen" | "print_screen" => 0x2C,
        "insert" => 0x2D,
        "delete" | "del" => 0x2E,
        "menu" => 0x5D,
        "scrolllock" | "scroll_lock" => 0x91,
        "back" => 0xA6,
        "forward" => 0xA7,
        "volumemute" | "audiovolumemute" => 0xAD,
        "volumedown" | "audiovolumedown" => 0xAE,
        "volumeup" | "audiovolumeup" => 0xAF,
        "medianext" | "mediatracknext" => 0xB0,
        "mediaprev" | "mediatrackprevious" => 0xB1,
        "mediastop" => 0xB2,
        "mediaplaypause" => 0xB3,
        "minus" => 0xBD,
        "equal" | "equals" => 0xBB,
        "bracketleft" => 0xDB,
        "bracketright" => 0xDD,
        "backslash" => 0xDC,
        "semicolon" => 0xBA,
        "quote" => 0xDE,
        "comma" => 0xBC,
        "period" => 0xBE,
        "slash" => 0xBF,
        "backquote" | "grave" => 0xC0,
        _ => return None,
    };
    Some((vk, false))
}

/// Maps a GPUI keystroke key name (e.g. `"m"`, `"f9"`, `"space"`, `"numpad1"`) to its Win32
/// virtual-key code (`VK_*`). Returns `None` for bare modifiers or unmapped keys.
pub fn gpui_key_to_vk(key: &str) -> Option<u32> {
    gpui_key_to_vk_with_shift(key).map(|(vk, _)| vk)
}

pub use platform::{poll_foreground_extra_key, pressed_extra_vks, GlobalHotkeyManager};

#[cfg(windows)]
mod platform {
    use std::collections::HashMap;
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use parking_lot::Mutex;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE,
        WM_APP, WM_HOTKEY, WM_QUIT,
    };

    use super::{
        HotkeyAction, KeybindEntry, EXTRA_RECORDABLE_VKS, HOTKEY_MOD_ALT, HOTKEY_MOD_CTRL,
        HOTKEY_MOD_SHIFT, HOTKEY_MOD_WIN,
    };
    use crate::error::{AudTatoError, Result};

    const WM_APP_REBIND: u32 = WM_APP + 1;
    const MOD_MASK: u32 = 0x0F;
    const HRESULT_HOTKEY_ALREADY_REGISTERED: u32 = 0x8007_0581;

    struct PendingRebind {
        entries: Vec<KeybindEntry>,
        ack: Option<mpsc::SyncSender<()>>,
    }

    /// Zero-polling Win32 global hotkey manager backed by a dedicated `GetMessageW` worker thread.
    ///
    /// Dropping the manager posts `WM_QUIT`, unregisters every OS hotkey, and joins the worker.
    pub struct GlobalHotkeyManager {
        thread_id: u32,
        desired: Arc<Mutex<PendingRebind>>,
        failed: Arc<Mutex<HashMap<HotkeyAction, String>>>,
        thread: Option<JoinHandle<()>>,
    }

    fn key_is_down(vk: u32) -> bool {
        // SAFETY: `GetAsyncKeyState` accepts any Win32 virtual-key code and is read-only.
        unsafe { GetAsyncKeyState(vk as i32) < 0 }
    }

    /// Snapshots extra keys currently held while `expected_hwnd` is the foreground window.
    pub fn pressed_extra_vks(expected_hwnd: isize) -> Vec<u32> {
        if expected_hwnd == 0 {
            return Vec::new();
        }
        let target = HWND(expected_hwnd as *mut core::ffi::c_void);
        // SAFETY: read-only foreground window query.
        if unsafe { GetForegroundWindow() } != target {
            return Vec::new();
        }
        EXTRA_RECORDABLE_VKS
            .iter()
            .copied()
            .filter(|&vk| key_is_down(vk))
            .collect()
    }

    /// Checks whether a newly pressed extra key (numpad, Pause, PrintScreen, ScrollLock, media)
    /// is down while `expected_hwnd` is focused, returning `(modifier_mask, vk)`.
    pub fn poll_foreground_extra_key(
        expected_hwnd: isize,
        initially_down: &[u32],
    ) -> Option<(u32, u32)> {
        if expected_hwnd == 0 {
            return None;
        }
        let target = HWND(expected_hwnd as *mut core::ffi::c_void);
        // SAFETY: read-only foreground window query.
        if unsafe { GetForegroundWindow() } != target {
            return None;
        }
        let vk = EXTRA_RECORDABLE_VKS
            .iter()
            .copied()
            .find(|&vk| !initially_down.contains(&vk) && key_is_down(vk))?;
        let mut mods = 0u32;
        if key_is_down(u32::from(VK_CONTROL.0)) {
            mods |= HOTKEY_MOD_CTRL;
        }
        if key_is_down(u32::from(VK_MENU.0)) {
            mods |= HOTKEY_MOD_ALT;
        }
        if key_is_down(u32::from(VK_SHIFT.0)) {
            mods |= HOTKEY_MOD_SHIFT;
        }
        if key_is_down(u32::from(VK_LWIN.0)) || key_is_down(u32::from(VK_RWIN.0)) {
            mods |= HOTKEY_MOD_WIN;
        }
        Some((mods, vk))
    }

    fn apply_bindings(
        entries: &[KeybindEntry],
        registered: &mut Vec<(i32, HotkeyAction)>,
    ) -> HashMap<HotkeyAction, String> {
        unregister_all(registered);
        let mut failures = HashMap::new();
        for (idx, entry) in entries.iter().enumerate() {
            if entry.vk == 0 {
                continue;
            }
            let id = (idx + 1) as i32;
            let mods = HOT_KEY_MODIFIERS((entry.modifiers & MOD_MASK) | MOD_NOREPEAT.0);
            // SAFETY: thread-associated hotkey (`hwnd = None`), balanced by `UnregisterHotKey`.
            let res = unsafe { RegisterHotKey(None, id, mods, entry.vk) };
            match res {
                Ok(()) => registered.push((id, entry.action)),
                Err(err) => {
                    let reason = if err.code().0 as u32 == HRESULT_HOTKEY_ALREADY_REGISTERED {
                        "Already in use by another app".to_owned()
                    } else {
                        format!("Could not register ({err})")
                    };
                    tracing::warn!(
                        hotkey = %entry.label,
                        action = ?entry.action,
                        "global hotkey registration skipped: {reason}"
                    );
                    failures.insert(entry.action, reason);
                }
            }
        }
        failures
    }

    fn unregister_all(registered: &mut Vec<(i32, HotkeyAction)>) {
        for (id, _) in registered.drain(..) {
            // SAFETY: `id` was registered on this thread with `hwnd = None`.
            unsafe {
                let _ = UnregisterHotKey(None, id);
            }
        }
    }

    impl GlobalHotkeyManager {
        /// Starts the global hotkey worker thread and registers `initial` bindings immediately.
        pub fn new(
            initial: &[KeybindEntry],
            on_action: impl Fn(HotkeyAction) + Send + Sync + 'static,
        ) -> Result<Self> {
            let desired = Arc::new(Mutex::new(PendingRebind {
                entries: initial.to_vec(),
                ack: None,
            }));
            let failed = Arc::new(Mutex::new(HashMap::new()));
            let worker_desired = Arc::clone(&desired);
            let worker_failed = Arc::clone(&failed);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<u32>(1);

            let handle = std::thread::Builder::new()
                .name("audtato-hotkeys".to_owned())
                .spawn(move || {
                    let mut msg = MSG::default();
                    // Force Win32 message queue creation before exposing `tid` to `PostThreadMessageW`.
                    // SAFETY: valid writable `MSG` pointer on the current thread.
                    unsafe {
                        let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
                    }
                    let mut registered: Vec<(i32, HotkeyAction)> = Vec::new();
                    {
                        let snapshot = worker_desired.lock().entries.clone();
                        let failures = apply_bindings(&snapshot, &mut registered);
                        *worker_failed.lock() = failures;
                    }
                    // SAFETY: always valid to query the current Win32 thread id.
                    let tid = unsafe { GetCurrentThreadId() };
                    let _ = ready_tx.send(tid);

                    // Blocking zero-CPU Win32 message loop; exits cleanly on `WM_QUIT` (`0`) or error (`-1`).
                    loop {
                        // SAFETY: `msg` is a valid writable `MSG` buffer on this thread.
                        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
                        if status <= 0 {
                            break;
                        }
                        match msg.message {
                            WM_HOTKEY => {
                                let id = msg.wParam.0 as i32;
                                if let Some((_, action)) =
                                    registered.iter().find(|(reg_id, _)| *reg_id == id)
                                {
                                    on_action(*action);
                                }
                            }
                            WM_APP_REBIND => {
                                let (snapshot, ack) = {
                                    let mut guard = worker_desired.lock();
                                    (guard.entries.clone(), guard.ack.take())
                                };
                                let failures = apply_bindings(&snapshot, &mut registered);
                                *worker_failed.lock() = failures;
                                if let Some(tx) = ack {
                                    let _ = tx.send(());
                                }
                            }
                            _ => {}
                        }
                    }

                    unregister_all(&mut registered);
                })
                .map_err(|e| AudTatoError::Internal(format!("global hotkeys thread: {e}")))?;

            let thread_id = ready_rx.recv().map_err(|_| {
                AudTatoError::Internal("global hotkeys worker exited during startup".to_owned())
            })?;
            Ok(Self {
                thread_id,
                desired,
                failed,
                thread: Some(handle),
            })
        }

        /// Returns a snapshot of actions whose last `RegisterHotKey` call failed.
        pub fn failed_bindings(&self) -> HashMap<HotkeyAction, String> {
            self.failed.lock().clone()
        }

        /// Replaces active global hotkeys live, waits briefly for worker ACK, and returns any
        /// per-action registration failures (e.g. shortcut already in use by another app).
        pub fn update_bindings(&self, entries: &[KeybindEntry]) -> HashMap<HotkeyAction, String> {
            let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
            {
                let mut guard = self.desired.lock();
                guard.entries = entries.to_vec();
                guard.ack = Some(ack_tx);
            }
            // SAFETY: `self.thread_id` is a live thread with an initialized message queue.
            let posted = unsafe {
                PostThreadMessageW(self.thread_id, WM_APP_REBIND, WPARAM(0), LPARAM(0)).is_ok()
            };
            if posted {
                let _ = ack_rx.recv_timeout(Duration::from_millis(500));
            }
            self.failed_bindings()
        }
    }

    impl Drop for GlobalHotkeyManager {
        fn drop(&mut self) {
            // SAFETY: wakes the blocking `GetMessageW` loop with `WM_QUIT` so it unregisters & exits.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::collections::HashMap;

    use super::{HotkeyAction, KeybindEntry};
    use crate::error::Result;

    pub fn pressed_extra_vks(_expected_hwnd: isize) -> Vec<u32> {
        Vec::new()
    }

    pub fn poll_foreground_extra_key(
        _expected_hwnd: isize,
        _initially_down: &[u32],
    ) -> Option<(u32, u32)> {
        None
    }

    /// Cross-platform no-op stub for non-Windows builds.
    pub struct GlobalHotkeyManager;

    impl GlobalHotkeyManager {
        pub fn new(
            _initial: &[KeybindEntry],
            _on_action: impl Fn(HotkeyAction) + Send + Sync + 'static,
        ) -> Result<Self> {
            Ok(Self)
        }

        pub fn failed_bindings(&self) -> HashMap<HotkeyAction, String> {
            HashMap::new()
        }

        pub fn update_bindings(&self, _entries: &[KeybindEntry]) -> HashMap<HotkeyAction, String> {
            HashMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_hotkey_label_and_gpui_key_to_vk_cover_common_keys() {
        assert_eq!(
            format_hotkey_label(HOTKEY_MOD_CTRL | HOTKEY_MOD_SHIFT, 0x4D),
            "Ctrl+Shift+M"
        );
        assert_eq!(
            format_hotkey_label(HOTKEY_MOD_ALT | HOTKEY_MOD_WIN, 0x7B),
            "Alt+Win+F12"
        );
        assert_eq!(format_hotkey_label(HOTKEY_MOD_CTRL, 0x20), "Ctrl+Space");
        assert_eq!(format_hotkey_label(0, 0x61), "Num1");
        assert_eq!(format_hotkey_label(HOTKEY_MOD_CTRL, 0), "Unbound");

        assert_eq!(gpui_key_to_vk("m"), Some(0x4D));
        assert_eq!(gpui_key_to_vk("M"), Some(0x4D));
        assert_eq!(gpui_key_to_vk("0"), Some(0x30));
        assert_eq!(gpui_key_to_vk("9"), Some(0x39));
        assert_eq!(gpui_key_to_vk("f1"), Some(0x70));
        assert_eq!(gpui_key_to_vk("F24"), Some(0x87));
        assert_eq!(gpui_key_to_vk("f25"), None);
        assert_eq!(gpui_key_to_vk("space"), Some(0x20));
        assert_eq!(gpui_key_to_vk("enter"), Some(0x0D));
        assert_eq!(gpui_key_to_vk("escape"), Some(0x1B));
        assert_eq!(gpui_key_to_vk("numpad5"), Some(0x65));
        assert_eq!(gpui_key_to_vk("arrowup"), Some(0x26));
        assert_eq!(gpui_key_to_vk("-"), Some(0xBD));
        assert_eq!(gpui_key_to_vk("control"), None);
        assert_eq!(gpui_key_to_vk("shift"), None);
        assert_eq!(gpui_key_to_vk(""), None);
        assert_eq!(gpui_key_to_vk_with_shift("numpad_7"), Some((0x67, false)));
        assert_eq!(gpui_key_to_vk_with_shift("scrolllock"), Some((0x91, false)));
        assert_eq!(gpui_key_to_vk_with_shift("menu"), Some((0x5D, false)));
        assert_eq!(gpui_key_to_vk_with_shift("back"), Some((0xA6, false)));
        assert_eq!(gpui_key_to_vk_with_shift("forward"), Some((0xA7, false)));

        for (sym, expected_vk) in [
            ("!", 0x31),
            ("@", 0x32),
            ("#", 0x33),
            ("$", 0x34),
            ("%", 0x35),
            ("^", 0x36),
            ("&", 0x37),
            ("*", 0x38),
            ("(", 0x39),
            (")", 0x30),
            ("~", 0xC0),
            ("_", 0xBD),
            ("+", 0xBB),
            ("{", 0xDB),
            ("}", 0xDD),
            ("|", 0xDC),
            (":", 0xBA),
            ("\"", 0xDE),
            ("<", 0xBC),
            (">", 0xBE),
            ("?", 0xBF),
        ] {
            assert_eq!(
                gpui_key_to_vk_with_shift(sym),
                Some((expected_vk, true)),
                "symbol {sym}"
            );
        }
        assert_eq!(format_hotkey_label(0, 0x91), "ScrollLock");
        assert_eq!(format_hotkey_label(0, 0x5D), "Menu");
        assert_eq!(format_hotkey_label(0, 0xA6), "BrowserBack");
        assert_eq!(format_hotkey_label(0, 0xA7), "BrowserForward");
    }

    #[test]
    fn global_hotkey_manager_starts_rebinds_reports_conflicts_and_shuts_down() {
        let mgr = GlobalHotkeyManager::new(&[], |_| {}).expect("start hotkey manager");
        let mods = HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT;
        let fails = mgr.update_bindings(&[
            KeybindEntry {
                action: HotkeyAction::ToggleMicMute,
                modifiers: mods,
                vk: 0x84, // F21
                label: "Ctrl+Alt+Shift+F21".to_owned(),
            },
            KeybindEntry {
                action: HotkeyAction::CycleAudition,
                modifiers: mods,
                vk: 0x84, // Duplicate F21 -> fails on Windows RegisterHotKey
                label: "Ctrl+Alt+Shift+F21".to_owned(),
            },
            KeybindEntry {
                action: HotkeyAction::ToggleMiniMode,
                modifiers: 0,
                vk: 0,
                label: "Unbound".to_owned(),
            },
        ]);
        #[cfg(windows)]
        {
            assert!(
                fails.contains_key(&HotkeyAction::CycleAudition),
                "expected conflict failure for duplicate binding, got {fails:?}"
            );
            assert!(mgr
                .failed_bindings()
                .contains_key(&HotkeyAction::CycleAudition));
        }
        #[cfg(not(windows))]
        assert!(fails.is_empty());

        let cleared = mgr.update_bindings(&[]);
        assert!(cleared.is_empty());
        assert!(mgr.failed_bindings().is_empty());
        drop(mgr);
    }
}
