//! Balanced studio console Simple Mixer: one selected input strip and all visible
//! output strips side-by-side with aligned 0 dB fader baselines.

use gpui::{
    div, prelude::*, px, relative, ClickEvent, Context, Div, ElementId, FontWeight, Hsla,
    KeyDownEvent, MouseButton, Role, ScrollHandle, Stateful, Window,
};

use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AudioSource, BananaBus, ChannelId, ChannelState, MixColumnId,
    MixerState, OutputBus, SpatialMode,
};
use crate::ui::components::controls::{button, console_fader, icon_button, SliderInput};
use crate::ui::components::live_meters::{MeterKey, MeterSource, PeakBadgeVariant};
use crate::ui::design::icons::{
    icon, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, EQ_BANDS, EYE, MORE, PLUS, ROUTING, VOLUME,
    VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL, TITLEBAR_HEIGHT_PX};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE,
};
use crate::ui::model::{
    device_display_name, format_db, format_percent, gain_db_to_ratio, source_display_name,
};
use crate::ui::overlays::popovers::{MatrixMixTarget, PopoverKind};
use crate::ui::pages::channel_card::{fx_active, kind_badge};
use crate::ui::pages::effects::{fx_focus, is_hardware_input_channel};
use crate::ui::state::MixerView;

const PAGE_PAD_X: f32 = 16.0;
const CHASSIS_PAD_X: f32 = 12.0;
const CHASSIS_BORDER_X: f32 = 2.0;
const STRIP_GAP: f32 = 10.0;
const GROUP_DIVIDER_W: f32 = 21.0; // 10px left gap + 1px hairline + 10px right gap
const STRIP_MIN_W: f32 = 212.0;
const STRIP_MAX_W: f32 = 260.0;
const MAX_WIDTH: f32 = 1240.0;

const MIN_VERTICAL_HEIGHT: f32 = 520.0;
const MIN_STRIP_HEIGHT: f32 = 470.0;
const MAX_STRIP_HEIGHT: f32 = 566.0; // + 30px eyebrow + 24px chassis = 620px max chassis height

// Fixed zone heights keep the recessed fader well and 0 dB line level across every strip.
const EYEBROW_H: f32 = 24.0;
const EYEBROW_GAP: f32 = 6.0;
const STRIP_HEADER_H: f32 = 28.0;
const STRIP_PICKER_H: f32 = 32.0;
const STRIP_STATUS_H: f32 = 28.0;
const STRIP_TOP_GAP: f32 = 8.0;
const STRIP_TOP_ZONE_H: f32 =
    STRIP_HEADER_H + STRIP_PICKER_H + STRIP_STATUS_H + 2.0 * STRIP_TOP_GAP;
const STRIP_READOUT_H: f32 = 28.0;
const STRIP_ACTION_H: f32 = 32.0;
const STRIP_BOTTOM_GAP: f32 = 8.0;
const STRIP_BOTTOM_ZONE_H: f32 = STRIP_READOUT_H + STRIP_ACTION_H + STRIP_BOTTOM_GAP;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Desk {
    strip_w: f32,
    strip_h: f32,
    console_w: f32,
    vertical: bool,
    scroll_x: bool,
}

fn chassis_overhead_w(output_slots: usize) -> f32 {
    2.0 * CHASSIS_PAD_X
        + CHASSIS_BORDER_X
        + GROUP_DIVIDER_W
        + output_slots.saturating_sub(1) as f32 * STRIP_GAP
}

fn simple_desk_dimensions(
    width: f32,
    height: f32,
    sidebar: f32,
    output_count: usize,
    has_banner: bool,
) -> Desk {
    let w = if width.is_finite() { width } else { 1280.0 };
    let h = if height.is_finite() { height } else { 780.0 };
    let sb = if sidebar.is_finite() {
        sidebar.max(0.0)
    } else {
        56.0
    };
    let available_w = (w - sb - 2.0 * PAGE_PAD_X).clamp(0.0, MAX_WIDTH);
    let vertical = h >= MIN_VERTICAL_HEIGHT;
    let output_slots = output_count.max(1);
    let total_strips = 1 + output_slots;

    // Fit up to 3 outputs cleanly side-by-side; >3 outputs keep studio strip widths and scroll.
    let fit_outputs = output_slots.min(3);
    let fit_strips = 1 + fit_outputs;
    let raw_w = ((available_w - chassis_overhead_w(fit_outputs)) / fit_strips as f32).floor();
    let strip_w = raw_w.clamp(STRIP_MIN_W, STRIP_MAX_W);
    let console_w = total_strips as f32 * strip_w + chassis_overhead_w(output_slots);
    let scroll_x = console_w > available_w + 0.5;

    let banner_h = if has_banner { 44.0 } else { 0.0 };
    let chrome_h = TITLEBAR_HEIGHT_PX + 60.0 + 24.0 + EYEBROW_H + EYEBROW_GAP + 16.0 + banner_h;
    let strip_h = (h - chrome_h)
        .floor()
        .clamp(MIN_STRIP_HEIGHT, MAX_STRIP_HEIGHT);

    Desk {
        strip_w,
        strip_h,
        console_w,
        vertical,
        scroll_x,
    }
}

fn simple_counts_summary(inputs: usize, outputs: usize) -> String {
    let in_word = if inputs == 1 { "input" } else { "inputs" };
    let out_word = if outputs == 1 { "output" } else { "outputs" };
    format!("{inputs} {in_word} · {outputs} {out_word}")
}

fn focused_input(visible: &[&ChannelState], selected: Option<ChannelId>) -> Option<usize> {
    visible
        .iter()
        .position(|ch| Some(ch.id) == selected)
        .or_else(|| visible.iter().position(|ch| is_hardware_input_channel(ch)))
        .or_else(|| (!visible.is_empty()).then_some(0))
}

fn fader_key_input(key: &str, shift: bool) -> Option<SliderInput> {
    let step = if shift { 3.0 } else { 1.0 };
    match key {
        "up" | "right" => Some(SliderInput::Step(step)),
        "down" | "left" => Some(SliderInput::Step(-step)),
        "home" | "0" => Some(SliderInput::Reset),
        _ => None,
    }
}

fn input_gate_badge_visible(ch: &ChannelState) -> bool {
    ch.dsp_chain.noise_gate.enabled && !ch.dsp_chain.dsp_bypass
}

fn input_comp_gr_visible(ch: &ChannelState) -> bool {
    ch.dsp_chain.compressor.enabled && !ch.dsp_chain.dsp_bypass
}

