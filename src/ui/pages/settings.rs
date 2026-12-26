//! Apple macOS System Settings-style Settings page backed by `UserSettings` (atomic JSON save).

use std::path::Path;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, ClipboardItem, Context, Div, ElementId, FontWeight, IntoElement,
    MouseButton, Stateful,
};

use crate::domain::models::{AudioDirection, DualOutputMode};
use crate::plugins::default_scan_dirs;
use crate::system::diagnostics::build_report;
use crate::system::hotkeys::format_hotkey_label;
use crate::system::settings::{
    AccentColor, HotkeyAction, PotatoAppsDisplay, ThemeId, THEME_GROUPS,
};
use crate::system::state_store::{default_state_path, flush_mixer_state};
use crate::system::updater::{
    check_for_update, current_install_mode, download_and_apply_update, UpdateCheckOutcome,
};
use crate::ui::components::controls::{
    button, danger_icon_button, primary_button, segmented, switch, text_input, toggle_pill,
    TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, CHECK, CHEVRON_DOWN, COFFEE, DOWNLOAD, EXTERNAL_LINK, FOLDER,
    HELP_CIRCLE, LINK, PLUS, REFRESH, SHIELD_CHECK, SLIDERS, SPEAKERS_DUAL, TRASH, UPLOAD, WAVE,
};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION,
};
use crate::ui::model::device_display_name;
use crate::ui::overlays::popovers::{PopoverKind, ToastKind};
use crate::ui::pages::{page_column, page_scaffold, page_title};
use crate::ui::state::{default_backup_export_dir, MixerView, UpdateStatus};

const NEW_ISSUE_URL: &str = "https://github.com/Ry0x7/AudTato/issues/new?template=bug_report.md";
const SAMPLE_RATE_CHOICES: [(u32, &str); 3] =
    [(44_100, "44.1 kHz"), (48_000, "48 kHz"), (96_000, "96 kHz")];
const BUFFER_FRAME_CHOICES: [u32; 3] = [128, 256, 512];

/// Category filter tabs at the top of Settings for instant zero-scroll access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    All,
    Appearance,
    Audio,
    PluginsAndImport,
    Keybinds,
    System,
}

impl SettingsTab {
    const ALL: [(Self, &'static str); 6] = [
        (Self::All, "All"),
        (Self::Appearance, "Appearance"),
        (Self::Audio, "Audio"),
        (Self::PluginsAndImport, "Plugins and Import"),
        (Self::Keybinds, "Shortcuts"),
        (Self::System, "System"),
    ];

    fn shows(self, section: Self) -> bool {
        self == Self::All || self == section
    }
}

fn settings_group(title: &'static str, p: &Palette) -> Div {
    div()
        .p(px(20.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(TEXT_SECTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(title),
        )
}

fn setting_row(
    title: impl Into<gpui::SharedString>,
    subtitle: impl Into<gpui::SharedString>,
    control: impl IntoElement,
    p: &Palette,
) -> Div {
    let subtitle = subtitle.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .py(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(title.into()),
                )
                .when(!subtitle.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child(subtitle),
                    )
                }),
        )
        .child(control)
}

impl MixerView {
    pub(crate) fn render_settings_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let s = &self.settings;

        let header = page_title("Settings");

