//! Adaptive `400×560` Mini Mode studio console:
//! - Mode A (Compact 3-Strip Vertical Mini-Console) for single-input / 1–2 output Simple setups
//!   with aligned `0 dB` fader baselines, 1-click noise cleanup, per-mix sends, and slim utility bar.
//! - Mode B (Sleek Multi-Channel Hardware Rows) for multi-input, >2-mix, or Full Mode setups
//!   with surface cards, horizontal `console_fader`s, recessed meters, and gain-reset readouts.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, relative, Context, Div, ElementId, FontWeight, Hsla, IntoElement,
    KeyDownEvent, MouseButton, Role, Stateful, Window, WindowControlArea,
};

use crate::domain::models::{
    AudioSource, AuditionTarget, ChannelId, ChannelKind, ChannelState, MixColumnId, MixerState,
    OutputBus,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{console_fader, SliderInput};
use crate::ui::components::live_meters::{MeterKey, MeterSource};
use crate::ui::design::icons::{
    brand_mark, icon, BROADCAST, EQ_BANDS, EYE, EYE_OFF, HEADPHONES, MICROPHONE, MINI_WINDOW, PIN,
    PIN_OFF, PLUS, RECORD_DOT, ROUTING, SHIELD_CHECK, SLIDERS, STOP_SQUARE, VOLUME, VOLUME_MUTED,
    WIN_CLOSE, WIN_MIN,
};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::model::{format_db, format_duration_ms, format_percent, gain_db_to_ratio};
use crate::ui::pages::channel_card::{fx_active, kind_badge};
use crate::ui::pages::effects::{fx_focus, is_hardware_input_channel};
use crate::ui::state::MixerView;

// Fixed top and bottom zone heights keep the recessed fader well and 0 dB unity line
// strictly level across Input and Output strips in Mode A.
const MINI_TOP_ROW1_H: f32 = 24.0;
const MINI_TOP_ROW2_H: f32 = 26.0;
const MINI_TOP_GAP: f32 = 6.0;
const MINI_TOP_ZONE_H: f32 = MINI_TOP_ROW1_H + MINI_TOP_ROW2_H + MINI_TOP_GAP;

const MINI_READOUT_H: f32 = 24.0;
const MINI_MUTE_H: f32 = 28.0;
const MINI_BOTTOM_GAP: f32 = 5.0;
const MINI_BOTTOM_ZONE_H: f32 = MINI_READOUT_H + MINI_MUTE_H + MINI_BOTTOM_GAP;

/// Returns `true` when Mini Mode should render the compact 3-strip vertical studio console
/// (Mode A): Simple Mixer is active, there is exactly 1 visible input, and `1..=2` visible mixes.
pub(crate) fn use_mini_vertical_console(state: &MixerState, simple_active: bool) -> bool {
    if !simple_active {
        return false;
    }
    let visible_inputs = state.channels.iter().filter(|c| !c.hidden).count();
    let visible_mixes = state.visible_mix_count();
    visible_inputs == 1 && (1..=2).contains(&visible_mixes)
}

/// Finds the primary hardware mic for quick mute and cleanup controls, matching hardware capture
/// inputs (such as Potato `HW Input 1` `Aux` channels with an `InputDevice`) first and falling
/// back to `ChannelKind::Mic`.
pub(crate) fn primary_hardware_mic(channels: &[ChannelState]) -> Option<&ChannelState> {
    channels
        .iter()
        .find(|c| !c.hidden && is_hardware_input_channel(c))
        .or_else(|| channels.iter().find(|c| is_hardware_input_channel(c)))
        .or_else(|| channels.iter().find(|c| c.kind == ChannelKind::Mic))
}

/// Returns `true` when one-click mic cleanup (noise suppression or noise gate) is active and not
/// bypassed.
pub(crate) fn is_mini_cleanup_active(ch: &ChannelState) -> bool {
    let dsp = &ch.dsp_chain;
    !dsp.dsp_bypass && (dsp.noise_suppression.enabled || dsp.noise_gate.enabled)
}

/// Returns `true` only when the noise gate is enabled, not bypassed, and the audio engine is
/// running so Mini Mode never displays a misleading `"Closed"` badge when the gate is inactive.
pub(crate) fn show_mini_gate_badge(ch: &ChannelState, engine_running: bool) -> bool {
    let dsp = &ch.dsp_chain;
    engine_running && !dsp.dsp_bypass && dsp.noise_gate.enabled
}

/// Maps focused Mini Mode fader keys to `SliderInput` adjustments (`Arrow` = ±1 dB,
/// `Shift+Arrow` = ±3 dB, `Home` / `0` = reset to `0 dB`).
pub(crate) fn mini_fader_key_input(key: &str, shift: bool) -> Option<SliderInput> {
    let step = if shift { 3.0 } else { 1.0 };
    match key {
        "up" | "right" => Some(SliderInput::Step(step)),
        "down" | "left" => Some(SliderInput::Step(-step)),
        "home" | "0" => Some(SliderInput::Reset),
        _ => None,
    }
}

/// Returns `true` when a channel is an unconfigured placeholder (no source bound and not routed
/// to the currently controlled mix), so Mini Mode can hide clutter like empty `HW Input 2/3`
/// slots by default while offering an on-demand reveal toggle.
pub(crate) fn is_mini_empty_placeholder(ch: &ChannelState, active_col: MixColumnId) -> bool {
    matches!(ch.source, AudioSource::None) && !ch.is_routed_to_mix(active_col)
}

fn mini_focus(control: Stateful<Div>, p: &Palette) -> Stateful<Div> {
    fx_focus(control.role(Role::Button), p)
}

#[allow(clippy::too_many_arguments)]
fn mini_accent_toggle_pill(
    id: impl Into<ElementId>,
    glyph: IconName,
    label: &'static str,
    aria: String,
    active: bool,
    full_width: bool,
    inactive_bg: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    mini_focus(
        div()
            .id(id)
            .when(full_width, |d| d.w_full().px(px(6.0)))
            .when(!full_width, |d| d.flex_none().px(px(8.0)))
            .h(px(MINI_TOP_ROW2_H))
            .flex_none()
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .map(|el| {
                if active {
                    el.bg(alpha(p.accent, 0.16))
                        .border_color(alpha(p.accent, 0.48))
                        .text_color(p.text_primary)
                        .hover(|s| s.bg(alpha(p.accent, 0.24)))
                } else {
                    el.bg(inactive_bg)
                        .border_color(p.border_subtle)
                        .text_color(p.text_secondary)
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                }
            })
            .active(|s| s.bg(p.bg_active))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .aria_label(aria)
            .aria_toggled(active.into())
            .child(icon(
                glyph,
                11.5,
                if active { p.text_accent } else { p.text_muted },
            ))
            .child(label),
        p,
    )
}

fn mini_icon_mute_button(
    id: impl Into<ElementId>,
    aria: String,
    muted: bool,
    size_px: f32,
    icon_px: f32,
    radius_px: f32,
    p: &Palette,
) -> Stateful<Div> {
    mini_focus(
        div()
            .id(id)
            .flex_none()
            .size(px(size_px))
            .rounded(px(radius_px))
            .border_1()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .map(|el| {
                if muted {
                    el.bg(p.muted_surface)
                        .border_color(p.muted_border)
                        .hover(|s| s.bg(alpha(p.danger, 0.24)))
                } else {
                    el.bg(p.bg_elevated)
                        .border_color(p.border_subtle)
                        .hover(|s| s.bg(p.bg_hover))
                }
            })
            .active(|s| s.bg(p.bg_active))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .aria_label(aria)
            .aria_toggled(muted.into())
            .child(icon(
                if muted { VOLUME_MUTED } else { VOLUME },
                icon_px,
                if muted { p.danger } else { p.text_secondary },
            )),
        p,
    )
}

fn mini_db_scale(p: &Palette) -> Div {
    const TICKS: [(&str, f32, bool); 4] = [
        ("+12", 12.0, false),
        ("0", 0.0, true),
        ("-12", -12.0, false),
        ("-48", -48.0, false),
    ];
    let mut inner = div()
        .relative()
        .size_full()
        .text_size(px(8.5))
        .font_family(MONO_FONT_FAMILY)
        .font_features(tabular_nums());
    for (label, db, is_unity) in TICKS {
        let ratio = gain_db_to_ratio(db);
        inner = inner.child(
            div()
                .absolute()
                .right_0()
                .bottom(relative(ratio))
                .mb(px(-5.0))
                .font_weight(if is_unity {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_unity {
                    p.text_primary
                } else {
                    p.text_muted
                })
                .child(label),
        );
    }
    // 7px vertical inset aligns 0 dB with `console_fader`'s 14px cap half-height.
    div()
        .flex_none()
        .w(px(22.0))
        .h_full()
        .py(px(7.0))
        .child(inner)
}

fn mini_vertical_meter_bezel(meter: impl IntoElement, p: &Palette) -> Div {
    div()
        .flex_none()
        .h_full()
        .px(px(3.5))
        .py(px(5.0))
        .rounded(px(4.5))
        .bg(p.bg_canvas)
        .border_1()
        .border_color(p.border_subtle)
        .child(meter)
}

fn mini_horizontal_meter_bezel(width: f32, meter: impl IntoElement, p: &Palette) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .px(px(3.0))
        .py(px(2.5))
        .rounded(px(4.5))
        .bg(p.bg_canvas)
        .border_1()
        .border_color(p.border_subtle)
        .child(meter)
}

fn mini_fader_well(p: &Palette) -> Div {
    div()
        .flex_1()
        .min_h(px(140.0))
        .w_full()
        .px(px(5.0))
        .py(px(10.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.bg_inset)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_row()
        .items_stretch()
        .justify_center()
        .gap(px(5.0))
}

fn mini_strip_shell(muted_border: bool, top_accent: Option<Hsla>, p: &Palette) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .p(px(7.0))
        .rounded(px(RADIUS_CONTROL + 2.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(if muted_border {
            p.muted_border
        } else {
            p.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when_some(top_accent, |d, accent| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.0))
                    .bg(accent),
            )
        })
}

struct MiniOutputStripMeta {
    col: MixColumnId,
    title: String,
    icon_name: IconName,
    tag: String,
    gain: f32,
    muted: bool,
    meter_key: MeterKey,
    meter_source: MeterSource,
}

impl MixerView {
    pub(crate) fn render_mini_mode(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let pro = self.is_pro();
        let vm = self.state.master.voicemeeter_mode;
        let running = self.engine_status.running;
        let visible_mixes = self.state.ordered_visible_mix_columns();
        let visible_channels: Vec<&ChannelState> =
            self.state.channels.iter().filter(|c| !c.hidden).collect();
        let mic_ch = primary_hardware_mic(&self.state.channels);

        let header = self.render_mini_header(mic_ch, &visible_mixes, running, &p, cx);

        let _ = window;
        if use_mini_vertical_console(&self.state, self.simple_mixer_active()) {
            if let Some(input_ch) = visible_channels.first().copied() {
                return self.render_mini_vertical_console(
                    header,
                    input_ch,
                    &visible_mixes,
                    pro,
                    vm,
                    running,
                    &p,
                    cx,
                );
            }
        }

        self.render_mini_row_console(
            header,
            &visible_channels,
            mic_ch,
            &visible_mixes,
            pro,
            vm,
            &p,
            cx,
        )
    }

    fn render_mini_header(
        &self,
        mic_ch: Option<&ChannelState>,
        visible_mixes: &[MixColumnId],
        running: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mic_muted = mic_ch.is_some_and(|c| c.all_routed_muted(visible_mixes));
        let mic_info = mic_ch.map(|c| (c.id, c.name.clone()));
        let pinned = self.mini_always_on_top();

        let win_btn =
            |id: &'static str, label: &'static str, data: IconName, hover: Hsla, hover_fg: Hsla| {
                mini_focus(
                    div()
                        .id(id)
                        .group(id)
                        .w(px(32.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .aria_label(label)
                        .child(
                            icon(data, 12.5, p.text_secondary)
                                .group_hover(id, move |s| s.text_color(hover_fg)),
                        ),
                    p,
                )
            };

        div()
            .h(px(44.0))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .bg(p.bg_sidebar)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .window_control_area(WindowControlArea::Drag)
                    .child(brand_mark(18.0, p))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("AudTato"),
                    )
                    .child(div().size(px(5.5)).rounded(px(RADIUS_PILL)).bg(if running {
                        p.success
                    } else {
                        p.text_muted
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(4.0))
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .when_some(mic_info, |d, (id, name)| {
                let aria = if mic_muted {
                    format!("Unmute {name}")
                } else {
                    format!("Mute {name}")
                };
                d.child(
                    mini_focus(
                        div()
                            .id("mini-mic-mute")
                            .mr(px(4.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .rounded(px(RADIUS_PILL))
                            .border_1()
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .map(|el| {
                                if mic_muted {
                                    el.bg(p.muted_surface)
                                        .border_color(p.muted_border)
                                        .text_color(p.text_primary)
                                        .hover(|s| s.bg(alpha(p.danger, 0.24)))
                                } else {
                                    el.bg(p.bg_surface)
                                        .border_color(p.border_subtle)
                                        .text_color(p.text_primary)
                                        .hover(|s| s.bg(p.bg_hover))
                                }
                            })
                            .active(|s| s.bg(p.bg_active))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .aria_label(aria)
                            .aria_toggled(mic_muted.into())
                            .child(icon(
                                MICROPHONE,
                                12.5,
                                if mic_muted { p.danger } else { p.accent },
                            ))
                            .child(if mic_muted { "Muted" } else { "Mic" }),
                        p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.toggle_channel_mute_all(id, cx);
                    })),
                )
            })
            .when(!cfg!(target_family = "wasm"), |bar| {
                bar.child(
                    mini_focus(
                        div()
                            .id("mini-pin")
                            .mr(px(4.0))
                            .size(px(26.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_CONTROL))
                            .border_1()
                            .cursor_pointer()
                            .map(|el| {
                                if pinned {
                                    el.bg(alpha(p.accent, 0.16))
                                        .border_color(alpha(p.accent, 0.48))
                                        .hover(|s| s.bg(alpha(p.accent, 0.24)))
                                } else {
                                    el.bg(p.bg_surface)
                                        .border_color(p.border_subtle)
                                        .hover(|s| s.bg(p.bg_hover))
                                }
                            })
                            .active(|s| s.bg(p.bg_active))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .aria_label("Pin Mini Mode on top")
                            .aria_toggled(pinned.into())
                            .child(icon(
                                if pinned { PIN } else { PIN_OFF },
                                13.0,
                                if pinned {
                                    p.text_accent
                                } else {
                                    p.text_secondary
                                },
                            )),
                        p,
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.toggle_mini_always_on_top(window, cx);
                    })),
                )
            })
            .child(
                mini_focus(
                    div()
                        .id("mini-expand")
                        .mr(px(if cfg!(target_family = "wasm") {
                            8.0
                        } else {
                            4.0
                        }))
                        .size(px(26.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_subtle)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .active(|s| s.bg(p.bg_active))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .aria_label("Expand to full mixer")
                        .child(icon(MINI_WINDOW, 13.0, p.text_secondary)),
                    p,
                )
                .on_click(cx.listener(|view, _, window, cx| view.toggle_mini_mode(window, cx))),
            )
            // In the web demo the browser is the window.
            .when(!cfg!(target_family = "wasm"), |bar| {
                bar.child(
                    win_btn(
                        "mini-win-min",
                        "Minimize window",
                        WIN_MIN,
                        p.bg_hover,
                        p.text_primary,
                    )
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
                )
                .child(
                    win_btn(
                        "mini-win-close",
                        "Close window",
                        WIN_CLOSE,
                        p.danger,
                        ink_on(p.danger),
                    )
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
                )
            })
    }

    // -----------------------------------------------------------------------
    // Mode A: Compact 3-Strip Vertical Studio Mini-Console
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_mini_vertical_console(
        &self,
        header: Div,
        input_ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        pro: bool,
        vm: bool,
        running: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let input_strip =
            self.render_mini_vertical_input_strip(input_ch, visible_mixes, pro, p, cx);
        let divider = div().flex_none().w(px(1.0)).my(px(4.0)).bg(p.border_subtle);

        let mut chassis = div()
            .flex_1()
            .min_h(px(0.0))
            .mx(px(10.0))
            .my(px(8.0))
            .p(px(8.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_sidebar)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(6.0))
            .child(input_strip)
            .child(divider);

        for &col in visible_mixes {
            if let Some(meta) = self.mini_output_strip_meta(col, vm, p) {
                chassis = chassis
                    .child(self.render_mini_vertical_output_strip(meta, input_ch, pro, p, cx));
            }
        }

        let cleanup_on = is_mini_cleanup_active(input_ch);
        let show_gate = show_mini_gate_badge(input_ch, running);
        let left_status = if cleanup_on {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().size(px(5.5)).rounded(px(RADIUS_PILL)).bg(p.accent))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("Cleanup on"),
                )
                .when(show_gate, |d| {
                    d.child(self.meter_cache.live_gate_badge(input_ch.id, cx))
                })
        } else {
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child("Mic direct")
        };

        let utility_bar = div()
            .h(px(34.0))
            .flex_none()
            .w_full()
            .px(px(12.0))
            .bg(p.bg_sidebar)
            .border_t_1()
            .border_color(p.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left_status)
            .child(self.render_mini_rec_pill(p, cx));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg_canvas)
            .child(header)
            .child(chassis)
            .child(utility_bar)
    }

    fn render_mini_vertical_input_strip(
        &self,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let routed = ch.has_any_routed_mix(visible_mixes);
        let muted = ch.all_routed_muted(visible_mixes);
        let gain = ch.master_fader_gain_db(visible_mixes);
        let cleanup_on = is_mini_cleanup_active(ch);
        let fx_on = fx_active(ch);

        let row1 = div()
            .w_full()
            .h(px(MINI_TOP_ROW1_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(kind_badge(ch.kind, 20.0, p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if routed && muted {
                        p.text_muted
                    } else {
                        p.text_primary
                    })
                    .child(ch.name.clone()),
            )
            .child(self.render_mini_fx_icon_button("mini-v-in-fx", id, &ch.name, fx_on, p, cx));

        let clean_btn = mini_accent_toggle_pill(
            "mini-v-in-clean",
            SHIELD_CHECK,
            if cleanup_on { "Clean on" } else { "Clean" },
            format!("Toggle noise cleanup for {}", ch.name),
            cleanup_on,
            true,
            p.bg_inset,
            p,
        )
        .on_click(cx.listener(move |view, _, _, cx| view.toggle_mini_mic_cleanup(id, cx)));

        let top_zone = div()
            .w_full()
            .h(px(MINI_TOP_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(MINI_TOP_GAP))
            .child(row1)
            .child(clean_btn);

        let meter = self.meter_cache.live_meter(
            MeterKey::ChannelVertical(id),
            MeterSource::Channel(id),
            true,
            cx,
        );
        let well = if routed {
            let fader = self.mini_console_fader(
                "mini-v-in-fdr",
                &ch.name,
                gain,
                muted,
                true,
                p,
                cx,
                move |v, input, cx| v.channel_master_slider_input(id, input, cx),
            );
            mini_fader_well(p)
                .child(mini_db_scale(p))
                .child(div().h_full().child(fader))
                .child(mini_vertical_meter_bezel(meter, p))
        } else {
            mini_fader_well(p)
                .justify_between()
                .px(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("No send"),
                )
                .child(mini_vertical_meter_bezel(meter, p))
        };

        let readout = if routed {
            self.mini_gain_readout(
                "mini-v-in-val",
                &ch.name,
                gain,
                muted,
                pro,
                None,
                MINI_READOUT_H,
                p,
                cx,
                move |v, cx| v.channel_master_slider_input(id, SliderInput::Reset, cx),
            )
            .into_any_element()
        } else {
            div()
                .w_full()
                .h(px(MINI_READOUT_H))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child("—")
                .into_any_element()
        };

        let mute_btn = if routed {
            self.render_mini_strip_mute_button(
                "mini-v-in-mute",
                &ch.name,
                muted,
                p,
                cx,
                move |v, cx| v.toggle_channel_mute_all(id, cx),
            )
            .into_any_element()
        } else {
            div()
                .w_full()
                .h(px(MINI_MUTE_H))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .text_size(px(TEXT_CAPTION))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child("Unrouted")
                .into_any_element()
        };

        let bottom_zone = div()
            .w_full()
            .h(px(MINI_BOTTOM_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(MINI_BOTTOM_GAP))
            .child(readout)
            .child(mute_btn);

        mini_strip_shell(routed && muted, Some(p.accent), p)
            .child(top_zone)
            .child(well)
            .child(bottom_zone)
    }

    fn render_mini_vertical_output_strip(
        &self,
        meta: MiniOutputStripMeta,
        input_ch: &ChannelState,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let col = meta.col;
        let mic_id = input_ch.id;
        let routed = input_ch.is_routed_to_mix(col);

        let row1 = div()
            .w_full()
            .h(px(MINI_TOP_ROW1_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex_none()
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .bg(p.bg_elevated)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(icon(
                        meta.icon_name,
                        11.5,
                        if meta.muted {
                            p.text_muted
                        } else {
                            p.text_primary
                        },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if meta.muted {
                        p.text_muted
                    } else {
                        p.text_primary
                    })
                    .child(meta.title.clone()),
            );

        let send_btn = mini_accent_toggle_pill(
            ElementId::Name(format!("mini-v-out-send-{}", meta.tag).into()),
            ROUTING,
            if routed { "Send on" } else { "Send off" },
            format!("Send {} to {}", input_ch.name, meta.title),
            routed,
            true,
            p.bg_inset,
            p,
        )
        .on_click(cx.listener(move |view, _, _, cx| {
            view.toggle_channel_mix_route(mic_id, col, cx);
        }));

        let top_zone = div()
            .w_full()
            .h(px(MINI_TOP_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(MINI_TOP_GAP))
            .child(row1)
            .child(send_btn);

        let meter = self
            .meter_cache
            .live_meter(meta.meter_key, meta.meter_source, true, cx);
        let fader = self.mini_console_fader(
            ElementId::Name(format!("mini-v-out-fdr-{}", meta.tag).into()),
            &meta.title,
            meta.gain,
            meta.muted,
            true,
            p,
            cx,
            move |v, input, cx| v.mix_header_slider_input(col, input, cx),
        );
        let well = mini_fader_well(p)
            .child(mini_db_scale(p))
            .child(div().h_full().child(fader))
            .child(mini_vertical_meter_bezel(meter, p));

        let readout = self.mini_gain_readout(
            ElementId::Name(format!("mini-v-out-val-{}", meta.tag).into()),
            &meta.title,
            meta.gain,
            meta.muted,
            pro,
            None,
            MINI_READOUT_H,
            p,
            cx,
            move |v, cx| v.mix_header_slider_input(col, SliderInput::Reset, cx),
        );
        let mute_btn = self.render_mini_strip_mute_button(
            ElementId::Name(format!("mini-v-out-mute-{}", meta.tag).into()),
            &meta.title,
            meta.muted,
            p,
            cx,
            move |v, cx| v.toggle_mix_header_mute(col, cx),
        );

        let bottom_zone = div()
            .w_full()
            .h(px(MINI_BOTTOM_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(MINI_BOTTOM_GAP))
            .child(readout)
            .child(mute_btn);

        mini_strip_shell(meta.muted, None, p)
            .child(top_zone)
            .child(well)
            .child(bottom_zone)
    }

    fn mini_output_strip_meta(
        &self,
        col: MixColumnId,
        vm: bool,
        p: &Palette,
    ) -> Option<MiniOutputStripMeta> {
        let (full_name, icon_name, _accent, tag) = self.mix_column_meta(col, p);
        let title = if vm {
            self.compact_bus_chip_label(col)
        } else {
            full_name
        };
        let (gain, muted, meter_key, meter_source) = match col {
            MixColumnId::Monitor => (
                self.state.master.monitor.gain_db,
                self.state.master.monitor.muted,
                MeterKey::RackBus(OutputBus::Monitor),
                MeterSource::MonitorMaster,
            ),
            MixColumnId::Stream => (
                self.state.master.stream.gain_db,
                self.state.master.stream.muted,
                MeterKey::RackBus(OutputBus::Stream),
                MeterSource::StreamMaster,
            ),
            MixColumnId::Custom { id } => {
                let mix = self.state.custom_mixes.iter().find(|m| m.id == id)?;
                (
                    mix.gain_db,
                    mix.muted,
                    MeterKey::RackCustomMix(id),
                    MeterSource::CustomMix(id),
                )
            }
        };
        Some(MiniOutputStripMeta {
            col,
            title,
            icon_name,
            tag,
            gain,
            muted,
            meter_key,
            meter_source,
        })
    }

    // -----------------------------------------------------------------------
    // Mode B: Sleek Multi-Channel Hardware Rows
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_mini_row_console(
        &self,
        header: Div,
        visible_channels: &[&ChannelState],
        mic_ch: Option<&ChannelState>,
        visible_mixes: &[MixColumnId],
        pro: bool,
        vm: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let active_col = match active_target {
            AuditionTarget::Stream if visible_mixes.contains(&MixColumnId::Stream) => {
                MixColumnId::Stream
            }
            AuditionTarget::Custom { id }
                if visible_mixes.contains(&MixColumnId::Custom { id }) =>
            {
                MixColumnId::Custom { id }
            }
            _ => visible_mixes
                .first()
                .copied()
                .unwrap_or(MixColumnId::Monitor),
        };

        let mut mix_tabs = div()
            .id("mini-audition-tabs")
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(alpha(p.bg_inset, 0.90))
            .border_1()
            .border_color(p.border_subtle)
            .overflow_x_scroll();

        for &col in visible_mixes {
            let label = if vm {
                self.compact_bus_chip_label(col)
            } else {
                match col {
                    MixColumnId::Monitor => self.state.master.monitor_display_name().to_owned(),
                    MixColumnId::Stream => self.state.master.stream_display_name().to_owned(),
                    MixColumnId::Custom { id } => self
                        .state
                        .custom_mixes
                        .iter()
                        .find(|m| m.id == id)
                        .map_or_else(|| "Mix".to_owned(), |m| m.name.clone()),
                }
            };
            let active = active_col == col;
            let (_, _, _, tag) = self.mix_column_meta(col, p);
            mix_tabs = mix_tabs.child(
                mini_focus(
                    div()
                        .id(ElementId::Name(format!("mini-aud-{tag}").into()))
                        .flex_none()
                        .h(px(24.0))
                        .px(px(if vm { 6.5 } else { 8.5 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_CONTROL - 2.0))
                        .border_1()
                        .map(|el| {
                            if active {
                                el.bg(alpha(p.accent, 0.16))
                                    .border_color(alpha(p.accent, 0.48))
                                    .text_color(p.text_primary)
                            } else {
                                el.border_color(gpui::transparent_black())
                                    .text_color(p.text_muted)
                                    .hover(|s| s.bg(p.bg_hover).text_color(p.text_secondary))
                            }
                        })
                        .text_size(px(if vm { 10.5 } else { 11.0 }))
                        .when(vm, |d| {
                            d.font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                        })
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .aria_label(format!("Select {label} mix"))
                        .aria_selected(active)
                        .child(label),
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.audition_mix_column(col, cx);
                })),
            );
        }

        let subbar = div()
            .flex_none()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .bg(p.bg_sidebar)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(mix_tabs)
            .when_some(mic_ch, |bar, mic| {
                let id = mic.id;
                let cleanup_on = is_mini_cleanup_active(mic);
                bar.child(
                    mini_accent_toggle_pill(
                        "mini-sub-clean",
                        SHIELD_CHECK,
                        "Clean",
                        format!("Toggle noise cleanup for {}", mic.name),
                        cleanup_on,
                        false,
                        p.bg_surface,
                        p,
                    )
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_mini_mic_cleanup(id, cx)),
                    ),
                )
            })
            .child(self.render_mini_rec_pill(p, cx));

        let (master_name, master_gain, master_muted, master_icon, master_meter_src) =
            match active_col {
                MixColumnId::Monitor => (
                    self.state.master.monitor_display_name().to_owned(),
                    self.state.master.monitor.gain_db,
                    self.state.master.monitor.muted,
                    HEADPHONES,
                    MeterSource::MonitorMaster,
                ),
                MixColumnId::Stream => (
                    self.state.master.stream_display_name().to_owned(),
                    self.state.master.stream.gain_db,
                    self.state.master.stream.muted,
                    BROADCAST,
                    MeterSource::StreamMaster,
                ),
                MixColumnId::Custom { id } => {
                    if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                        (
                            mix.name.clone(),
                            mix.gain_db,
                            mix.muted,
                            SLIDERS,
                            MeterSource::CustomMix(id),
                        )
                    } else {
                        (
                            "Mix".to_owned(),
                            0.0,
                            false,
                            SLIDERS,
                            MeterSource::MonitorMaster,
                        )
                    }
                }
            };

        let (empty_placeholders, active_channels): (Vec<&ChannelState>, Vec<&ChannelState>) =
            visible_channels
                .iter()
                .copied()
                .partition(|c| is_mini_empty_placeholder(c, active_col));
        let empty_count = empty_placeholders.len();

        let mut list = div()
            .id("mini-channel-list")
            .flex_1()
            .min_h(px(0.0))
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .overflow_y_scroll();

        for ch in &active_channels {
            list = list.child(self.render_mini_row(ch, active_col, &master_name, pro, p, cx));
        }

        if self.mini_show_empty {
            for ch in &empty_placeholders {
                list = list.child(self.render_mini_row(ch, active_col, &master_name, pro, p, cx));
            }
        }

        if active_channels.is_empty() && !self.mini_show_empty {
            list = list.child(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child(format!("No channels routed to {master_name}")),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Show unassigned strips below to route audio here."),
                    ),
            );
        }

        if empty_count > 0 {
            let showing = self.mini_show_empty;
            let toggle_label = if showing {
                format!("Hide empty ({empty_count})")
            } else {
                format!("Show empty ({empty_count})")
            };
            list = list.child(
                div()
                    .w_full()
                    .pt(px(4.0))
                    .pb(px(2.0))
                    .flex()
                    .justify_center()
                    .child(
                        mini_focus(
                            div()
                                .id("mini-toggle-empty")
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .active(|s| s.bg(p.bg_active))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .aria_label(toggle_label.clone())
                                .aria_toggled(showing.into())
                                .child(icon(
                                    if showing { EYE_OFF } else { EYE },
                                    11.5,
                                    p.text_muted,
                                ))
                                .child(toggle_label),
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.toggle_mini_show_empty(cx);
                        })),
                    ),
            );
        }

        let master_meter =
            self.meter_cache
                .live_meter(MeterKey::MiniMaster, master_meter_src, false, cx);

        let footer = div()
            .flex_none()
            .px(px(12.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .bg(p.bg_sidebar)
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(
                                master_icon,
                                13.5,
                                if master_muted { p.text_muted } else { p.accent },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if master_muted {
                                        p.text_muted
                                    } else {
                                        p.text_primary
                                    })
                                    .child(format!("{master_name} Master")),
                            ),
                    )
                    .child(mini_horizontal_meter_bezel(96.0, master_meter, p)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(0.0)).child(self.mini_console_fader(
                        "mini-master-fdr",
                        &format!("{master_name} Master"),
                        master_gain,
                        master_muted,
                        false,
                        p,
                        cx,
                        move |view, input, cx| view.mix_header_slider_input(active_col, input, cx),
                    )))
                    .child(self.mini_gain_readout(
                        "mini-master-val",
                        &format!("{master_name} Master"),
                        master_gain,
                        master_muted,
                        pro,
                        Some(56.0),
                        26.0,
                        p,
                        cx,
                        move |view, cx| {
                            view.mix_header_slider_input(active_col, SliderInput::Reset, cx)
                        },
                    ))
                    .child(
                        mini_icon_mute_button(
                            "mini-master-mute",
                            if master_muted {
                                format!("Unmute {master_name} Master")
                            } else {
                                format!("Mute {master_name} Master")
                            },
                            master_muted,
                            26.0,
                            13.5,
                            RADIUS_CONTROL,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_mix_header_mute(active_col, cx);
                        })),
                    ),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg_canvas)
            .child(header)
            .child(subbar)
            .child(list)
            .child(footer)
    }

    fn render_mini_row(
        &self,
        ch: &ChannelState,
        col: MixColumnId,
        mix_name: &str,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let routed = ch.is_routed_to_mix(col);
        let gain = ch.mix_gain_db(col);
        let muted = ch.is_muted_in_mix(col);
        let is_hw_mic = is_hardware_input_channel(ch);
        let fx_on = fx_active(ch);
        let meter = self.meter_cache.live_meter(
            MeterKey::ChannelMini(id),
            MeterSource::Channel(id),
            false,
            cx,
        );

        // Compact single-line card for unrouted strips so active faders stay in view.
        if !routed {
            return div()
                .id(ElementId::Name(format!("mini-row-{}", id.0).into()))
                .w_full()
                .h(px(40.0))
                .px(px(9.0))
                .rounded(px(RADIUS_CONTROL + 2.0))
                .bg(alpha(p.bg_surface, 0.72))
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(channel_avatar(ch, 22.0, p))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(ch.name.clone()),
                )
                .when(is_hw_mic, |d| {
                    d.child(self.render_mini_fx_icon_button(
                        ElementId::Name(format!("mini-fx-{}", id.0).into()),
                        id,
                        &ch.name,
                        fx_on,
                        p,
                        cx,
                    ))
                })
                .child(
                    div()
                        .opacity(0.65)
                        .child(mini_horizontal_meter_bezel(44.0, meter, p)),
                )
                .child(
                    mini_focus(
                        div()
                            .id(ElementId::Name(format!("mini-route-{}", id.0).into()))
                            .flex_none()
                            .h(px(24.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .rounded(px(RADIUS_CONTROL - 1.0))
                            .bg(p.bg_elevated)
                            .border_1()
                            .border_color(p.border_subtle)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                            .active(|s| s.bg(p.bg_active))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .aria_label(format!("Send {} to {mix_name}", ch.name))
                            .child(icon(PLUS, 10.5, p.text_muted))
                            .child(mix_name.to_owned()),
                        p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_mix_routed(id, col, true, cx)
                    })),
                );
        }

        div()
            .id(ElementId::Name(format!("mini-row-{}", id.0).into()))
            .w_full()
            .p(px(9.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(channel_avatar(ch, 24.0, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if muted { p.text_muted } else { p.text_primary })
                            .child(ch.name.clone()),
                    )
                    .when(is_hw_mic, |d| {
                        d.child(self.render_mini_fx_icon_button(
                            ElementId::Name(format!("mini-fx-{}", id.0).into()),
                            id,
                            &ch.name,
                            fx_on,
                            p,
                            cx,
                        ))
                    })
                    .child(mini_horizontal_meter_bezel(54.0, meter, p))
                    .child(self.mini_gain_readout(
                        ElementId::Name(format!("mini-val-{}", id.0).into()),
                        &ch.name,
                        gain,
                        muted,
                        pro,
                        Some(52.0),
                        24.0,
                        p,
                        cx,
                        move |view, cx| {
                            view.channel_mix_slider_input(id, col, SliderInput::Reset, cx)
                        },
                    ))
                    .child(
                        mini_icon_mute_button(
                            ElementId::Name(format!("mini-mute-{}", id.0).into()),
                            if muted {
                                format!("Unmute {} in {mix_name}", ch.name)
                            } else {
                                format!("Mute {} in {mix_name}", ch.name)
                            },
                            muted,
                            24.0,
                            13.0,
                            RADIUS_CONTROL - 1.0,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mix_mute(id, col, cx)
                        })),
                    ),
            )
            .child(self.mini_console_fader(
                ElementId::Name(format!("mini-fdr-{}", id.0).into()),
                &ch.name,
                gain,
                muted,
                false,
                p,
                cx,
                move |view, input, cx| view.channel_mix_slider_input(id, col, input, cx),
            ))
    }

    // -----------------------------------------------------------------------
    // Shared Studio Mini Controls
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn mini_console_fader(
        &self,
        id: impl Into<ElementId>,
        name: &str,
        gain: f32,
        muted: bool,
        vertical: bool,
        p: &Palette,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Self, SliderInput, &mut Context<Self>) + Copy + 'static,
    ) -> Stateful<Div> {
        let tint = if muted { p.danger } else { p.accent };
        let fader = console_fader(
            id,
            vertical,
            gain_db_to_ratio(gain),
            gain_db_to_ratio(0.0),
            tint,
            tint,
            p,
            cx,
            change,
        );
        fx_focus(fader, p)
            .role(Role::Slider)
            .aria_label(format!("{name} gain"))
            .aria_numeric_value(gain.into())
            .aria_value(format_db(gain))
            .aria_numeric_value_step(1.0)
            .on_key_down(cx.listener(move |v, ev: &KeyDownEvent, _, cx| {
                let mods = &ev.keystroke.modifiers;
                if mods.alt || mods.platform || mods.control {
                    return;
                }
                if let Some(input) = mini_fader_key_input(&ev.keystroke.key, mods.shift) {
                    cx.stop_propagation();
                    change(v, input, cx);
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn mini_gain_readout(
        &self,
        id: impl Into<ElementId>,
        name: &str,
        gain: f32,
        muted: bool,
        pro: bool,
        width: Option<f32>,
        height: f32,
        p: &Palette,
        cx: &mut Context<Self>,
        reset: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = if pro {
            format_db(gain)
        } else {
            format_percent(gain)
        };
        mini_focus(
            div()
                .id(id)
                .when_some(width, |d, w| d.flex_none().w(px(w)))
                .when(width.is_none(), |d| d.w_full())
                .h(px(height))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if muted { p.text_muted } else { p.text_primary })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .active(|s| s.bg(p.bg_active))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .aria_label(format!("{} · Reset {name} gain to 0 dB", format_db(gain)))
                .child(label),
            p,
        )
        .on_click(cx.listener(move |view, _, _, cx| reset(view, cx)))
    }

    fn render_mini_strip_mute_button(
        &self,
        id: impl Into<ElementId>,
        name: &str,
        muted: bool,
        p: &Palette,
        cx: &mut Context<Self>,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        mini_focus(
            div()
                .id(id)
                .w_full()
                .h(px(MINI_MUTE_H))
                .flex_none()
                .px(px(6.0))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.5))
                .text_size(px(TEXT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .cursor_pointer()
                .map(|el| {
                    if muted {
                        el.bg(p.muted_surface)
                            .border_color(p.muted_border)
                            .hover(|s| s.bg(alpha(p.danger, 0.24)))
                    } else {
                        el.bg(p.bg_elevated)
                            .border_color(p.border_default)
                            .hover(|s| s.bg(p.bg_hover))
                    }
                })
                .active(|s| s.bg(p.bg_active))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .aria_label(if muted {
                    format!("Unmute {name}")
                } else {
                    format!("Mute {name}")
                })
                .aria_toggled(muted.into())
                .child(icon(
                    if muted { VOLUME_MUTED } else { VOLUME },
                    12.5,
                    if muted { p.danger } else { p.text_secondary },
                ))
                .child(if muted { "Muted" } else { "Mute" }),
            p,
        )
        .on_click(cx.listener(move |view, _, _, cx| on_toggle(view, cx)))
    }

    fn render_mini_fx_icon_button(
        &self,
        id: impl Into<ElementId>,
        channel_id: ChannelId,
        channel_name: &str,
        fx_on: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        mini_focus(
            div()
                .id(id)
                .flex_none()
                .size(px(24.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .map(|el| {
                    if fx_on {
                        el.bg(alpha(p.accent, 0.16))
                            .border_color(alpha(p.accent, 0.48))
                            .hover(|s| s.bg(alpha(p.accent, 0.24)))
                    } else {
                        el.bg(p.bg_elevated)
                            .border_color(p.border_subtle)
                            .hover(|s| s.bg(p.bg_hover))
                    }
                })
                .active(|s| s.bg(p.bg_active))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .aria_label(format!("Open effects for {channel_name}"))
                .aria_toggled(fx_on.into())
                .child(icon(
                    EQ_BANDS,
                    12.5,
                    if fx_on {
                        p.text_accent
                    } else {
                        p.text_secondary
                    },
                )),
            p,
        )
        .on_click(cx.listener(move |view, _, window, cx| {
            view.open_effects_from_mini(channel_id, window, cx);
        }))
    }

    fn render_mini_rec_pill(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let rec = self.recorder.is_recording;
        mini_focus(
            div()
                .id("mini-rec-btn")
                .flex_none()
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(4.5))
                .rounded(px(RADIUS_PILL))
                .border_1()
                .text_size(px(TEXT_CAPTION))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .map(|d| {
                    if rec {
                        let fg = ink_on(p.danger);
                        d.bg(p.danger)
                            .border_color(p.danger)
                            .text_color(fg)
                            .child(icon(STOP_SQUARE, 10.5, fg))
                            .child(format_duration_ms(self.recorder.elapsed_ms))
                    } else {
                        d.bg(p.bg_surface)
                            .border_color(p.border_subtle)
                            .text_color(p.text_secondary)
                            .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                            .active(|s| s.bg(p.bg_active))
                            .child(icon(RECORD_DOT, 11.0, p.danger))
                            .child("Rec")
                    }
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .aria_label(if rec {
                    "Stop recording"
                } else {
                    "Start recording"
                })
                .aria_toggled(rec.into()),
            p,
        )
        .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, CustomMixState, MixId, MixKind};

    fn make_channel(name: &str, kind: ChannelKind, source: AudioSource) -> ChannelState {
        ChannelState::from_config(
            ChannelConfig {
                name: name.into(),
                kind,
                input_device_id: None,
                color_accent: None,
                source: Some(source),
            },
            0,
        )
    }

    fn app_source(process_name: &str) -> AudioSource {
        AudioSource::Application {
            process_name: process_name.into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        }
    }

    #[test]
    fn use_mini_vertical_console_gates_on_simple_single_input_and_up_to_two_mixes() {
        let mut state = MixerState::empty();
        let mic = make_channel(
            "FIFINE Mic",
            ChannelKind::Aux,
            AudioSource::InputDevice {
                device_id: "fifine-1".into(),
            },
        );
        state.channels.push(mic.clone());

        // 1 mic + 2 mixes in Auto/Simple -> Mode A.
        assert!(use_mini_vertical_console(&state, true));
        // Full mode override -> Mode B.
        assert!(!use_mini_vertical_console(&state, false));

        // 1 mic + 1 mix -> Mode A.
        let mut one_mix = state.clone();
        one_mix.master.hide_stream_mix = true;
        assert!(use_mini_vertical_console(&one_mix, true));

        // 1 mic + 0 mixes -> Mode B.
        let mut zero_mix = one_mix.clone();
        zero_mix.master.hide_monitor_mix = true;
        assert!(!use_mini_vertical_console(&zero_mix, true));

        // 2 visible inputs -> Mode B (hidden extra input still stays Mode A).
        let mut two_inputs = state.clone();
        let mut app = make_channel("Spotify", ChannelKind::Music, app_source("Spotify.exe"));
        app.hidden = true;
        two_inputs.channels.push(app);
        assert!(use_mini_vertical_console(&two_inputs, true));
        two_inputs.channels[1].hidden = false;
        assert!(!use_mini_vertical_console(&two_inputs, true));

        // 3 visible mixes -> Mode B.
        let mut three_mixes = state.clone();
        three_mixes.custom_mixes.push(CustomMixState {
            id: MixId::new_v4(),
            name: "Discord".into(),
            kind: MixKind::Virtual,
            output_device_id: None,
            gain_db: 0.0,
            muted: false,
            color_accent: "#006EE6".into(),
        });
        assert!(!use_mini_vertical_console(&three_mixes, true));

        // Empty channels -> Mode B.
        let mut empty = state;
        empty.channels.clear();
        assert!(!use_mini_vertical_console(&empty, true));
    }

    #[test]
    fn primary_hardware_mic_detects_potato_hw_input_then_mic_kind_and_skips_apps() {
        let app = make_channel("Spotify", ChannelKind::Music, app_source("Spotify.exe"));
        let aux_hw = make_channel(
            "HW Input 1",
            ChannelKind::Aux,
            AudioSource::InputDevice {
                device_id: "fifine-1".into(),
            },
        );
        let mic_kind = make_channel("Mic", ChannelKind::Mic, AudioSource::None);

        // Potato `Aux` channel with an `InputDevice` wins over earlier app channels.
        let found_id = primary_hardware_mic(&[app.clone(), aux_hw.clone()])
            .map(|c| c.id)
            .unwrap();
        assert_eq!(found_id, aux_hw.id);

        // Falls back to `ChannelKind::Mic` when no hardware device source is bound yet.
        let found_mic_id = primary_hardware_mic(&[app.clone(), mic_kind.clone()])
            .map(|c| c.id)
            .unwrap();
        assert_eq!(found_mic_id, mic_kind.id);

        // Prefers visible hardware input over hidden one.
        let mut hidden_mic = mic_kind;
        hidden_mic.hidden = true;
        let found_visible_id = primary_hardware_mic(&[hidden_mic, aux_hw.clone()])
            .map(|c| c.id)
            .unwrap();
        assert_eq!(found_visible_id, aux_hw.id);

        // App-only mixer has no primary hardware mic.
        assert!(primary_hardware_mic(&[app]).is_none());
    }

    #[test]
    fn cleanup_active_and_gate_badge_visibility_respect_bypass_and_engine_state() {
        let mut ch = make_channel("Mic", ChannelKind::Mic, AudioSource::DefaultInput);
        ch.dsp_chain.dsp_bypass = false;
        ch.dsp_chain.noise_suppression.enabled = false;
        ch.dsp_chain.noise_gate.enabled = false;

        // Direct mic: neither cleanup nor gate badge is active.
        assert!(!is_mini_cleanup_active(&ch));
        assert!(!show_mini_gate_badge(&ch, true));

        // Noise suppression alone marks cleanup active without a misleading gate badge.
        ch.dsp_chain.noise_suppression.enabled = true;
        assert!(is_mini_cleanup_active(&ch));
        assert!(!show_mini_gate_badge(&ch, true));

        // Enabling noise gate shows the live gate badge only while the engine is running.
        ch.dsp_chain.noise_gate.enabled = true;
        assert!(is_mini_cleanup_active(&ch));
        assert!(show_mini_gate_badge(&ch, true));
        assert!(!show_mini_gate_badge(&ch, false));

        // Master DSP bypass hides both cleanup active and gate badge.
        ch.dsp_chain.dsp_bypass = true;
        assert!(!is_mini_cleanup_active(&ch));
        assert!(!show_mini_gate_badge(&ch, true));
    }

    #[test]
    fn mini_fader_key_input_maps_arrows_shift_and_reset_keys() {
        assert_eq!(
            mini_fader_key_input("up", false),
            Some(SliderInput::Step(1.0))
        );
        assert_eq!(
            mini_fader_key_input("right", true),
            Some(SliderInput::Step(3.0))
        );
        assert_eq!(
            mini_fader_key_input("down", false),
            Some(SliderInput::Step(-1.0))
        );
        assert_eq!(
            mini_fader_key_input("left", true),
            Some(SliderInput::Step(-3.0))
        );
        assert_eq!(
            mini_fader_key_input("home", false),
            Some(SliderInput::Reset)
        );
        assert_eq!(mini_fader_key_input("0", false), Some(SliderInput::Reset));
        for key in ["enter", "space", "tab", "escape"] {
            assert_eq!(mini_fader_key_input(key, false), None);
        }
    }

    #[test]
    fn mini_empty_placeholder_hides_unconfigured_unrouted_strips_only() {
        let mut empty_hw = make_channel("HW Input 2", ChannelKind::Aux, AudioSource::None);
        empty_hw.route_to_monitor = false;
        assert!(is_mini_empty_placeholder(&empty_hw, MixColumnId::Monitor));

        // Routed virtual channel with AudioSource::None (e.g. VAIO 3) stays visible.
        let mut routed_vaio = empty_hw.clone();
        routed_vaio.route_to_monitor = true;
        assert!(!is_mini_empty_placeholder(
            &routed_vaio,
            MixColumnId::Monitor
        ));

        // Configured hardware mic not routed to A1 still stays visible (compact 1-line row).
        let mut mic = make_channel(
            "Mic 1",
            ChannelKind::Mic,
            AudioSource::InputDevice {
                device_id: "mic-1".into(),
            },
        );
        mic.route_to_monitor = false;
        assert!(!is_mini_empty_placeholder(&mic, MixColumnId::Monitor));
    }
}