fn input_fx_summary(ch: &ChannelState) -> String {
    let d = &ch.dsp_chain;
    let mut active_labels: Vec<&'static str> = Vec::new();
    let any_builtin_enabled = d.eq.enabled
        || d.eq.high_pass.enabled
        || d.noise_suppression.enabled
        || d.de_esser.enabled
        || d.noise_gate.enabled
        || d.compressor.enabled
        || d.limiter.enabled
        || d.anti_feedback.enabled
        || d.voice_enhancer.enabled
        || d.audio_enhancer.enabled
        || d.auto_gain.enabled
        || d.sidechain_duck.enabled
        || d.spatial.mode != SpatialMode::Off
        || ch.intellipan.enabled;

    if !d.dsp_bypass {
        if d.eq.enabled || d.eq.high_pass.enabled {
            active_labels.push("EQ on");
        }
        if d.noise_suppression.enabled {
            active_labels.push("Denoise");
        }
        if d.de_esser.enabled {
            active_labels.push("De-Esser");
        }
        if d.noise_gate.enabled {
            active_labels.push("Gate");
        }
        if d.compressor.enabled {
            active_labels.push("Comp");
        }
        if d.limiter.enabled {
            active_labels.push("Limiter");
        }
        if d.anti_feedback.enabled {
            active_labels.push("Anti-FB");
        }
        if d.voice_enhancer.enabled {
            active_labels.push("Voice FX");
        }
        if d.audio_enhancer.enabled {
            active_labels.push("Enhance");
        }
        if d.auto_gain.enabled {
            active_labels.push("Auto Gain");
        }
        if d.sidechain_duck.enabled {
            active_labels.push("Ducking");
        }
        if d.spatial.mode != SpatialMode::Off {
            active_labels.push("Spatial");
        }
        if ch.intellipan.enabled {
            active_labels.push("Intellipan");
        }
    }

    let plugin_count = ch.plugins.iter().filter(|p| p.enabled).count();
    let total = active_labels.len() + plugin_count;
    match total {
        0 if d.dsp_bypass && any_builtin_enabled => "Bypassed".to_owned(),
        0 => "Direct".to_owned(),
        1 if plugin_count == 1 => "1 plugin".to_owned(),
        1 => active_labels[0].to_owned(),
        n => format!("{n} FX active"),
    }
}

fn send_mute_aria_label(input_name: &str, mix_name: &str, send_muted: bool) -> String {
    if send_muted {
        format!("Unmute {input_name} in {mix_name}")
    } else {
        format!("Mute {input_name} in {mix_name}")
    }
}

fn source_name(source: &AudioSource, devices: &[AudioDeviceInfo]) -> String {
    if matches!(source, AudioSource::DefaultInput) {
        if let Some(mic) = devices
            .iter()
            .find(|d| d.direction == AudioDirection::Input && d.is_default)
        {
            return format!("{} (default)", mic.name);
        }
    }
    source_display_name(source, devices)
}

struct OutputInfo {
    target: MatrixMixTarget,
    picker: PopoverKind,
    device: String,
    assigned: bool,
    gain: f32,
    muted: bool,
    key: MeterKey,
    source: MeterSource,
}

fn output_info(
    state: &MixerState,
    col: MixColumnId,
    devices: &[AudioDeviceInfo],
    vertical: bool,
) -> Option<OutputInfo> {
    let (target, picker, device, gain, muted, key, source) = match col {
        MixColumnId::Monitor => {
            let bus = &state.master.monitor;
            let key = if vertical {
                MeterKey::RackBus(OutputBus::Monitor)
            } else {
                MeterKey::DockBus(OutputBus::Monitor)
            };
            (
                MatrixMixTarget::Monitor,
                PopoverKind::OutputDevice(BananaBus::A1),
                bus.output_device_id.as_deref(),
                bus.gain_db,
                bus.muted,
                key,
                MeterSource::MonitorMaster,
            )
        }
        MixColumnId::Stream => {
            let bus = &state.master.stream;
            let key = if vertical {
                MeterKey::RackBus(OutputBus::Stream)
            } else {
                MeterKey::DockBus(OutputBus::Stream)
            };
            (
                MatrixMixTarget::Stream,
                PopoverKind::OutputDevice(BananaBus::B1),
                bus.output_device_id.as_deref(),
                bus.gain_db,
                bus.muted,
                key,
                MeterSource::StreamMaster,
            )
        }
        MixColumnId::Custom { id } => {
            let mix = state.custom_mixes.iter().find(|m| m.id == id)?;
            let key = if vertical {
                MeterKey::RackCustomMix(id)
            } else {
                MeterKey::DockCustomMix(id)
            };
            (
                MatrixMixTarget::Custom(id),
                PopoverKind::CustomMixOutputDevice(id),
                mix.output_device_id.as_deref(),
                mix.gain_db,
                mix.muted,
                key,
                MeterSource::CustomMix(id),
            )
        }
    };
    // Only A1 falls back to the Windows default. Unassigned sends still have a mix meter.
    let (device, assigned) = match device.filter(|id| !id.is_empty()) {
        Some(id) => (
            device_display_name(Some(id), devices, "Disconnected device"),
            true,
        ),
        None if col == MixColumnId::Monitor => (
            devices
                .iter()
                .find(|d| d.direction == AudioDirection::Output && d.is_default)
                .map_or_else(
                    || "System default".to_owned(),
                    |d| format!("{} (default)", d.name),
                ),
            true,
        ),
        None => ("Select output device".to_owned(), false),
    };
    Some(OutputInfo {
        target,
        picker,
        device,
        assigned,
        gain,
        muted,
        key,
        source,
    })
}