        let tab = self.settings_tab;
        let tab_bar = SettingsTab::ALL.into_iter().fold(
            div().flex().flex_wrap().items_center().gap(px(6.0)),
            |row, (choice, label)| {
                row.child(
                    toggle_pill(
                        ElementId::Name(format!("set-tab-{choice:?}").into()),
                        label,
                        tab == choice,
                        p.accent,
                        &p,
                    )
                    .h(px(28.0))
                    .px(px(12.0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.settings_tab != choice {
                            view.settings_tab = choice;
                            cx.notify();
                        }
                    })),
                )
            },
        );

        // 1. Windows Startup & System Tray
        let startup_card = settings_group("Startup and Tray", &p)
            .child(setting_row(
                "Start AudTato with Windows",
                "",
                switch(
                    "set-launch-startup",
                    s.launch_at_startup,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_launch_at_startup(!view.settings.launch_at_startup, cx),
                ),
                &p,
            ))
            .child(setting_row(
                "Start in the tray",
                "Only when it starts with Windows",
                switch(
                    "set-start-min",
                    s.start_minimized,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_start_minimized(!view.settings.start_minimized, cx),
                ),
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Minimize to the tray",
                "",
                switch(
                    "set-min-tray",
                    s.minimize_to_tray,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.settings.minimize_to_tray = !view.settings.minimize_to_tray;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(setting_row(
                "Close to the tray",
                "AudTato keeps running. Quit it from the tray menu",
                switch(
                    "set-close-tray",
                    s.close_to_tray,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.settings.close_to_tray = !view.settings.close_to_tray;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                &p,
            ));

        // 2. Audio Engine & Listening (Dual Output + Audiophile Mode)
        let mut sr_row = div().flex().items_center().gap(px(6.0));
        for (rate, label) in SAMPLE_RATE_CHOICES {
            sr_row = sr_row.child(
                toggle_pill(
                    ElementId::Name(format!("set-sr-{rate}").into()),
                    label,
                    self.draft_sample_rate == rate,
                    p.accent,
                    &p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.draft_sample_rate = rate;
                    cx.notify();
                })),
            );
        }

        let mut buf_row = div().flex().items_center().gap(px(6.0));
        for frames in BUFFER_FRAME_CHOICES {
            let ms = (frames as f32 / self.draft_sample_rate.max(1) as f32) * 1000.0;
            buf_row = buf_row.child(
                toggle_pill(
                    ElementId::Name(format!("set-buf-{frames}").into()),
                    format!("{frames} ({ms:.1} ms)"),
                    self.draft_buffer_frames == frames,
                    p.accent,
                    &p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.draft_buffer_frames = frames;
                    cx.notify();
                })),
            );
        }

        let engine_dirty = self.draft_sample_rate != self.state.engine.sample_rate
            || self.draft_buffer_frames != self.state.engine.buffer_frames
            || self.draft_exclusive_mode != self.state.engine.exclusive_mode
            || self.draft_safe_buffer_mode != self.state.engine.safe_buffer_mode;

        let vm = self.state.master.voicemeeter_mode;
        let outputs = self.devices_in(AudioDirection::Output);
        // Strictly scoped to Wave Link's Secondary Speakers preference so Potato's independent
        // A2 hardware bus never bleeds into Wave Link Settings.
        let secondary_id = if !vm && self.state.master.dual_output_mirror_audition {
            self.state
                .master
                .a2
                .output_device_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .or_else(|| {
                    s.secondary_speakers_device_id
                        .as_deref()
                        .filter(|id| !id.trim().is_empty())
                })
        } else {
            s.secondary_speakers_device_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
        };
        let secondary_configured = secondary_id.is_some();
        let secondary_connected = secondary_id.is_some_and(|id| outputs.iter().any(|d| d.id == id));
        let secondary_active = self.has_secondary_speakers();
        let secondary_name = device_display_name(secondary_id, &outputs, "Off");
        let primary_label = self.state.master.monitor_display_name().to_owned();
        let compact_sec_label = |raw: &str| -> String {
            let trimmed = raw
                .strip_prefix("Speakers (")
                .or_else(|| raw.strip_prefix("Headphones ("))
                .and_then(|v| v.strip_suffix(')'))
                .unwrap_or(raw)
                .trim();
            let mut chars = trimmed.chars();
            let short: String = chars.by_ref().take(12).collect();
            if chars.next().is_some() {
                format!("{short}…")
            } else if short.is_empty() {
                "Speakers".to_owned()
            } else {
                short
            }
        };
        let secondary_short = compact_sec_label(&secondary_name);
        let secondary_conflict = secondary_configured && !secondary_active;
        let secondary_picker = Self::popover_opener(
            div()
                .id("set-sec-speakers")
                .w(px(230.0))
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(if secondary_conflict {
                    alpha(p.warn, 0.55)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|st| st.bg(p.bg_hover).border_color(p.border_default))
                .child(icon(
                    SPEAKERS_DUAL,
                    14.0,
                    if secondary_conflict {
                        p.warn
                    } else {
                        p.text_accent
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(TEXT_CONTROL))
                        .text_color(p.text_primary)
                        .child(secondary_name),
                )
                .child(icon(CHEVRON_DOWN, 11.0, p.text_secondary)),
            PopoverKind::SecondarySpeakers,
            cx,
        );

        let dual_mode = self.state.master.dual_output_mode;
        let out_primary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
        let out_secondary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
        let out_both: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));

        let active_latency_ms = f64::from(self.engine_status.buffer_frames) * 1000.0
            / f64::from(self.engine_status.sample_rate.max(1));
        let fmt_summary = if self.engine_status.output_format.is_empty() {
            "32-bit Float Shared".to_owned()
        } else {
            self.engine_status.output_format.clone()
        };

        let audio_card = settings_group("Audio", &p)
            .child(setting_row(
                "Sample Rate",
                format!("Now: {} Hz", self.engine_status.sample_rate),
                sr_row,
                &p,
            ))
            .child(setting_row(
                "Buffer Size",
                format!(
                    "Now: {} frames, {active_latency_ms:.1} ms · {} dropouts · {} input gaps",
                    self.engine_status.buffer_frames,
                    self.engine_status.xrun_count,
                    self.engine_status.capture_gaps.iter().sum::<u64>()
                ),
                buf_row,
                &p,
            ))
            .child(setting_row(
                "Exclusive Mode",
                "AudTato takes over the device, so other apps can't play on it",
                switch(
                    "set-exclusive",
                    self.draft_exclusive_mode,
                    p.warn,
                    &p,
                    cx,
                    |view, cx| {
                        view.draft_exclusive_mode = !view.draft_exclusive_mode;
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(setting_row(
                "Anti-Stutter Mode",
                "For laptops, Bluetooth and headsets that crackle. Adds a little delay",
                switch(
                    "set-safe-buffer",
                    self.draft_safe_buffer_mode,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| {
                        view.draft_safe_buffer_mode = !view.draft_safe_buffer_mode;
                        cx.notify();
                    },
                ),
                &p,
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_muted)
                                    .child(format!(
                                        "{} · {fmt_summary} · API {}",
                                        self.engine_status.backend_name, self.config.bind_addr
                                    )),
                            )
                            .when(self.engine_status.virtual_mic_isolated, |d| {
                                d.child(
                                    div()
                                        .h(px(20.0))
                                        .px(px(7.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(alpha(p.success, 0.14))
                                        .border_1()
                                        .border_color(alpha(p.success, 0.35))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.success)
                                        .child(icon(SHIELD_CHECK, 11.0, p.success))
                                        .child("Mic kept out of screen shares"),
                                )
                            }),
                    )
                    .child(
                        primary_button("set-apply-engine", "Apply", &p)
                            .when(!engine_dirty, |d| d.opacity(0.72))
                            .on_click(
                                cx.listener(|view, _, _, cx| view.apply_engine_settings(cx)),
                            ),
                    ),
            )
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Audiophile Mode",
                "Plays music channels without effects, at 48 or 96 kHz where your device allows it",
                switch(
                    "set-audiophile",
                    s.audiophile_mode,
                    p.success,
                    &p,
                    cx,
                    |view, cx| view.set_audiophile_mode(!view.settings.audiophile_mode, cx),
                ),
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Low-Power Mode",
                "Slower meters and no spectrum, for older laptops",
                switch(
                    "set-low-resource",
                    s.low_resource_mode,
                    p.accent,
                    &p,
                    cx,
                    |view, cx| view.set_low_resource_mode(!view.settings.low_resource_mode, cx),
                ),
                &p,
            ))
            .when(!vm, |d| {
                d.child(setting_row(
                    "Separate running apps on start",
                    "Gives each app that's playing its own channel",
                    switch(
                        "set-auto-sep-launch",
                        s.auto_separate_apps_on_launch,
                        p.accent,
                        &p,
                        cx,
                        |view, cx| {
                            view.set_auto_separate_apps_on_launch(
                                !view.settings.auto_separate_apps_on_launch,
                                cx,
                            )
                        },
                    ),
                    &p,
                ))
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(setting_row(
                    "Second Output",
                    if secondary_active {
                        format!(
                            "Also plays {primary_label} here. Switch with Ctrl+Shift+O"
                        )
                    } else if secondary_configured && !self.state.master.dual_output_mirror_audition {
                        format!(
                            "Paused through the API. Pick a device to play {primary_label} here again"
                        )
                    } else if secondary_configured && !secondary_connected {
                        "This device is disconnected. Plug it in or pick another".to_owned()
                    } else if secondary_configured {
                        format!(
                            "{primary_label} already plays on this device. Pick a different one to add {primary_label} there"
                        )
                    } else {
                        format!(
                            "Play {primary_label} on a second headset or speakers too"
                        )
                    },
                    secondary_picker,
                    &p,
                ))
                .when(secondary_active, |d| {
                    let desc = format!(
                        "{primary_label} plays on the first device, {secondary_short} or both"
                    );
                    d.child(setting_row(
                        "Listen On",
                        desc,
                        segmented(
                            "set-dual-output-mode",
                            vec![
                                (
                                    primary_label.clone().into(),
                                    dual_mode == DualOutputMode::Primary,
                                    out_primary,
                                ),
                                (
                                    secondary_short.into(),
                                    dual_mode == DualOutputMode::Secondary,
                                    out_secondary,
                                ),
                                ("Both".into(), dual_mode == DualOutputMode::Both, out_both),
                            ],
                            &p,
                            cx,
                        ),
                        &p,
                    ))
                })
            });

        // 3. VST Plugin Scan Folders
        let mut default_dirs_col = div().flex().flex_col().gap(px(4.0));
        for dir in default_scan_dirs() {
            let exists = dir.is_dir();
            default_dirs_col = default_dirs_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .bg(p.bg_inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if exists {
                        p.success
                    } else {
                        p.text_muted
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(if exists {
                                p.text_secondary
                            } else {
                                p.text_muted
                            })
                            .child(dir.display().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .child(if exists { "Default" } else { "Not found" }),
                    ),
            );
        }

        let mut custom_dirs_col = div().flex().flex_col().gap(px(4.0));
        for (idx, path) in s.vst_scan_paths.iter().enumerate() {
            let exists = Path::new(path).is_dir();
            let path_rm = path.clone();
            custom_dirs_col = custom_dirs_col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .bg(p.bg_inset)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if exists {
                        p.accent
                    } else {
                        p.warn
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_primary)
                            .child(path.clone()),
                    )
                    .child(
                        danger_icon_button(
                            ElementId::Name(format!("set-vst-rm-{idx}").into()),
                            TRASH,
                            p.text_muted,
                            &p,
                        )
                        .size(px(24.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.remove_vst_scan_path(&path_rm, cx);
                        })),
                    ),
            );
        }

        let vst_card = settings_group("Plugin Folders", &p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input(
                        "set-vst-path-input",
                        TextFieldId::VstScanPath,
                        &self.vst_path_draft,
                        "Folder path, like D:\\Audio\\VST3",
                        Some(FOLDER),
                        self.focused_field == Some(TextFieldId::VstScanPath),
                        &p,
                        cx,
                    )))
                    .child(
                        button("set-vst-add", Some(PLUS), "Add Folder", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.add_vst_scan_path(cx))),
                    )
                    .child(
                        button(
                            "set-vst-rescan",
                            Some(REFRESH),
                            if self.scanning_plugins {
                                "Scanning..."
                            } else {
                                "Rescan"
                            },
                            &p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| view.scan_plugins_async(cx))),
                    ),
            )
            .when(!s.vst_scan_paths.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Your folders"),
                )
                .child(custom_dirs_col)
            })
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .child("Standard folders"),
            )
            .child(default_dirs_col);

        // 4. Recordings Folder
        let rec_dir = self.recordings_dir().display().to_string();
        let recordings_card = settings_group("Recordings", &p).child(setting_row(
            "Recordings Folder",
            rec_dir,
            button("set-open-rec", Some(FOLDER), "Open Folder", &p)
                .on_click(cx.listener(|view, _, _, cx| view.open_recordings_folder(cx))),
            &p,
        ));

        // 5. Global Keybinds
        let core_actions: [(HotkeyAction, &str, &str); 6] = [
            (
                HotkeyAction::ToggleMicMute,
                "Toggle Mic Mute",
                "In every mix",
            ),
            (
                HotkeyAction::CycleAudition,
                "Switch What You Hear",
                "My Mix, Stream or Both",
            ),
            (
                HotkeyAction::CycleDualOutput,
                "Switch Output",
                "Headset, speakers or both",
            ),
            (HotkeyAction::ToggleRecording, "Start / Stop Recording", ""),
            (HotkeyAction::ToggleMiniMode, "Toggle Mini Mode", ""),
            (HotkeyAction::ShowHideWindow, "Show / Hide AudTato", ""),
        ];

        let render_keybind_row = |idx_tag: String,
                                  action: HotkeyAction,
                                  title: String,
                                  subtitle: String,
                                  cx: &mut Context<Self>| {
            let entry = s.keybinds.iter().find(|k| k.action == action);
            let bound = entry.is_some_and(|e| e.vk != 0);
            let recording = self.recording_hotkey == Some(action);
            let failure = self.hotkey_failures.get(&action).cloned();
            let pill_text = if recording {
                "Press keys (Esc to cancel)".to_owned()
            } else if let Some(e) = entry.filter(|e| e.vk != 0) {
                if e.label.trim().is_empty() {
                    format_hotkey_label(e.modifiers, e.vk)
                } else {
                    e.label.clone()
                }
            } else {
                "Not set".to_owned()
            };

            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(5.0))
                .px(px(10.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(if recording {
                    alpha(p.accent, 0.08)
                } else if failure.is_some() {
                    alpha(p.warn, 0.06)
                } else {
                    p.bg_inset
                })
                .when(recording, |d| {
                    d.border_1().border_color(alpha(p.accent, 0.45))
                })
                .when(!recording && failure.is_some(), |d| {
                    d.border_1().border_color(alpha(p.warn, 0.35))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .when(!subtitle.is_empty(), |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(subtitle),
                            )
                        })
                        .when_some(failure.clone(), |d, reason| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.warn)
                                    .child(reason),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(ElementId::Name(format!("set-hk-rec-{idx_tag}").into()))
                                .h(px(28.0))
                                .px(px(10.0))
                                .min_w(px(118.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(RADIUS_CONTROL))
                                .text_size(px(TEXT_CAPTION))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(if recording || bound {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .cursor_pointer()
                                .map(|d| {
                                    if recording {
                                        d.bg(alpha(p.accent, 0.18))
                                            .border_1()
                                            .border_color(p.accent)
                                            .text_color(p.text_accent)
                                    } else if failure.is_some() {
                                        d.bg(p.bg_elevated)
                                            .border_1()
                                            .border_color(alpha(p.warn, 0.7))
                                            .text_color(p.warn)
                                            .hover(|st| st.bg(p.bg_hover))
                                    } else if bound {
                                        d.bg(p.bg_elevated)
                                            .text_color(p.text_primary)
                                            .hover(|st| st.bg(p.bg_hover))
                                    } else {
                                        d.bg(p.bg_inset).text_color(p.text_muted).hover(|st| {
                                            st.bg(p.bg_hover).text_color(p.text_secondary)
                                        })
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.start_recording_hotkey(action, window, cx);
                                }))
                                .child(pill_text),
                        )
                        .when(bound, |d| {
                            d.child(
                                button(
                                    ElementId::Name(format!("set-hk-clr-{idx_tag}").into()),
                                    None,
                                    "Clear",
                                    &p,
                                )
                                .h(px(28.0))
                                .px(px(8.0))
                                .text_color(p.text_secondary)
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.clear_hotkey(action, cx);
                                    },
                                )),
                            )
                        }),
                )
        };

        let mut keybinds_list = div().flex().flex_col().gap(px(5.0));
        for (idx, (action, title, subtitle)) in core_actions.into_iter().enumerate() {
            keybinds_list = keybinds_list.child(render_keybind_row(
                format!("core-{idx}"),
                action,
                title.to_owned(),
                subtitle.to_owned(),
                cx,
            ));
        }
        keybinds_list = keybinds_list.child(
            div()
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(TEXT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child("Sound pads"),
        );
        for pad_idx in 0u8..6 {
            let pad_sub = self
                .sound_pads
                .get(usize::from(pad_idx))
                .map(|pad| format!("Plays {}", pad.name))
                .unwrap_or_else(|| "No clip yet".to_owned());
            keybinds_list = keybinds_list.child(render_keybind_row(
                format!("pad-{pad_idx}"),
                HotkeyAction::TriggerSoundPad(pad_idx),
                format!("Pad {}", pad_idx + 1),
                pad_sub,
                cx,
            ));
        }

        let keybinds_card = div()
            .p(px(20.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child("Global Shortcuts"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("These work while you're in other apps. Click one to change it."),
                            ),
                    )
                    .child(
                        button("set-hk-reset", Some(REFRESH), "Reset Defaults", &p)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.reset_hotkeys_to_defaults(cx);
                            })),
                    ),
            )
            .when(!self.hotkey_failures.is_empty(), |d| {
                d.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(alpha(p.warn, 0.10))
                        .border_1()
                        .border_color(alpha(p.warn, 0.45))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon(ALERT_TRIANGLE, 15.0, p.warn))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "Shortcuts already used by another app: {}. Click a highlighted one to change it, or close that app and click Retry.",
                                    self.hotkey_failures.len()
                                )),
                        )
                        .child(
                            button("set-hk-retry", Some(REFRESH), "Retry", &p).on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.retry_hotkey_registration(cx);
                                }),
                            ),
                        ),
                )
            })
            .child(keybinds_list);

        // 6. Appearance (17-theme grouped swatch gallery + accent pills) & Workspace
        let active_theme = s.effective_theme();
        let accent = s.accent_color;
        let make_theme_card = |theme: ThemeId, cx: &mut Context<Self>| {
            let selected = active_theme == theme;
            let preview = Palette::for_theme_and_accent(theme, accent);
            div()
                .id(ElementId::Name(format!("set-theme-{theme:?}").into()))
                .w(px(150.0))
                .p(px(10.0))
                .rounded(px(RADIUS_CONTROL + 2.0))
                .bg(if selected {
                    alpha(p.accent, 0.12)
                } else {
                    p.bg_inset
                })
                .border_1()
                .border_color(if selected { p.accent } else { p.border_subtle })
                .flex()
                .flex_col()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(|st| {
                    st.bg(if selected {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_hover
                    })
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| view.set_theme(theme, cx)))
                .child(
                    // 4-color live preview: canvas, card, accent, mint
                    div()
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(preview.bg_canvas)
                        .border_1()
                        .border_color(preview.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .w(px(42.0))
                                .h(px(14.0))
                                .rounded(px(4.0))
                                .bg(preview.bg_surface)
                                .border_1()
                                .border_color(preview.border_subtle),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .size(px(9.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.accent),
                                )
                                .child(
                                    div()
                                        .size(px(9.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.success),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(theme.display_name()),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(preview.bg_canvas)
                                        .border_1()
                                        .border_color(preview.border_subtle)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(preview.text_secondary)
                                        .child(if theme.is_dark() { "Dark" } else { "Light" }),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(
                                div()
                                    .size(px(18.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(p.accent)
                                    .child(icon(CHECK, 11.0, ink_on(p.accent))),
                            )
                        }),
                )
        };

        let theme_gallery = THEME_GROUPS.into_iter().fold(
            div().flex().flex_col().gap(px(10.0)).child(
                div().flex().flex_col().gap(px(2.0)).child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child("Theme"),
                ),
            ),
            |col, (group, themes)| {
                col.child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(group.to_uppercase()),
                )
                .child(
                    themes
                        .iter()
                        .fold(div().flex().flex_wrap().gap(px(8.0)), |row, &theme| {
                            row.child(make_theme_card(theme, cx))
                        }),
                )
            },
        );

        let accent_pills = AccentColor::ALL.into_iter().fold(
            div().flex().flex_wrap().items_center().gap(px(8.0)),
            |row, choice| {
                let selected = accent == choice;
                let base = div()
                    .id(ElementId::Name(format!("set-accent-{choice:?}").into()))
                    .flex_none()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PILL))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.set_accent_color(choice, cx)));
                row.child(match choice.resolve_hex(active_theme.is_dark()) {
                    None => base
                        .px(px(10.0))
                        .bg(if selected {
                            alpha(p.accent, 0.14)
                        } else {
                            p.bg_inset
                        })
                        .border_1()
                        .border_color(if selected { p.accent } else { p.border_subtle })
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if selected { p.accent } else { p.text_secondary })
                        .hover(|st| st.bg(p.bg_hover))
                        .child(choice.display_name()),
                    Some(hex) => {
                        let swatch: gpui::Hsla = gpui::rgb(hex).into();
                        base.w(px(26.0))
                            .bg(swatch)
                            .border_2()
                            .border_color(if selected {
                                p.text_primary
                            } else {
                                p.border_subtle
                            })
                            .hover(|st| st.opacity(0.85))
                            .when(selected, |d| d.child(icon(CHECK, 12.0, ink_on(swatch))))
                    }
                })
            },
        );

        let to_wavelink: ViewAction = Rc::new(|v, cx| v.switch_to_wavelink_workspace(cx));
        let to_potato: ViewAction = Rc::new(|v, cx| v.switch_to_voicemeeter_workspace(cx));
        let apps_display = s.potato_apps_display;
        let to_inline_apps: ViewAction =
            Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::InlineBay, cx));
        let to_compact_apps: ViewAction =
            Rc::new(|v, cx| v.set_potato_apps_display(PotatoAppsDisplay::CompactPill, cx));

        let appearance_card = settings_group("Appearance", &p)
            .child(theme_gallery)
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Accent Color",
                "",
                accent_pills,
                &p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Mixer Layout",
                "Wave Link is a grid of channels and mixes. Potato is a console with A1-A5 and B1-B3",
                segmented(
                    "set-mixer-layout",
                    vec![
                        ("Wave Link".into(), !vm, to_wavelink),
                        ("Potato".into(), vm, to_potato),
                    ],
                    &p,
                    cx,
                ),
                &p,
            ))
            .when(vm, |d| {
                d.child(setting_row(
                    "Apps in Virtual Channels",
                    "Show each app's slider in the channel, or one button that opens them",
                    segmented(
                        "set-potato-apps-display",
                        vec![
                            (
                                "Sliders".into(),
                                apps_display == PotatoAppsDisplay::InlineBay,
                                to_inline_apps,
                            ),
                            (
                                "Button".into(),
                                apps_display == PotatoAppsDisplay::CompactPill,
                                to_compact_apps,
                            ),
                        ],
                        &p,
                        cx,
                    ),
                    &p,
                ))
            })
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Setup Wizard",
                "Set up your headphones, mic and Discord again",
                button("set-rerun-wiz", Some(WAVE), "Run Again", &p)
                    .on_click(cx.listener(|view, _, _, cx| view.open_onboarding(cx))),
                &p,
            ));

        page_scaffold(
            "settings-page",
            page_column()
                .child(header)
                .child(tab_bar)
                .when(tab.shows(SettingsTab::Appearance), |d| {
                    d.child(appearance_card)
                })
                .when(tab.shows(SettingsTab::Audio), |d| {
                    d.child(audio_card)
                        .child(self.render_diagnostics_card(&p, cx))
                })
                .when(tab.shows(SettingsTab::PluginsAndImport), |d| {
                    d.child(self.render_backup_and_migration_card(&p, cx))
                        .child(vst_card)
                        .child(self.render_move_in_card(&p, cx))
                })
                .when(tab.shows(SettingsTab::System), |d| d.child(startup_card))
                .when(tab.shows(SettingsTab::Keybinds), |d| d.child(keybinds_card))
                .when(tab.shows(SettingsTab::System), |d| {
                    d.child(recordings_card)
                        .child(self.render_updates_card(&p, cx))
                        .child(self.render_support_card(&p, cx))
                }),
        )
    }

    fn render_diagnostics_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let card = settings_group("Diagnostic Report", p).child(setting_row(
            "Buzzing, crackling or no sound?",
            "A list of your devices, routing and recent errors. Nothing leaves this PC until you send it",
            primary_button("set-diag-create", "Create Report", p)
                .on_click(cx.listener(|view, _, _, cx| view.create_diagnostic_report(cx))),
            p,
        ));
        let Some(report) = &self.diagnostic_report else {
            return card;
        };
        card.child(
            div()
                .id("diag-report")
                .max_h(px(260.0))
                .overflow_y_scroll()
                .p(px(12.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .text_size(px(TEXT_CAPTION))
                .font_family(MONO_FONT_FAMILY)
                .text_color(p.text_secondary)
                .children(
                    report
                        .lines()
                        .map(|line| div().min_h(px(14.0)).child(line.to_owned())),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    primary_button("set-diag-copy", "Copy Report", p)
                        .on_click(cx.listener(|view, _, _, cx| view.copy_diagnostic_report(cx))),
                )
                .child(
                    button("set-diag-save", Some(DOWNLOAD), "Save as File…", p)
                        .on_click(cx.listener(|view, _, _, cx| view.save_diagnostic_report(cx))),
                )
                .child(
                    button(
                        "set-diag-issue",
                        Some(EXTERNAL_LINK),
                        "Post on GitHub (public)",
                        p,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.copy_diagnostic_report(cx);
                        cx.open_url(NEW_ISSUE_URL);
                    })),
                ),
        )
    }

    /// Device and process queries block, so the report is built off the UI thread.
    fn create_diagnostic_report(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let report = bg.spawn(async move { build_report(&service) }).await;
            let _ = this.update(cx, |view, cx| {
                view.engine_status = view.service.engine_status();
                view.diagnostic_report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_diagnostic_report(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.diagnostic_report.clone() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(report));
        self.push_toast(
            "Report copied. Paste it where you want to send it.",
            ToastKind::Success,
            cx,
        );
    }

    fn save_diagnostic_report(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.diagnostic_report.clone() else {
            return;
        };
        let rx = cx.prompt_for_new_path(&default_backup_export_dir(), Some("audtato-report.txt"));
        cx.spawn(async move |this, cx| {
            let saved = match rx.await {
                Ok(Ok(Some(path))) => std::fs::write(&path, report).map_err(|e| e.to_string()),
                Ok(Err(err)) => Err(err.to_string()),
                _ => return,
            };
            let _ = this.update(cx, |view, cx| match saved {
                Ok(()) => view.push_toast("Report saved.", ToastKind::Success, cx),
                Err(err) => view.push_toast(
                    format!("Couldn't save the report: {err}"),
                    ToastKind::Error,
                    cx,
                ),
            });
        })
        .detach();
    }

    fn render_backup_and_migration_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut card = settings_group("Backup", p)
            .child(setting_row(
                "Export",
                "Everything in one file: settings, channels, pads and profiles",
                button("set-backup-export", Some(DOWNLOAD), "Export…", p)
                    .on_click(cx.listener(|view, _, _, cx| view.pick_and_export_backup(cx))),
                p,
            ))
            .child(setting_row(
                "Import",
                "An AudTato backup, or an AudLink folder",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button("set-backup-import-file", Some(UPLOAD), "Import File…", p).on_click(
                            cx.listener(|view, _, _, cx| {
                                view.pick_and_import_backup(cx);
                            }),
                        ),
                    )
                    .child(
                        button(
                            "set-backup-import-folder",
                            Some(FOLDER),
                            "Import Folder…",
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.pick_and_import_legacy_folder(cx);
                        })),
                    ),
                p,
            ));

        if !self.detected_legacy_installs.is_empty() {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, install) in self.detected_legacy_installs.iter().enumerate() {
                let mut summary_parts = Vec::new();
                if install.has_settings {
                    summary_parts.push("settings".to_owned());
                }
                if install.has_state {
                    summary_parts.push("mixer state".to_owned());
                }
                if install.has_workspaces {
                    summary_parts.push("workspaces".to_owned());
                }
                if install.profile_count > 0 {
                    summary_parts.push(format!("profiles: {}", install.profile_count));
                }
                let details = if summary_parts.is_empty() {
                    install.data_dir.display().to_string()
                } else {
                    format!(
                        "{} · {}",
                        summary_parts.join(" · "),
                        install.data_dir.display()
                    )
                };
                let title = format!("{} Data", install.app_name);
                let button_label = format!("Import from {}", install.app_name);
                let install_clone = install.clone();
                rows = rows.child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_inset)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child(details),
                                ),
                        )
                        .child(
                            primary_button(
                                ElementId::Name(format!("set-legacy-import-{idx}").into()),
                                button_label,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.import_legacy_installation(install_clone.clone(), cx);
                                },
                            )),
                        ),
                );
            }
            card = card
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Found on this PC"),
                )
                .child(rows);
        }
        card
    }

    fn render_move_in_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut card = settings_group("Move from Another App", p)
            .child(setting_row(
                "Voicemeeter or Wave Link 3 setup",
                "You see what comes over before anything changes",
                button("set-move-in-browse", Some(FOLDER), "Choose a file…", p)
                    .on_click(cx.listener(|view, _, _, cx| view.pick_setup_file(cx))),
                p,
            ))
            .children(self.render_found_setups(true, p, cx))
            .child(setting_row(
                "Potato Layout",
                "Six empty channels with A1-A5 and B1-B3. Saves your current mix first",
                button("set-vm-potato", Some(SLIDERS), "Load Layout", p).on_click(cx.listener(
                    |view, _, _, cx| {
                        view.apply_voicemeeter_potato_preset(cx);
                    },
                )),
                p,
            ))
            .child(setting_row(
                "Mic Plugins",
                "From Wave Link 2, Cantabile or Light Host",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button(
                            "set-vst-guide-toggle",
                            Some(if self.settings_vst_guide_open {
                                CHEVRON_DOWN
                            } else {
                                HELP_CIRCLE
                            }),
                            "Where's the file?",
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.toggle_settings_vst_guide(cx);
                        })),
                    )
                    .child(
                        button("set-vst-chain-import", Some(FOLDER), "Choose a file…", p).on_click(
                            cx.listener(|view, _, _, cx| {
                                if let Some(id) = view.mic_or_first_channel_id() {
                                    view.pick_and_import_vst_chain(id, cx);
                                }
                            }),
                        ),
                    ),
                p,
            ))
            .when(self.settings_vst_guide_open, |d| {
                d.child(crate::ui::overlays::onboarding::vst_host_guide_box(p))
            });

        if !self.detected_vst_chains.is_empty() {
            let mut vst_rows = div().flex().flex_col().gap(px(6.0));
            for (idx, found) in self.detected_vst_chains.iter().enumerate() {
                let title = format!("{} · {}", found.host, found.file_name);
                let full_path = found.path.display().to_string();
                let import_path = found.path.clone();
                vst_rows = vst_rows.child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_inset)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child(full_path),
                                ),
                        )
                        .child(
                            button(
                                ElementId::Name(format!("set-vst-import-auto-{idx}").into()),
                                Some(DOWNLOAD),
                                "Import",
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    if let Some(id) = view.mic_or_first_channel_id() {
                                        view.import_vst_chain_file(id, import_path.clone(), cx);
                                    }
                                },
                            )),
                        ),
                );
            }
            card = card
                .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Mic plugins found on this PC"),
                )
                .child(vst_rows);
        }

        card
    }

    fn render_updates_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let checking = self.update_status == UpdateStatus::Checking;
        let status: Option<(String, String)> = match &self.update_status {
            UpdateStatus::Idle | UpdateStatus::Available(_) => None,
            UpdateStatus::Checking => Some(("Checking GitHub…".into(), "".into())),
            UpdateStatus::UpToDate => Some(("You're up to date".into(), "".into())),
            UpdateStatus::Installing => Some((
                "Downloading update…".into(),
                "AudTato restarts when it's done".into(),
            )),
            UpdateStatus::Failed(err) => Some(("Update failed".into(), err.clone())),
        };
        let available = match &self.update_status {
            UpdateStatus::Available(rel) => Some(rel.clone()),
            _ => None,
        };

        settings_group("Updates", p)
            .child(setting_row(
                format!(
                    "AudTato v{} · {}",
                    env!("CARGO_PKG_VERSION"),
                    current_install_mode().label()
                ),
                "From GitHub. Each download is checked before it installs",
                button(
                    "set-check-update",
                    Some(REFRESH),
                    if checking {
                        "Checking…"
                    } else {
                        "Check for Updates"
                    },
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.check_for_updates(cx))),
                p,
            ))
            .child(setting_row(
                "Check when AudTato starts",
                "",
                switch(
                    "set-auto-update",
                    self.settings.auto_update,
                    p.accent,
                    p,
                    cx,
                    |view, cx| {
                        view.settings.auto_update = !view.settings.auto_update;
                        view.save_user_settings();
                        cx.notify();
                    },
                ),
                p,
            ))
            .when_some(status, |d, (title, subtitle)| {
                d.child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                    .child(setting_row(title, subtitle, div(), p))
            })
            .when_some(available, |d, rel| {
                let notes = if rel.notes_summary.is_empty() {
                    format!("{} is ready to install", rel.tag)
                } else {
                    rel.notes_summary
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                };
                let url = rel.html_url.clone();
                d.child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
                    .child(setting_row(
                        format!("v{} available", rel.version),
                        notes,
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                button("set-release-notes", Some(LINK), "Release Notes", p)
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(
                                primary_button("set-install-update", "Update & Restart", p)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.install_update(cx)),
                                    ),
                            ),
                        p,
                    ))
            })
    }

    fn render_support_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let reminders_on = !self.settings.support_prompt.dismissed_forever;
        settings_group("About", p)
            .child(setting_row(
                format!("AudTato v{}", env!("CARGO_PKG_VERSION")),
                "Free and open source. No tracking",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        primary_button("set-github-sponsors", "GitHub Sponsors", p)
                            .on_click(cx.listener(|view, _, _, cx| view.open_github_sponsors(cx))),
                    )
                    .child(
                        button("set-kofi-support", Some(COFFEE), "Ko-fi", p)
                            .h(px(30.0))
                            .on_click(cx.listener(|view, _, _, cx| view.open_kofi(cx))),
                    ),
                p,
            ))
            .child(div().h(px(1.0)).w_full().bg(p.bg_subtle))
            .child(setting_row(
                "Support reminders",
                "Asks now and then if you'd like to support AudTato",
                switch(
                    "set-support-reminders",
                    reminders_on,
                    p.accent,
                    p,
                    cx,
                    |view, cx| {
                        let next = view.settings.support_prompt.dismissed_forever;
                        view.set_support_reminders_enabled(next, cx);
                    },
                ),
                p,
            ))
    }

    /// One background release check; the result lands in `update_status`.
    pub(crate) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Installing
        ) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let outcome = bg
                .spawn(async move { check_for_update(env!("CARGO_PKG_VERSION")) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.update_status = match outcome {
                    Ok(UpdateCheckOutcome::UpdateAvailable(rel)) => UpdateStatus::Available(rel),
                    Ok(UpdateCheckOutcome::UpToDate { .. }) => UpdateStatus::UpToDate,
                    Err(err) => UpdateStatus::Failed(err.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Persists everything, downloads + verifies off the UI thread, launches
    /// the installer / swap script, then quits so it can replace the exe.
    pub(crate) fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available(rel) = &self.update_status else {
            return;
        };
        let rel = rel.clone();
        self.save_user_settings();
        flush_mixer_state(&self.service, &default_state_path());
        self.update_status = UpdateStatus::Installing;
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move { download_and_apply_update(&rel) })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(_) => cx.quit(),
                Err(err) => {
                    view.update_status = UpdateStatus::Failed(err.to_string());
                    view.push_toast(format!("Update failed: {err}"), ToastKind::Error, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