fn strip_shell(
    width: Option<f32>,
    height: Option<f32>,
    muted_border: bool,
    top_accent: Option<Hsla>,
    p: &Palette,
) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .when_some(width, |d, w| d.flex_none().w(px(w)))
        .when(width.is_none(), |d| d.w_full().min_w(px(0.0)))
        .when_some(height, |d, h| {
            d.h(px(h))
                .min_h(px(MIN_STRIP_HEIGHT))
                .max_h(px(MAX_STRIP_HEIGHT))
        })
        .p(px(12.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
        .border_1()
        .border_color(if muted_border {
            p.muted_border
        } else {
            p.border_subtle
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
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

fn eyebrow_label(text: &'static str, p: &Palette) -> Div {
    div()
        .text_size(px(10.0))
        .font_family(MONO_FONT_FAMILY)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(text)
}

// GPUI moves keyboard focus independently of containing scroll views.
fn reveal_on_focus(
    panel: Div,
    id: ElementId,
    v_scroll: &ScrollHandle,
    h_scroll: Option<&ScrollHandle>,
    window: &mut Window,
    cx: &mut Context<MixerView>,
) -> Stateful<Div> {
    let focus = window
        .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let track = focus.clone();
    let v_scroll = v_scroll.clone();
    let h_scroll = h_scroll.cloned();
    panel
        .on_children_prepainted(move |bounds, window, cx| {
            if !window.last_input_was_keyboard() || !focus.contains_focused(window, cx) {
                return;
            }
            let mut iter = bounds.iter();
            let Some(first) = iter.next() else {
                return;
            };
            let (mut left, mut top, mut right, mut bottom) =
                (first.left(), first.top(), first.right(), first.bottom());
            for b in iter {
                left = left.min(b.left());
                top = top.min(b.top());
                right = right.max(b.right());
                bottom = bottom.max(b.bottom());
            }
            let mut moved = false;
            let v_viewport = v_scroll.bounds();
            let pad_top = top - px(8.0);
            let pad_bottom = bottom + px(8.0);
            if pad_bottom - pad_top <= v_viewport.size.height {
                let delta_y = (v_viewport.top() - pad_top).max(px(0.0))
                    + (v_viewport.bottom() - pad_bottom).min(px(0.0));
                let mut offset = v_scroll.offset();
                let next_y = (offset.y + delta_y).clamp(-v_scroll.max_offset().y, px(0.0));
                if (next_y - offset.y).abs() > px(0.5) {
                    offset.y = next_y;
                    v_scroll.set_offset(offset);
                    moved = true;
                }
            }
            if let Some(hs) = &h_scroll {
                let h_viewport = hs.bounds();
                let pad_left = left - px(8.0);
                let pad_right = right + px(8.0);
                if pad_right - pad_left <= h_viewport.size.width {
                    let delta_x = (h_viewport.left() - pad_left).max(px(0.0))
                        + (h_viewport.right() - pad_right).min(px(0.0));
                    let mut offset = hs.offset();
                    let next_x = (offset.x + delta_x).clamp(-hs.max_offset().x, px(0.0));
                    if (next_x - offset.x).abs() > px(0.5) {
                        offset.x = next_x;
                        hs.set_offset(offset);
                        moved = true;
                    }
                }
            }
            if moved {
                window.on_next_frame(|window, _| window.refresh());
            }
        })
        .id(id)
        .track_focus(&track)
}

fn row() -> Div {
    div()
        .w_full()
        .min_w(px(0.0))
        .flex()
        .items_center()
        .gap(px(6.0))
}

fn strip_title(name: &str, p: &Palette) -> Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .text_size(px(14.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .child(name.to_owned())
}

fn bus_icon_tile(glyph: gpui::assets::IconName, muted: bool, p: &Palette) -> Div {
    div()
        .flex_none()
        .size(px(26.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_subtle)
        .child(icon(
            glyph,
            13.5,
            if muted { p.text_muted } else { p.text_primary },
        ))
}

fn device_picker(
    id: impl Into<ElementId>,
    name: String,
    assigned: bool,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .min_w(px(0.0))
        .flex_none()
        .h(px(STRIP_PICKER_H))
        .px(px(9.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.bg_inset)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(if assigned {
            p.text_primary
        } else {
            p.text_secondary
        })
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .active(|s| s.bg(p.bg_active))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(div().flex_1().min_w(px(0.0)).truncate().child(name))
        .child(icon(CHEVRON_DOWN, 13.0, p.text_muted))
}

fn simple_db_scale(p: &Palette) -> Div {
    const TICKS: [(&str, f32, bool); 6] = [
        ("+12", 12.0, false),
        ("0", 0.0, true),
        ("-12", -12.0, false),
        ("-24", -24.0, false),
        ("-48", -48.0, false),
        ("-∞", -96.0, false),
    ];
    let mut inner = div()
        .relative()
        .size_full()
        .text_size(px(9.5))
        .font_family(MONO_FONT_FAMILY)
        .font_features(tabular_nums());
    for (label, db, is_unity) in TICKS {
        let ratio = gain_db_to_ratio(db);
        inner = inner.child(
            div()
                .absolute()
                .right_0()
                .bottom(relative(ratio))
                .mb(px(-5.5))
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
    // 7px top/bottom inset aligns 0 dB with `console_fader`'s 14px cap half-height.
    div()
        .flex_none()
        .w(px(26.0))
        .h_full()
        .py(px(7.0))
        .child(inner)
}

fn meter_bezel(meter: impl IntoElement, p: &Palette) -> Div {
    div()
        .flex_none()
        .h_full()
        .px(px(5.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .bg(p.bg_canvas)
        .border_1()
        .border_color(p.border_subtle)
        .child(meter)
}

fn recessed_fader_well(p: &Palette) -> Div {
    div()
        .flex_1()
        .min_h(px(180.0))
        .w_full()
        .px(px(10.0))
        .py(px(12.0))
        .rounded(px(RADIUS_CONTROL + 2.0))
        .bg(p.bg_inset)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_row()
        .items_stretch()
        .justify_center()
        .gap(px(14.0))
}

fn strip_action_button(
    id: impl Into<ElementId>,
    active: bool,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(STRIP_ACTION_H))
        .px(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .text_size(px(TEXT_CAPTION))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .cursor_pointer()
        .when(active, |d| {
            d.bg(alpha(tint, 0.16))
                .border_color(alpha(tint, 0.5))
                .hover(move |s| s.bg(alpha(tint, 0.24)))
        })
        .when(!active, |d| {
            d.bg(p.bg_elevated)
                .border_color(p.border_default)
                .hover(|s| s.bg(p.bg_hover))
        })
        .active(|s| s.bg(p.bg_active))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

impl MixerView {
    pub(super) fn mixer_keyboard_active(&self) -> bool {
        self.fx_sheet.is_none()
            && self.apps_modal_channel.is_none()
            && self.help.is_none()
            && self.popover.is_none()
            && self.onboarding.is_none()
            && self.move_in.is_none()
    }

    pub(super) fn mixer_focus(&self, control: Stateful<Div>, p: &Palette) -> Stateful<Div> {
        control
            .role(Role::Button)
            .when(self.mixer_keyboard_active(), |d| fx_focus(d, p))
    }

    fn picker(
        &self,
        control: Stateful<Div>,
        kind: PopoverKind,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.mixer_focus(control, p).on_click(cx.listener(
            move |view, event: &ClickEvent, window, cx| {
                window.focus(&view.focus_handle, cx);
                view.open_popover(kind.clone(), event.position(), cx);
            },
        ))
    }

    pub(super) fn render_simple_mixer_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let visible: Vec<_> = self.state.channels.iter().filter(|ch| !ch.hidden).collect();
        let index = focused_input(&visible, self.selected_channel);
        let selected = index.map(|i| visible[i]);
        let mixes = self.state.ordered_visible_mix_columns();
        let banner = self
            .render_mixer_diagnostic_banner(&p, cx)
            .or_else(|| self.render_quickstart_tip_bar(&p, cx));

        let size = window.viewport_size();
        let desk = simple_desk_dimensions(
            size.width.into(),
            size.height.into(),
            self.sidebar_width(window),
            mixes.len(),
            banner.is_some(),
        );

        let header = row()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child("Simple Mixer"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(simple_counts_summary(visible.len(), mixes.len())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.render_simple_mode_switcher(&p, cx))
                    .child(
                        self.picker(
                            button("simple-add-output", Some(PLUS), "Add Output", &p)
                                .h(px(34.0))
                                .active(|s| s.bg(p.bg_active)),
                            PopoverKind::AddMix,
                            &p,
                            cx,
                        ),
                    ),
            );

        let v_scroll = window
            .use_state(cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let h_scroll = window
            .use_state(cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();

        let body = if desk.vertical {
            let h_scroll_ref = desk.scroll_x.then_some(&h_scroll);
            let input_eyebrow = self.simple_input_eyebrow(&visible, index, &p, cx);
            let input_strip = match index {
                Some(i) => self.simple_input_vertical(&visible, i, &mixes, &desk, &p, cx),
                None => {
                    self.simple_empty_input_strip(Some(desk.strip_w), Some(desk.strip_h), &p, cx)
                }
            };
            let input_col = reveal_on_focus(
                div()
                    .flex_none()
                    .w(px(desk.strip_w))
                    .flex()
                    .flex_col()
                    .gap(px(EYEBROW_GAP))
                    .child(input_eyebrow)
                    .child(input_strip),
                "simple-input".into(),
                &v_scroll,
                h_scroll_ref,
                window,
                cx,
            );

            let mut output_row = div().flex().flex_row().items_stretch().gap(px(STRIP_GAP));
            for col in mixes.iter().copied() {
                if let Some(info) = output_info(&self.state, col, &self.devices, true) {
                    let strip = self.simple_output_vertical(info, selected, &desk, &p, cx);
                    output_row = output_row.child(reveal_on_focus(
                        strip,
                        ElementId::Name(format!("simple-output-{col:?}").into()),
                        &v_scroll,
                        h_scroll_ref,
                        window,
                        cx,
                    ));
                }
            }
            if mixes.is_empty() {
                output_row = output_row.child(reveal_on_focus(
                    self.simple_empty_output_strip(Some(desk.strip_w), Some(desk.strip_h), &p, cx),
                    "simple-output-empty".into(),
                    &v_scroll,
                    h_scroll_ref,
                    window,
                    cx,
                ));
            }

            let outputs_col = div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(EYEBROW_GAP))
                .child(
                    div()
                        .h(px(EYEBROW_H))
                        .px(px(2.0))
                        .flex()
                        .items_center()
                        .child(eyebrow_label("OUTPUTS", &p)),
                )
                .child(output_row);

            let group_divider = div()
                .flex_none()
                .w(px(1.0))
                .pt(px(EYEBROW_H + EYEBROW_GAP + 6.0))
                .pb(px(6.0))
                .child(div().w_full().h_full().bg(p.border_subtle));

            let chassis = div()
                .flex_none()
                .w(px(desk.console_w))
                .px(px(CHASSIS_PAD_X))
                .pt(px(10.0))
                .pb(px(12.0))
                .rounded(px(RADIUS_CARD + 4.0))
                .bg(p.bg_sidebar)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(STRIP_GAP))
                .child(input_col)
                .child(group_divider)
                .child(outputs_col);

            if desk.scroll_x {
                div()
                    .id("simple-mixer-hscroll")
                    .w_full()
                    .overflow_x_scroll()
                    .track_scroll(&h_scroll)
                    .pb(px(4.0))
                    .child(chassis)
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(chassis)
                    .into_any_element()
            }
        } else {
            // Compact horizontal layout on very short viewports (<520px height).
            let mut stack = div()
                .w_full()
                .max_w(px(920.0))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(10.0));
            let input_card = match index {
                Some(i) => self.simple_input_horizontal(&visible, i, &mixes, &p, cx),
                None => self.simple_empty_input_strip(None, None, &p, cx),
            };
            stack = stack.child(reveal_on_focus(
                input_card,
                "simple-input".into(),
                &v_scroll,
                None,
                window,
                cx,
            ));
            for col in mixes.iter().copied() {
                if let Some(info) = output_info(&self.state, col, &self.devices, false) {
                    let output_card = self.simple_output_horizontal(info, selected, &p, cx);
                    stack = stack.child(reveal_on_focus(
                        output_card,
                        ElementId::Name(format!("simple-output-{col:?}").into()),
                        &v_scroll,
                        None,
                        window,
                        cx,
                    ));
                }
            }
            if mixes.is_empty() {
                stack = stack.child(self.simple_empty_output_strip(None, None, &p, cx));
            }
            stack.into_any_element()
        };

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD_X))
            .pt(px(14.0))
            .gap(px(10.0))
            .child(header)
            .child(
                div()
                    .id("simple-mixer-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&v_scroll)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(MAX_WIDTH))
                            .mx_auto()
                            .pb(px(PAGE_PAD_X))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .children(banner)
                            .child(body),
                    ),
            )
    }

    fn simple_input_eyebrow(
        &self,
        visible: &[&ChannelState],
        index: Option<usize>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut bar = div()
            .h(px(EYEBROW_H))
            .px(px(2.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(eyebrow_label("INPUT", p));
        if let Some(i) = index {
            if visible.len() > 1 {
                bar = bar.child(self.simple_input_switcher(visible, i, p, cx));
            }
        }
        bar
    }

    fn simple_input_switcher(
        &self,
        visible: &[&ChannelState],
        index: usize,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let n = visible.len();
        let step = |key, glyph, label: &'static str, next: usize, cx: &mut Context<Self>| {
            let target = visible[next].id;
            self.mixer_focus(
                icon_button(key, glyph, p.text_primary, p)
                    .size(px(24.0))
                    .aria_label(label),
                p,
            )
            .on_click(cx.listener(move |view, _, _, cx| view.select_channel(target, cx)))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .child(step(
                "simple-prev",
                CHEVRON_LEFT,
                "Previous input",
                (index + n - 1) % n,
                cx,
            ))
            .child(
                div()
                    .px(px(3.0))
                    .text_size(px(11.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_secondary)
                    .child(format!("{}/{n}", index + 1)),
            )
            .child(step(
                "simple-next",
                CHEVRON_RIGHT,
                "Next input",
                (index + 1) % n,
                cx,
            ))
    }

    fn simple_empty_input_strip(
        &self,
        width: Option<f32>,
        height: Option<f32>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        strip_shell(width, height, false, Some(p.accent), p)
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child("No visible inputs"),
            )
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_secondary)
                    .child("Add a mic or app to mix."),
            )
            .child(self.picker(
                button("simple-add", Some(PLUS), "Add Channel", p),
                PopoverKind::Add,
                p,
                cx,
            ))
            .when(self.hidden_count() > 0, |d| {
                d.child(
                    self.mixer_focus(button("simple-show", Some(EYE), "Show Hidden", p), p)
                        .on_click(cx.listener(|v, _, _, cx| v.show_all_hidden(cx))),
                )
            })
    }

    fn simple_empty_output_strip(
        &self,
        width: Option<f32>,
        height: Option<f32>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        strip_shell(width, height, false, None, p)
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_secondary)
                    .child("Add an output to route audio."),
            )
            .child(self.picker(
                button("simple-empty-add-output", Some(PLUS), "Add Output", p),
                PopoverKind::AddMix,
                p,
                cx,
            ))
    }

    fn simple_input_status_row(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let show_gate = input_gate_badge_visible(ch);
        let show_comp = input_comp_gr_visible(ch);
        let mut status = div()
            .w_full()
            .min_w(px(0.0))
            .h(px(STRIP_STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                self.meter_cache
                    .live_peak_badge(id, PeakBadgeVariant::VerticalCard, cx),
            );

        if show_gate && show_comp {
            status = status
                .child(self.meter_cache.live_gate_badge(id, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(self.meter_cache.live_gr_bar(id, cx)),
                );
        } else if show_gate {
            status = status
                .justify_between()
                .child(self.meter_cache.live_gate_badge(id, cx));
        } else if show_comp {
            status = status.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(self.meter_cache.live_gr_bar(id, cx)),
            );
        } else {
            let fx_on = fx_active(ch);
            let summary = input_fx_summary(ch);
            status = status.justify_between().child(
                div()
                    .h(px(20.0))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_inset
                    })
                    .text_size(px(10.5))
                    .font_weight(if fx_on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if fx_on { p.text_accent } else { p.text_muted })
                    .child(summary),
            );
        }
        status
    }

    fn simple_input_actions(
        &self,
        ch: &ChannelState,
        routed: bool,
        muted: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let fx_on = fx_active(ch);
        let mut actions = div()
            .w_full()
            .h(px(STRIP_ACTION_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0));
        if routed {
            actions = actions.child(
                self.mixer_focus(
                    strip_action_button("simple-ch-mute", muted, p.danger, p)
                        .when(muted, |d| {
                            d.bg(p.muted_surface).border_color(p.muted_border)
                        })
                        .flex_1()
                        .aria_label(if muted {
                            format!("Unmute {}", ch.name)
                        } else {
                            format!("Mute {}", ch.name)
                        })
                        .child(if muted { "Unmute" } else { "Mute" }),
                    p,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.toggle_channel_mute_all(id, cx))),
            );
        }
        actions
            .child(
                self.mixer_focus(
                    strip_action_button("simple-ch-solo", ch.solo, p.warn, p)
                        .flex_1()
                        .aria_label(if ch.solo {
                            format!("Disable solo for {}", ch.name)
                        } else {
                            format!("Solo {}", ch.name)
                        })
                        .aria_selected(ch.solo)
                        .when(ch.solo, |d| {
                            d.child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(p.warn))
                        })
                        .child("Solo"),
                    p,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.toggle_channel_solo(id, cx))),
            )
            .child(
                self.mixer_focus(
                    strip_action_button("simple-ch-fx", fx_on, p.accent, p)
                        .flex_1()
                        .aria_label("FX and plugins")
                        .child(icon(
                            EQ_BANDS,
                            13.0,
                            if fx_on {
                                p.text_accent
                            } else {
                                p.text_secondary
                            },
                        ))
                        .child("FX"),
                    p,
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    window.focus(&v.focus_handle, cx);
                    v.open_fx(id, cx);
                })),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn simple_input_vertical(
        &self,
        visible: &[&ChannelState],
        index: usize,
        mixes: &[MixColumnId],
        desk: &Desk,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ch = visible[index];
        let id = ch.id;
        let routed = ch.has_any_routed_mix(mixes);
        let muted = ch.all_routed_muted(mixes);
        let gain = ch.master_fader_gain_db(mixes);
        let source = source_name(&ch.source, &self.devices);
        let fx_on = fx_active(ch);

        let header = row()
            .h(px(STRIP_HEADER_H))
            .flex_none()
            .child(kind_badge(ch.kind, 26.0, p))
            .child(strip_title(&ch.name, p))
            .when(fx_on, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(6.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(p.accent),
                )
            })
            .child(
                self.picker(
                    icon_button("simple-ch-menu", MORE, p.text_secondary, p)
                        .size(px(26.0))
                        .aria_label("Input options"),
                    PopoverKind::ChannelMenu(id),
                    p,
                    cx,
                ),
            );

        let picker = self.picker(
            device_picker("simple-ch-source", source.clone(), true, p)
                .aria_label(format!("Input source, {source}")),
            PopoverKind::ChannelSource(id),
            p,
            cx,
        );

        let status = self.simple_input_status_row(ch, p, cx);

        let top_zone = div()
            .w_full()
            .h(px(STRIP_TOP_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(STRIP_TOP_GAP))
            .child(header)
            .child(picker)
            .child(status);

        let meter = self.meter_cache.live_meter(
            MeterKey::ChannelVertical(id),
            MeterSource::Channel(id),
            true,
            cx,
        );
        let well = if routed {
            let fader = self.simple_fader(
                "input",
                &ch.name,
                gain,
                muted,
                true,
                p,
                cx,
                move |v, input, cx| v.channel_master_slider_input(id, input, cx),
            );
            recessed_fader_well(p)
                .child(simple_db_scale(p))
                .child(div().h_full().child(fader))
                .child(meter_bezel(meter, p))
        } else {
            recessed_fader_well(p)
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .px(px(4.0))
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child("Turn on a send to adjust level"),
                )
                .child(meter_bezel(meter, p))
        };

        let readout = if routed {
            self.gain_readout("input", gain, muted, true, p, cx, move |v, cx| {
                v.channel_master_slider_input(id, SliderInput::Reset, cx)
            })
            .into_any_element()
        } else {
            div()
                .w_full()
                .h(px(STRIP_READOUT_H))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .text_size(px(12.0))
                .font_family(MONO_FONT_FAMILY)
                .text_color(p.text_muted)
                .child("—")
                .into_any_element()
        };

        let bottom_zone = div()
            .w_full()
            .h(px(STRIP_BOTTOM_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(STRIP_BOTTOM_GAP))
            .child(readout)
            .child(self.simple_input_actions(ch, routed, muted, p, cx));

        strip_shell(
            Some(desk.strip_w),
            Some(desk.strip_h),
            routed && muted,
            Some(p.accent),
            p,
        )
        .child(top_zone)
        .child(well)
        .child(bottom_zone)
    }

    fn simple_input_horizontal(
        &self,
        visible: &[&ChannelState],
        index: usize,
        mixes: &[MixColumnId],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ch = visible[index];
        let id = ch.id;
        let routed = ch.has_any_routed_mix(mixes);
        let muted = ch.all_routed_muted(mixes);
        let gain = ch.master_fader_gain_db(mixes);
        let source = source_name(&ch.source, &self.devices);
        let fx_on = fx_active(ch);

        let mut header = row()
            .child(eyebrow_label("INPUT", p))
            .child(kind_badge(ch.kind, 24.0, p))
            .child(strip_title(&ch.name, p))
            .when(fx_on, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(6.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(p.accent),
                )
            });
        if visible.len() > 1 {
            header = header.child(self.simple_input_switcher(visible, index, p, cx));
        }
        header = header.child(
            self.picker(
                icon_button("simple-ch-menu", MORE, p.text_secondary, p)
                    .size(px(26.0))
                    .aria_label("Input options"),
                PopoverKind::ChannelMenu(id),
                p,
                cx,
            ),
        );

        let picker = self.picker(
            device_picker("simple-ch-source", source.clone(), true, p)
                .aria_label(format!("Input source, {source}")),
            PopoverKind::ChannelSource(id),
            p,
            cx,
        );
        let meter = self.meter_cache.live_meter(
            MeterKey::ChannelHorizontal(id),
            MeterSource::Channel(id),
            false,
            cx,
        );

        let mut strip = strip_shell(None, None, routed && muted, Some(p.accent), p)
            .child(header)
            .child(picker)
            .child(self.simple_input_status_row(ch, p, cx));
        if routed {
            strip = strip.child(
                row()
                    .child(div().flex_1().min_w(px(0.0)).child(self.simple_fader(
                        "input",
                        &ch.name,
                        gain,
                        muted,
                        false,
                        p,
                        cx,
                        move |v, input, cx| v.channel_master_slider_input(id, input, cx),
                    )))
                    .child(
                        self.gain_readout("input", gain, muted, false, p, cx, move |v, cx| {
                            v.channel_master_slider_input(id, SliderInput::Reset, cx)
                        }),
                    ),
            );
        } else {
            strip = strip.child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_secondary)
                    .child("Turn on a send to adjust level"),
            );
        }
        strip
            .child(meter)
            .child(self.simple_input_actions(ch, routed, muted, p, cx))
    }

    fn simple_output_send_row(
        &self,
        col: MixColumnId,
        mix_name: &str,
        tag: &str,
        input: Option<&ChannelState>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut send = div()
            .w_full()
            .min_w(px(0.0))
            .h(px(STRIP_STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0));
        let Some(ch) = input else {
            return send.child(
                div()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child("No input selected"),
            );
        };
        let id = ch.id;
        let routed = ch.is_routed_to_mix(col);
        let send_muted = ch.is_muted_in_mix(col);
        let route_id = ElementId::Name(format!("simple-out-route-{tag}").into());
        let route_pill = self
            .mixer_focus(
                div()
                    .id(route_id)
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(RADIUS_CONTROL))
                    .border_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(routed, |d| {
                        d.bg(alpha(p.accent, 0.16))
                            .border_color(alpha(p.accent, 0.48))
                            .text_color(p.text_primary)
                            .hover(|s| s.bg(alpha(p.accent, 0.24)))
                    })
                    .when(!routed, |d| {
                        d.bg(p.bg_inset)
                            .border_color(p.border_subtle)
                            .text_color(p.text_secondary)
                            .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                    })
                    .active(|s| s.bg(p.bg_active))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .aria_label(format!("Send {} to {mix_name}", ch.name))
                    .aria_selected(routed)
                    .child(icon(
                        ROUTING,
                        12.5,
                        if routed { p.text_accent } else { p.text_muted },
                    ))
                    .child(if routed { "Send on" } else { "Send off" }),
                p,
            )
            .on_click(cx.listener(move |v, _, _, cx| v.toggle_channel_mix_route(id, col, cx)));

        send = send.child(route_pill);
        if routed {
            let mute_id = ElementId::Name(format!("simple-out-send-mute-{tag}").into());
            let mute_btn = self
                .mixer_focus(
                    div()
                        .id(mute_id)
                        .flex_none()
                        .size(px(26.0))
                        .rounded(px(RADIUS_CONTROL))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(send_muted, |d| {
                            d.bg(p.muted_surface)
                                .border_color(p.muted_border)
                                .hover(|s| s.bg(alpha(p.danger, 0.24)))
                        })
                        .when(!send_muted, |d| {
                            d.bg(p.bg_elevated)
                                .border_color(p.border_subtle)
                                .hover(|s| s.bg(p.bg_hover))
                        })
                        .active(|s| s.bg(p.bg_active))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .aria_label(send_mute_aria_label(&ch.name, mix_name, send_muted))
                        .child(icon(
                            if send_muted { VOLUME_MUTED } else { VOLUME },
                            13.5,
                            if send_muted {
                                p.danger
                            } else {
                                p.text_secondary
                            },
                        )),
                    p,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.toggle_channel_mix_mute(id, col, cx)));
            send = send.child(mute_btn);
        }
        send
    }

    fn simple_output_mute_button(
        &self,
        col: MixColumnId,
        name: &str,
        tag: &str,
        muted: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ElementId::Name(format!("simple-out-mute-{tag}").into());
        self.mixer_focus(
            div()
                .id(id)
                .w_full()
                .h(px(STRIP_ACTION_H))
                .flex_none()
                .px(px(10.0))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(TEXT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .cursor_pointer()
                .when(muted, |d| {
                    d.bg(p.muted_surface)
                        .border_color(p.muted_border)
                        .hover(|s| s.bg(alpha(p.danger, 0.24)))
                })
                .when(!muted, |d| {
                    d.bg(p.bg_elevated)
                        .border_color(p.border_default)
                        .hover(|s| s.bg(p.bg_hover))
                })
                .active(|s| s.bg(p.bg_active))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .aria_label(format!("{} {name}", if muted { "Unmute" } else { "Mute" }))
                .child(icon(
                    if muted { VOLUME_MUTED } else { VOLUME },
                    14.0,
                    if muted { p.danger } else { p.text_secondary },
                ))
                .child(if muted { "Unmute" } else { "Mute" }),
            p,
        )
        .on_click(cx.listener(move |view, _, _, cx| view.toggle_mix_header_mute(col, cx)))
    }

    fn simple_output_header(
        &self,
        info: &OutputInfo,
        name: &str,
        glyph: gpui::assets::IconName,
        tag: &str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let col = info.target.to_column_id();
        let heading = match (col, name) {
            (MixColumnId::Monitor, "A1") => "A1 · Monitor",
            (MixColumnId::Stream, "B1") => "B1 · Stream",
            _ => name,
        };
        let mut header = row()
            .h(px(STRIP_HEADER_H))
            .flex_none()
            .child(bus_icon_tile(glyph, info.muted, p))
            .child(strip_title(heading, p));
        if col == MixColumnId::Stream && self.monitor_and_stream_share_device() {
            header = header.child(
                div()
                    .flex_none()
                    .h(px(20.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(alpha(p.warn, 0.14))
                    .border_1()
                    .border_color(alpha(p.warn, 0.35))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.warn)
                    .child("Echo risk"),
            );
        }
        header.child(
            self.picker(
                icon_button(
                    ElementId::Name(format!("simple-out-menu-{tag}").into()),
                    MORE,
                    p.text_secondary,
                    p,
                )
                .size(px(26.0))
                .aria_label(format!("{name} options")),
                PopoverKind::MixMenu(info.target),
                p,
                cx,
            ),
        )
    }

    fn simple_output_vertical(
        &self,
        info: OutputInfo,
        input: Option<&ChannelState>,
        desk: &Desk,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let col = info.target.to_column_id();
        let (name, glyph, _accent, tag) = self.mix_column_meta(col, p);
        let header = self.simple_output_header(&info, &name, glyph, &tag, p, cx);
        let device_label = format!("{name} output, {}", info.device);
        let picker = self.picker(
            device_picker(
                ElementId::Name(format!("simple-out-dev-{tag}").into()),
                info.device,
                info.assigned,
                p,
            )
            .aria_label(device_label),
            info.picker,
            p,
            cx,
        );
        let send_row = self.simple_output_send_row(col, &name, &tag, input, p, cx);

        let top_zone = div()
            .w_full()
            .h(px(STRIP_TOP_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(STRIP_TOP_GAP))
            .child(header)
            .child(picker)
            .child(send_row);

        let meter = self.meter_cache.live_meter(info.key, info.source, true, cx);
        let fader = self.simple_fader(
            &tag,
            &name,
            info.gain,
            info.muted,
            true,
            p,
            cx,
            move |v, input, cx| v.mix_header_slider_input(col, input, cx),
        );
        let well = recessed_fader_well(p)
            .child(simple_db_scale(p))
            .child(div().h_full().child(fader))
            .child(meter_bezel(meter, p));

        let readout = self.gain_readout(&tag, info.gain, info.muted, true, p, cx, move |v, cx| {
            v.mix_header_slider_input(col, SliderInput::Reset, cx)
        });
        let mute_btn = self.simple_output_mute_button(col, &name, &tag, info.muted, p, cx);
        let bottom_zone = div()
            .w_full()
            .h(px(STRIP_BOTTOM_ZONE_H))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(STRIP_BOTTOM_GAP))
            .child(readout)
            .child(mute_btn);

        strip_shell(Some(desk.strip_w), Some(desk.strip_h), info.muted, None, p)
            .child(top_zone)
            .child(well)
            .child(bottom_zone)
    }

    fn simple_output_horizontal(
        &self,
        info: OutputInfo,
        input: Option<&ChannelState>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let col = info.target.to_column_id();
        let (name, glyph, _accent, tag) = self.mix_column_meta(col, p);
        let header = self.simple_output_header(&info, &name, glyph, &tag, p, cx);
        let device_label = format!("{name} output, {}", info.device);
        let picker = self.picker(
            device_picker(
                ElementId::Name(format!("simple-out-dev-{tag}").into()),
                info.device,
                info.assigned,
                p,
            )
            .aria_label(device_label),
            info.picker,
            p,
            cx,
        );
        let meter = self
            .meter_cache
            .live_meter(info.key, info.source, false, cx);
        let gain_row = row()
            .child(div().flex_1().min_w(px(0.0)).child(self.simple_fader(
                &tag,
                &name,
                info.gain,
                info.muted,
                false,
                p,
                cx,
                move |v, input, cx| v.mix_header_slider_input(col, input, cx),
            )))
            .child(
                self.gain_readout(&tag, info.gain, info.muted, false, p, cx, move |v, cx| {
                    v.mix_header_slider_input(col, SliderInput::Reset, cx)
                }),
            );
        let send_row = self.simple_output_send_row(col, &name, &tag, input, p, cx);
        let mute_btn = self.simple_output_mute_button(col, &name, &tag, info.muted, p, cx);

        strip_shell(None, None, info.muted, None, p)
            .child(header)
            .child(picker)
            .child(send_row)
            .child(gain_row)
            .child(meter)
            .child(mute_btn)
    }

    #[allow(clippy::too_many_arguments)]
    fn simple_fader(
        &self,
        tag: &str,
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
            ElementId::Name(format!("simple-fader-{tag}").into()),
            vertical,
            gain_db_to_ratio(gain),
            gain_db_to_ratio(0.0),
            tint,
            tint,
            p,
            cx,
            change,
        );
        self.mixer_focus(fader, p)
            .role(Role::Slider)
            .aria_label(format!("{name} gain"))
            .aria_numeric_value(gain.into())
            .aria_value(format_db(gain))
            .aria_numeric_value_step(1.0)
            .on_key_down(cx.listener(move |v, ev: &KeyDownEvent, _, cx| {
                let mods = &ev.keystroke.modifiers;
                if !v.mixer_keyboard_active() || mods.alt || mods.platform || mods.control {
                    return;
                }
                if let Some(input) = fader_key_input(&ev.keystroke.key, mods.shift) {
                    cx.stop_propagation();
                    change(v, input, cx);
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn gain_readout(
        &self,
        tag: &str,
        gain: f32,
        muted: bool,
        full_width: bool,
        p: &Palette,
        cx: &mut Context<Self>,
        reset: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = if self.is_pro() {
            format_db(gain)
        } else {
            format_percent(gain)
        };
        let readout = div()
            .id(ElementId::Name(format!("simple-value-{tag}").into()))
            .when(full_width, |d| d.w_full())
            .when(!full_width, |d| d.flex_none().w(px(78.0)))
            .h(px(STRIP_READOUT_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .font_family(MONO_FONT_FAMILY)
            .font_features(tabular_nums())
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if muted { p.text_muted } else { p.text_primary })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .active(|s| s.bg(p.bg_active))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .aria_label(format!("{} · Reset gain to 0 dB", format_db(gain)))
            .child(label);
        self.mixer_focus(readout, p)
            .on_click(cx.listener(move |view, _, _, cx| reset(view, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::PluginSlotState;
    use crate::ui::design::tokens::{SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX};

    #[test]
    fn simple_desk_fits_three_vertical_strips_at_1280_and_820() {
        for sidebar in [SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX] {
            let desk = simple_desk_dimensions(1280.0, 780.0, sidebar, 2, false);
            assert!(desk.vertical);
            assert!(!desk.scroll_x);
            assert!((236.0..=264.0).contains(&desk.strip_w));
            assert!((MIN_STRIP_HEIGHT..=MAX_STRIP_HEIGHT).contains(&desk.strip_h));
            let avail = 1280.0 - sidebar - 2.0 * PAGE_PAD_X;
            assert!(desk.console_w <= avail);

            // With a diagnostic/quickstart banner, console trims cleanly to fit 780px.
            let with_banner = simple_desk_dimensions(1280.0, 780.0, sidebar, 2, true);
            assert!(with_banner.strip_h < desk.strip_h);
            assert!(with_banner.strip_h >= MIN_STRIP_HEIGHT);
        }

        // 820x780 window (collapsed sidebar by default): all 3 strips fit side-by-side cleanly.
        let compact = simple_desk_dimensions(820.0, 780.0, SIDEBAR_COLLAPSED_PX, 2, false);
        assert!(compact.vertical);
        assert!(!compact.scroll_x);
        assert!((212.0..=228.0).contains(&compact.strip_w));
        assert!(compact.console_w <= 820.0 - SIDEBAR_COLLAPSED_PX - 2.0 * PAGE_PAD_X);

        // 820px client width after sidebar also fits cleanly side-by-side.
        let client_820 = simple_desk_dimensions(
            820.0 + SIDEBAR_COLLAPSED_PX,
            780.0,
            SIDEBAR_COLLAPSED_PX,
            2,
            false,
        );
        assert!(client_820.vertical);
        assert!(!client_820.scroll_x);
        assert!((212.0..=260.0).contains(&client_820.strip_w));

        // Very narrow (<680px client width) keeps hardware strip floor and enables horizontal scroll.
        let narrow = simple_desk_dimensions(
            660.0 + SIDEBAR_COLLAPSED_PX,
            780.0,
            SIDEBAR_COLLAPSED_PX,
            2,
            false,
        );
        assert!(narrow.vertical);
        assert!(narrow.scroll_x);
        assert_eq!(narrow.strip_w, STRIP_MIN_W);

        // >3 outputs at 1280px keeps comfortable strip widths and scrolls horizontally.
        let many_outputs = simple_desk_dimensions(1280.0, 780.0, SIDEBAR_COLLAPSED_PX, 4, false);
        assert!(many_outputs.vertical);
        assert!(many_outputs.scroll_x);
        assert!(many_outputs.strip_w >= 236.0);

        // Non-finite viewport values clamp safely.
        let safe = simple_desk_dimensions(f32::NAN, f32::INFINITY, f32::NAN, 2, false);
        assert!(safe.strip_w.is_finite() && safe.strip_h.is_finite());
        assert!(safe.vertical);
    }

    #[test]
    fn short_viewport_falls_back_to_compact_horizontal_mode() {
        let short = simple_desk_dimensions(1280.0, 519.0, SIDEBAR_COLLAPSED_PX, 2, false);
        assert!(!short.vertical);

        let threshold = simple_desk_dimensions(1280.0, 520.0, SIDEBAR_COLLAPSED_PX, 2, false);
        assert!(threshold.vertical);
    }

    #[test]
    fn gate_and_compressor_badges_respect_enable_and_bypass_flags() {
        let state = MixerState::default_studio();
        let mut ch = state.channels[0].clone();
        ch.dsp_chain.dsp_bypass = false;
        ch.dsp_chain.noise_gate.enabled = false;
        ch.dsp_chain.compressor.enabled = false;
        ch.dsp_chain.eq.enabled = false;
        ch.dsp_chain.eq.high_pass.enabled = false;
        ch.dsp_chain.noise_suppression.enabled = false;
        ch.dsp_chain.de_esser.enabled = false;
        ch.dsp_chain.limiter.enabled = false;
        ch.dsp_chain.anti_feedback.enabled = false;
        ch.dsp_chain.voice_enhancer.enabled = false;
        ch.dsp_chain.audio_enhancer.enabled = false;
        ch.dsp_chain.auto_gain.enabled = false;
        ch.dsp_chain.sidechain_duck.enabled = false;
        ch.dsp_chain.spatial.mode = SpatialMode::Off;
        ch.intellipan.enabled = false;
        ch.plugins.clear();

        // Off by default: never show misleading "Closed" gate badge or GR bar.
        assert!(!input_gate_badge_visible(&ch));
        assert!(!input_comp_gr_visible(&ch));
        assert_eq!(input_fx_summary(&ch), "Direct");

        // Gate enabled and active.
        ch.dsp_chain.noise_gate.enabled = true;
        assert!(input_gate_badge_visible(&ch));
        assert!(!input_comp_gr_visible(&ch));

        // Bypassed DSP must hide both gate badge and compressor GR bar.
        ch.dsp_chain.compressor.enabled = true;
        ch.dsp_chain.dsp_bypass = true;
        assert!(!input_gate_badge_visible(&ch));
        assert!(!input_comp_gr_visible(&ch));
        assert_eq!(input_fx_summary(&ch), "Bypassed");

        // Unbypassed compressor shows GR bar; multiple active FX summarize cleanly.
        ch.dsp_chain.dsp_bypass = false;
        assert!(input_gate_badge_visible(&ch));
        assert!(input_comp_gr_visible(&ch));
        assert_eq!(input_fx_summary(&ch), "2 FX active");

        // Single EQ active summarizes as "EQ on"; adding a plugin makes "2 FX active".
        ch.dsp_chain.noise_gate.enabled = false;
        ch.dsp_chain.compressor.enabled = false;
        ch.dsp_chain.eq.enabled = true;
        assert_eq!(input_fx_summary(&ch), "EQ on");
        ch.plugins.push(PluginSlotState {
            slot_id: uuid::Uuid::new_v4(),
            plugin_id: "reaeq".into(),
            name: "ReaEQ".into(),
            format: crate::domain::models::PluginFormat::Vst3,
            path: "C:/plugins/reaeq.vst3".into(),
            enabled: true,
            parameters: Vec::new(),
        });
        assert_eq!(input_fx_summary(&ch), "2 FX active");
    }

    #[test]
    fn visible_selection_wins_then_mic_then_first_input() {
        let state = MixerState::default_studio();
        let mic = state
            .channels
            .iter()
            .find(|ch| is_hardware_input_channel(ch))
            .unwrap();
        let app = &state.channels[0];
        assert_eq!(focused_input(&[app, mic], Some(app.id)), Some(0));
        assert_eq!(focused_input(&[app, mic], Some(ChannelId::new())), Some(1));
        assert_eq!(focused_input(&[app], Some(mic.id)), Some(0));
        assert_eq!(focused_input(&[], Some(mic.id)), None);
    }

    fn device(name: &str, direction: AudioDirection) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: name.into(),
            name: name.into(),
            direction,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48000,
            channels: 2,
        }
    }

    #[test]
    fn only_default_capture_and_primary_output_follow_windows_defaults() {
        let devices = [
            device("Headphones", AudioDirection::Output),
            device("FIFINE", AudioDirection::Input),
        ];
        assert_eq!(
            source_name(&AudioSource::DefaultInput, &devices),
            "FIFINE (default)"
        );
        let mut state = MixerState::empty();
        let monitor = output_info(&state, MixColumnId::Monitor, &devices, true).unwrap();
        assert_eq!(monitor.device, "Headphones (default)");
        assert!(monitor.assigned);
        assert_eq!(monitor.picker, PopoverKind::OutputDevice(BananaBus::A1));
        assert_eq!(monitor.key, MeterKey::RackBus(OutputBus::Monitor));

        let stream_unassigned = output_info(&state, MixColumnId::Stream, &devices, true).unwrap();
        assert_eq!(stream_unassigned.device, "Select output device");
        assert!(!stream_unassigned.assigned);
        assert_eq!(stream_unassigned.key, MeterKey::RackBus(OutputBus::Stream));

        let stream_horiz = output_info(&state, MixColumnId::Stream, &devices, false).unwrap();
        assert_eq!(stream_horiz.key, MeterKey::DockBus(OutputBus::Stream));

        state.master.stream.output_device_id = Some("missing".into());
        let stream = output_info(&state, MixColumnId::Stream, &devices, true).unwrap();
        assert_eq!(stream.picker, PopoverKind::OutputDevice(BananaBus::B1));
        assert_eq!(stream.device, "Disconnected device");
        assert!(stream.assigned);
    }

    #[test]
    fn reordered_custom_outputs_keep_their_meter_gain_and_picker_without_an_input() {
        let mut state = MixerState::voicemeeter_potato_preset(&[]);
        state.channels.clear();
        let mix = state.custom_mixes.last_mut().unwrap();
        mix.gain_db = -7.0;
        mix.muted = true;
        mix.output_device_id = Some("Phones".into());
        let id = mix.id;
        state.mix_order = vec![MixColumnId::Custom { id }];
        let columns = state.ordered_visible_mix_columns();
        assert!(columns.len() > 2);
        let devices = [device("Phones", AudioDirection::Output)];

        let vert_outputs: Vec<_> = columns
            .iter()
            .map(|&col| output_info(&state, col, &devices, true).unwrap())
            .collect();
        for (info, col) in vert_outputs.iter().zip(columns.iter().copied()) {
            assert_eq!(info.target.to_column_id(), col);
        }
        let first = &vert_outputs[0];
        assert_eq!(first.device, "Phones");
        assert!(first.assigned);
        assert_eq!(first.gain, -7.0);
        assert!(first.muted);
        assert_eq!(first.picker, PopoverKind::CustomMixOutputDevice(id));
        assert_eq!(first.key, MeterKey::RackCustomMix(id));
        assert!(matches!(first.source, MeterSource::CustomMix(found) if found == id));

        let horiz_first = output_info(&state, columns[0], &devices, false).unwrap();
        assert_eq!(horiz_first.key, MeterKey::DockCustomMix(id));
    }

    #[test]
    fn focused_gain_keys_leave_button_activation_to_gpui() {
        assert_eq!(fader_key_input("up", false), Some(SliderInput::Step(1.0)));
        assert_eq!(fader_key_input("right", true), Some(SliderInput::Step(3.0)));
        assert_eq!(
            fader_key_input("down", false),
            Some(SliderInput::Step(-1.0))
        );
        assert_eq!(fader_key_input("left", true), Some(SliderInput::Step(-3.0)));
        assert_eq!(fader_key_input("home", false), Some(SliderInput::Reset));
        assert_eq!(fader_key_input("0", false), Some(SliderInput::Reset));
        for key in ["enter", "space", "tab", "escape"] {
            assert_eq!(fader_key_input(key, false), None);
        }
    }

    #[test]
    fn counts_summary_and_send_mute_aria_labels_are_clear() {
        assert_eq!(simple_counts_summary(1, 2), "1 input · 2 outputs");
        assert_eq!(simple_counts_summary(0, 1), "0 inputs · 1 output");
        assert_eq!(simple_counts_summary(3, 0), "3 inputs · 0 outputs");
        assert_eq!(
            send_mute_aria_label("Mic", "My Mix", false),
            "Mute Mic in My Mix"
        );
        assert_eq!(
            send_mute_aria_label("Mic", "My Mix", true),
            "Unmute Mic in My Mix"
        );
    }
}
