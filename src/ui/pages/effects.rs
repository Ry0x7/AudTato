//! Effects & Plugins page: Channel Selector strip, Elgato-style 8-Band Visual Equalizer
//! (live `gpui::canvas` magnitude curve via `crate::dsp::evaluate_eq_response_db`), Voice &
//! Dynamics chain (RNNoise, De-Esser, Gate, Compressor + live GR, Limiter, 2D Intellipan),
//! and Native VST3 / VST2 / CLAP Plugin Rack.

mod cleanup;
mod eq_graph;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    bounds, canvas, div, fill, point, prelude::*, px, relative, size, Bounds, Context, Div,
    ElementId, FontWeight, IntoElement, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point,
    Stateful,
};

use crate::domain::models::{
    AudioEnhancerConfig, AudioEnhancerPreset, AudioSource, ChannelId, ChannelKind, ChannelState,
    DspChainConfig, EqBandKind, EqConfig, EqPreset, InputChannelMode, OrbitPattern,
    PluginDescriptor, PluginFormat, PluginSlotState, SpatialConfig, SpatialMode, SpatialPreset,
    VoiceEnhancerConfig, VoicePreset, DEFAULT_ANTI_FEEDBACK_SHIFT_HZ, EQ_BAND_COUNT,
    MAX_AGC_BOOST_DB, MAX_AGC_CUT_DB, MAX_AGC_FLOOR_DB, MAX_AGC_TARGET_LUFS,
    MAX_ANTI_FEEDBACK_SHIFT_HZ, MAX_COMP_KNEE_DB, MAX_COMP_MAKEUP_DB, MAX_COMP_RATIO,
    MAX_COMP_THRESHOLD_DB, MAX_DUCK_ATTACK_MS, MAX_DUCK_DEPTH_DB, MAX_DUCK_RELEASE_MS,
    MAX_DUCK_THRESHOLD_DB, MAX_EQ_FREQ_HZ, MAX_EQ_GAIN_DB, MAX_EQ_Q, MAX_LIMITER_CEILING_DB,
    MAX_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_CROSSFEED, MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ,
    MAX_SPATIAL_WIDTH, MIN_AGC_FLOOR_DB, MIN_AGC_TARGET_LUFS, MIN_ANTI_FEEDBACK_SHIFT_HZ,
    MIN_COMP_KNEE_DB, MIN_COMP_MAKEUP_DB, MIN_COMP_RATIO, MIN_COMP_THRESHOLD_DB,
    MIN_DUCK_ATTACK_MS, MIN_DUCK_DEPTH_DB, MIN_DUCK_RELEASE_MS, MIN_DUCK_THRESHOLD_DB,
    MIN_EQ_FREQ_HZ, MIN_EQ_GAIN_DB, MIN_EQ_Q, MIN_LIMITER_CEILING_DB, MIN_SPATIAL_AZIMUTH_DEG,
    MIN_SPATIAL_CROSSFEED, MIN_SPATIAL_DEPTH, MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH,
};
use crate::dsp::evaluate_eq_response_db;
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    button, danger_icon_button, drag_badge_view, gated_skeleton_rows, segmented, segmented_compact,
    switch, text_input, toggle_pill, ActivePointerDrag, DragPluginSlot, TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, CHECK, FOLDER, GLOBE, GRIP_VERTICAL, MICROPHONE, PLUG, PLUS, REFRESH, SEARCH, SLIDERS,
    TRASH, WAVE,
};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION,
};
use crate::ui::model::{
    format_db, format_hz, format_ratio, hz_to_ratio, range_to_ratio, ratio_to_hz,
};
use crate::ui::overlays::fx_sheet::{next_hz, next_linear, param_slider_row};
use crate::ui::pages::{page_column, page_scaffold, page_title};
use crate::ui::state::{clamp_scroll_y, MixerView};

const EQ_MIN_DB: f32 = -18.0;
const EQ_MAX_DB: f32 = 18.0;
const EQ_CURVE_POINTS: usize = 96;
const EQ_GRID_HZ: [f32; 8] = [
    50.0, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
];
const EQ_GRID_DB: [f32; 5] = [-12.0, -6.0, 0.0, 6.0, 12.0];
const EQ_DEFAULT_HZ: [f32; EQ_BAND_COUNT] = [
    60.0, 150.0, 350.0, 800.0, 1_800.0, 4_000.0, 8_000.0, 14_000.0,
];

const HPF_MIN_HZ: f32 = 20.0;
const HPF_MAX_HZ: f32 = 500.0;
const DEESSER_MIN_HZ: f32 = 2_000.0;
const DEESSER_MAX_HZ: f32 = 16_000.0;
const DEESSER_MIN_TH_DB: f32 = -60.0;
const DEESSER_MAX_TH_DB: f32 = 0.0;
const DEESSER_MIN_RANGE_DB: f32 = 0.0;
const DEESSER_MAX_RANGE_DB: f32 = 24.0;
const SPATIAL_RADAR_PX: f32 = 216.0;
const SPATIAL_OUTER_RING_FRAC: f32 = 0.41;

/// True when every Audio Enhancer parameter sits at its neutral/inaudible position.
pub(crate) fn is_audio_enhancer_neutral(ae: &AudioEnhancerConfig) -> bool {
    ae.bass_boost <= 0.005
        && ae.clarity <= 0.005
        && ae.footsteps_boost <= 0.005
        && (ae.stereo_width - 1.0).abs() <= 0.01
        && ae.loudness_mode <= 0.005
}

/// True when every Voice Enhancer parameter sits at its neutral/inaudible position.
pub(crate) fn is_voice_enhancer_neutral(ve: &VoiceEnhancerConfig) -> bool {
    ve.plosive_reduction <= 0.005
        && ve.breath_control <= 0.005
        && ve.warmth <= 0.005
        && ve.presence <= 0.005
}

/// Sets Audio Enhancer on/off; enabling from neutral (`Off` or `Custom`) applies `MusicClarity`
/// so the switch is never a silent no-op, and enabling always clears `dsp_bypass`.
pub(crate) fn set_audio_enhancer_enabled(d: &mut DspChainConfig, enable: bool) {
    if enable {
        if is_audio_enhancer_neutral(&d.audio_enhancer) {
            d.audio_enhancer = AudioEnhancerPreset::MusicClarity.to_config();
        } else {
            d.audio_enhancer.enabled = true;
        }
        d.dsp_bypass = false;
    } else {
        d.audio_enhancer.enabled = false;
    }
}

/// Toggles Audio Enhancer on/off; delegates to [`set_audio_enhancer_enabled`].
pub(crate) fn toggle_audio_enhancer_enabled(d: &mut DspChainConfig) {
    set_audio_enhancer_enabled(d, !d.audio_enhancer.enabled);
}

/// Applies an Audio Enhancer preset and clears `dsp_bypass` when turning enhancement on.
pub(crate) fn apply_audio_enhancer_preset(d: &mut DspChainConfig, preset: AudioEnhancerPreset) {
    d.audio_enhancer = preset.to_config();
    if d.audio_enhancer.enabled {
        d.dsp_bypass = false;
    }
}

/// Whether a preset pill should appear highlighted (`Off` stays highlighted whenever disabled).
pub(crate) fn audio_enhancer_preset_pill_active(
    ae: &AudioEnhancerConfig,
    preset: AudioEnhancerPreset,
) -> bool {
    if preset == AudioEnhancerPreset::Off {
        !ae.enabled || ae.preset == AudioEnhancerPreset::Off
    } else {
        ae.enabled && ae.preset == preset
    }
}

/// Sets Voice Enhancer on/off; enabling from neutral all-zero params seeds gentle broadcast
/// defaults so the switch is never a silent no-op, and enabling always clears `dsp_bypass`.
pub(crate) fn set_voice_enhancer_enabled(d: &mut DspChainConfig, enable: bool) {
    if enable {
        if is_voice_enhancer_neutral(&d.voice_enhancer) {
            d.voice_enhancer = VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.45,
                breath_control: 0.30,
                warmth: 0.25,
                presence: 0.30,
            };
        } else {
            d.voice_enhancer.enabled = true;
        }
        d.dsp_bypass = false;
    } else {
        d.voice_enhancer.enabled = false;
    }
}

/// Toggles Voice Enhancer on/off; delegates to [`set_voice_enhancer_enabled`].
pub(crate) fn toggle_voice_enhancer_enabled(d: &mut DspChainConfig) {
    set_voice_enhancer_enabled(d, !d.voice_enhancer.enabled);
}

pub(crate) fn toggle_auto_gain_enabled(d: &mut DspChainConfig) {
    d.auto_gain.enabled = !d.auto_gain.enabled;
    if d.auto_gain.enabled {
        d.dsp_bypass = false;
    }
}

pub(crate) fn toggle_sidechain_duck_enabled(d: &mut DspChainConfig) {
    d.sidechain_duck.enabled = !d.sidechain_duck.enabled;
    if d.sidechain_duck.enabled {
        d.dsp_bypass = false;
    }
}

/// Plain-English display label for each of the 7 spatial / 8D staging presets.
pub(crate) const fn spatial_preset_label(preset: SpatialPreset) -> &'static str {
    match preset {
        SpatialPreset::Off => "Off",
        SpatialPreset::AudiophileCrossfeed => "Audiophile Crossfeed",
        SpatialPreset::ConcertHall3D => "Concert Hall 3D",
        SpatialPreset::WideCinema => "Wide Cinema",
        SpatialPreset::Orbit8DSlow => "8D Slow Orbit",
        SpatialPreset::Orbit8DClub => "8D Club Spin",
        SpatialPreset::BinauralGaming => "Binaural Gaming",
    }
}

pub(crate) fn format_azimuth_deg(deg: f32) -> String {
    if !deg.is_finite() || deg.abs() < 0.5 {
        "0° Front".to_owned()
    } else if deg.abs() >= 179.5 {
        "180° Back".to_owned()
    } else if deg > 0.0 {
        format!("+{deg:.0}° R")
    } else {
        format!("{deg:.0}° L")
    }
}

/// Maps a pointer coordinate inside the 360° Soundstage Radar to `(azimuth_deg, depth)`.
/// `0°` is Front (top), `+90°` is Right, `-90°` is Left, `±180°` is Back (bottom).
pub(crate) fn spatial_radar_point_to_azimuth_depth(
    rel_x: f32,
    rel_y: f32,
    w: f32,
    h: f32,
) -> (f32, f32) {
    if !(w > 2.0 && h > 2.0) || !rel_x.is_finite() || !rel_y.is_finite() {
        return (0.0, 0.30);
    }
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = (w.min(h) * SPATIAL_OUTER_RING_FRAC).max(1.0);
    let dx = rel_x - cx;
    let dy = rel_y - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let mut az = if dist < 1.0 {
        0.0
    } else {
        dx.atan2(-dy).to_degrees().round()
    };
    if az == -0.0 {
        az = 0.0;
    }
    az = az.clamp(MIN_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_AZIMUTH_DEG);
    let depth = ((dist / max_r) * 100.0)
        .round()
        .clamp(MIN_SPATIAL_DEPTH * 100.0, MAX_SPATIAL_DEPTH * 100.0)
        / 100.0;
    (az, depth)
}

/// Maps `(azimuth_deg, depth)` back to normalized `(nx, ny)` radar coordinates in `[0, 1]`.
pub(crate) fn spatial_azimuth_depth_to_radar_norm(azimuth_deg: f32, depth: f32) -> (f32, f32) {
    let rad = if azimuth_deg.is_finite() {
        azimuth_deg.to_radians()
    } else {
        0.0
    };
    let r = if depth.is_finite() {
        depth.clamp(0.0, 1.0) * SPATIAL_OUTER_RING_FRAC
    } else {
        0.0
    };
    (
        (0.5 + r * rad.sin()).clamp(0.05, 0.95),
        (0.5 - r * rad.cos()).clamp(0.05, 0.95),
    )
}

/// Paints a smooth stroked vector circle onto the GPUI canvas.
fn paint_radar_circle(
    cx: f32,
    cy: f32,
    radius: f32,
    stroke_px: f32,
    color: gpui::Hsla,
    window: &mut gpui::Window,
) {
    const SEGMENTS: usize = 64;
    let mut pb = PathBuilder::stroke(px(stroke_px));
    for i in 0..=SEGMENTS {
        let a = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + radius * a.cos()), px(cy + radius * a.sin()));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Paints a smooth filled vector circle onto the GPUI canvas.
fn paint_radar_disc(cx: f32, cy: f32, radius: f32, color: gpui::Hsla, window: &mut gpui::Window) {
    const SEGMENTS: usize = 36;
    let mut pb = PathBuilder::fill();
    for i in 0..SEGMENTS {
        let a = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + radius * a.cos()), px(cy + radius * a.sin()));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Quick 8-band EQ presets shown directly above the curve graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickEqPreset {
    Flat,
    VoicePresence,
    PodcastWarm,
    BroadcastCrisp,
    DeMud,
    FpsFootsteps,
}

impl QuickEqPreset {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Flat, "Flat"),
        (Self::VoicePresence, "Voice Presence"),
        (Self::PodcastWarm, "Podcast Warm"),
        (Self::BroadcastCrisp, "Broadcast Crisp"),
        (Self::DeMud, "De-Mud"),
        (Self::FpsFootsteps, "FPS Footsteps"),
    ];

    pub(crate) fn to_eq_config(self) -> EqConfig {
        match self {
            Self::Flat => EqPreset::Flat.to_eq_config(),
            Self::VoicePresence => EqPreset::VoiceClarity.to_eq_config(),
            Self::PodcastWarm => EqPreset::Podcast.to_eq_config(),
            Self::BroadcastCrisp => EqPreset::BroadcastWarmth.to_eq_config(),
            Self::FpsFootsteps => EqPreset::FpsFootsteps.to_eq_config(),
            Self::DeMud => {
                let mut eq = EqConfig {
                    enabled: true,
                    ..EqConfig::default()
                };
                eq.high_pass.enabled = true;
                eq.high_pass.freq_hz = 85.0;
                let gains = [-1.5, -2.5, -4.0, -1.5, 0.5, 1.5, 0.5, 0.0];
                for (band, gain) in eq.bands.iter_mut().zip(gains) {
                    band.gain_db = gain;
                }
                eq
            }
        }
    }
}

/// Seven 1-click Voice Chain presets mapped onto domain `VoicePreset`.
const EFFECTS_VOICE_PRESETS: [(VoicePreset, &str); 7] = [
    (VoicePreset::Natural, "Clean"),
    (VoicePreset::StudioAutoLevel, "Auto-Level"),
    (VoicePreset::PodcastWarm, "Podcast"),
    (VoicePreset::Broadcast, "Broadcast"),
    (VoicePreset::GamingComms, "Gaming Comms"),
    (VoicePreset::QuietRoom, "Streaming"),
    (VoicePreset::CrispClear, "Voice Clarity"),
];

/// Format filter for the `+ Add Plugin` catalog picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PluginFormatFilter {
    #[default]
    All,
    Vst3,
    Vst2,
    Clap,
}

impl PluginFormatFilter {
    const ALL: [(Self, &'static str); 4] = [
        (Self::All, "All"),
        (Self::Vst3, "VST3"),
        (Self::Vst2, "VST2"),
        (Self::Clap, "CLAP"),
    ];

    pub(crate) fn matches(self, fmt: PluginFormat) -> bool {
        match self {
            Self::All => true,
            Self::Vst3 => fmt == PluginFormat::Vst3,
            Self::Vst2 => fmt == PluginFormat::Vst2,
            Self::Clap => fmt == PluginFormat::Clap,
        }
    }
}

pub(crate) fn filter_plugin_catalog<'a>(
    catalog: &'a [PluginDescriptor],
    query: &str,
    format: PluginFormatFilter,
) -> Vec<&'a PluginDescriptor> {
    let q = query.trim().to_ascii_lowercase();
    catalog
        .iter()
        .filter(|p| {
            format.matches(p.format)
                && (q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.vendor.to_ascii_lowercase().contains(&q))
        })
        .collect()
}

pub(crate) fn eq_freq_to_norm_x(freq_hz: f32) -> f32 {
    hz_to_ratio(freq_hz, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ)
}

pub(crate) fn eq_db_to_norm_y(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.5;
    }
    1.0 - range_to_ratio(db.clamp(EQ_MIN_DB, EQ_MAX_DB), EQ_MIN_DB, EQ_MAX_DB)
}

pub(crate) fn eq_point_to_freq_gain(rel_x: f32, rel_y: f32, w: f32, h: f32) -> (f32, f32) {
    if !(w > 1.0 && h > 1.0) || !rel_x.is_finite() || !rel_y.is_finite() {
        return (1_000.0, 0.0);
    }
    let rx = (rel_x / w).clamp(0.0, 1.0);
    let ry = (rel_y / h).clamp(0.0, 1.0);
    (
        eq_graph::eq_norm_x_to_freq(rx),
        eq_graph::eq_norm_y_to_db(ry),
    )
}

pub(crate) fn nearest_eq_band(eq: &EqConfig, norm_x: f32, norm_y: f32) -> usize {
    let mut best = 0;
    let mut best_d2 = f32::INFINITY;
    for (idx, band) in eq.bands.iter().enumerate() {
        let dx = eq_freq_to_norm_x(band.freq_hz) - norm_x;
        let dy = eq_db_to_norm_y(band.gain_db) - norm_y;
        let d2 = dx * dx + dy * dy;
        if d2 < best_d2 {
            best_d2 = d2;
            best = idx;
        }
    }
    best
}

fn active_fx_stage_count(ch: &ChannelState) -> usize {
    let d = &ch.dsp_chain;
    if d.dsp_bypass {
        return ch.plugins.iter().filter(|p| p.enabled).count();
    }
    let built_in = [
        d.eq.enabled || d.eq.high_pass.enabled,
        d.auto_gain.enabled,
        d.voice_enhancer.enabled,
        d.anti_feedback.enabled,
        d.noise_suppression.enabled,
        d.de_esser.enabled,
        d.noise_gate.enabled,
        d.compressor.enabled,
        d.audio_enhancer.enabled,
        d.sidechain_duck.enabled,
        d.limiter.enabled,
        d.spatial.mode != SpatialMode::Off,
        ch.intellipan.enabled,
    ]
    .into_iter()
    .filter(|on| *on)
    .count();
    built_in + ch.plugins.iter().filter(|p| p.enabled).count()
}

pub(crate) fn format_pill(fmt: PluginFormat, p: &Palette) -> Div {
    let tint = p.accent;
    let label = match fmt {
        PluginFormat::Vst3 => "VST3",
        PluginFormat::Vst2 => "VST2",
        PluginFormat::Clap => "CLAP",
    };
    div()
        .px(px(6.0))
        .h(px(18.0))
        .flex_none()
        .flex()
        .items_center()
        .rounded(px(RADIUS_PILL))
        .bg(alpha(tint, 0.16))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .child(label)
}

/// True for microphones or hardware input channels where channel mode selection applies.
pub(crate) fn is_hardware_input_channel(ch: &ChannelState) -> bool {
    ch.kind == ChannelKind::Mic
        || matches!(
            ch.source,
            AudioSource::DefaultInput | AudioSource::InputDevice { .. }
        )
}

/// Shared `Input Channel` segmented selector (`Stereo | Left (Ch 1) | Right (Ch 2) | Mono Sum`).
pub(crate) fn render_input_mode_selector(
    ch: &ChannelState,
    seg_id: &'static str,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Div {
    let id = ch.id;
    let cur = ch.input_mode;
    let make_action = |mode: InputChannelMode| -> ViewAction {
        Rc::new(move |v, cx| v.set_channel_input_mode(id, mode, cx))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .flex_wrap()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(icon(MICROPHONE, 14.0, p.accent))
                        .child(
                            div()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Mic Input"),
                        ),
                )
                .child(segmented(
                    seg_id,
                    vec![
                        (
                            "Stereo".into(),
                            cur == InputChannelMode::Stereo,
                            make_action(InputChannelMode::Stereo),
                        ),
                        (
                            "Left (Ch 1)".into(),
                            cur == InputChannelMode::MonoLeft,
                            make_action(InputChannelMode::MonoLeft),
                        ),
                        (
                            "Right (Ch 2)".into(),
                            cur == InputChannelMode::MonoRight,
                            make_action(InputChannelMode::MonoRight),
                        ),
                        (
                            "Mono Sum".into(),
                            cur == InputChannelMode::MonoSum,
                            make_action(InputChannelMode::MonoSum),
                        ),
                    ],
                    p,
                    cx,
                )),
        )
        .child(
            div()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_muted)
                .child("Most mics use Stereo. If your audio interface plays in one ear, pick the side your mic is plugged into."),
        )
}

pub(crate) fn fx_focus(control: Stateful<Div>, p: &Palette) -> Stateful<Div> {
    control.tab_index(0).focus_visible(|s| {
        s.shadow(vec![gpui::BoxShadow {
            color: p.text_primary,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(2.0),
            inset: false,
        }])
    })
}

pub(crate) fn stop_fx_shortcuts(
    event: &gpui::KeyDownEvent,
    _: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    // GPUI activates focused controls on Space. Don't also toggle mixer audition.
    if event.keystroke.key == "space" {
        cx.stop_propagation();
    }
}

pub(crate) fn fx_switch(
    id: impl Into<ElementId>,
    on: bool,
    label: impl Into<gpui::SharedString>,
    p: &Palette,
    cx: &mut Context<MixerView>,
    toggle: impl Fn(&mut MixerView, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    fx_focus(switch(id, on, p.accent, p, cx, toggle), p)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(on.into())
}

fn fx_card(p: &Palette) -> Div {
    div()
        .p(px(18.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(10.0))
}

impl MixerView {
    pub(crate) fn active_effects_channel(&self) -> Option<&ChannelState> {
        crate::ui::state::resolve_active_effects_channel(
            &self.state,
            self.effects_channel,
            self.selected_channel,
        )
    }

    pub(crate) fn fx_keyboard_navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The app owns focus until the first Tab. Keep the observer scoped to this mounted view.
        let view = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                window.use_state(cx, |_, cx| {
                    cx.observe_keystrokes(move |_, event, window, cx| {
                        let stroke = &event.keystroke;
                        let mods = &stroke.modifiers;
                        if stroke.key != "tab" || mods.alt || mods.control || mods.platform {
                            return;
                        }
                        let Some(view) = view.upgrade() else { return };
                        let mixer = view.read(cx);
                        if !mixer.focus_handle.contains_focused(window, cx)
                            || mixer.help.is_some()
                            || mixer.popover.is_some()
                            || mixer.apps_modal_channel.is_some()
                            || mixer.onboarding.is_some()
                            || mixer.move_in.is_some()
                        {
                            return;
                        }
                        if mixer.focused_field == Some(TextFieldId::PluginSearch) {
                            view.update(cx, |v, cx| v.blur_text_field(cx));
                        }
                        if mods.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                    })
                });
            },
        )
        .absolute()
        .size(px(0.0))
    }

    pub(crate) fn render_effects_tabs(&self, p: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let mic = self.effects_mic_tab();
        let select = |v: &mut Self, mic, cx: &mut Context<Self>| {
            if v.fx_sheet.is_some() {
                v.reset_fx_sheet_scroll();
            }
            v.set_effects_mic_tab(mic, cx);
        };
        div()
            .id("effects-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Effects")
            .flex()
            .items_center()
            .gap(px(4.0))
            .border_b_1()
            .border_color(p.border_subtle)
            .children([(true, "Mic", MICROPHONE), (false, "Audio", WAVE)].map(
                |(is_mic, label, glyph)| {
                    let active = mic == is_mic;
                    let tint = if active { p.accent } else { p.text_secondary };
                    fx_focus(
                        div()
                            .id(("effects-tab", is_mic as usize))
                            .role(gpui::Role::Tab)
                            .aria_label(label)
                            .aria_selected(active)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .w(px(108.0))
                            .h(px(38.0))
                            .border_b_2()
                            .border_color(if active {
                                p.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .text_size(px(TEXT_BODY))
                            .font_weight(if active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                p.text_primary
                            } else {
                                p.text_secondary
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |v, _, _, cx| select(v, is_mic, cx)))
                            .on_key_down(cx.listener(
                                move |v, event: &gpui::KeyDownEvent, window, cx| {
                                    let key = &event.keystroke;
                                    if key.modifiers.modified()
                                        || !matches!(key.key.as_str(), "left" | "right")
                                    {
                                        return;
                                    }
                                    cx.stop_propagation();
                                    if is_mic {
                                        window.focus_next(cx);
                                    } else {
                                        window.focus_prev(cx);
                                    }
                                    select(v, !is_mic, cx);
                                },
                            ))
                            .child(icon(glyph, 16.0, tint))
                            .child(label),
                        p,
                    )
                },
            ))
    }

    pub(crate) fn render_effects_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let Some(ch) = self.active_effects_channel() else {
            return div()
                .id("effects-page-empty")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.text_secondary)
                .child("Add a channel in the Mixer first.");
        };

        let id = ch.id;
        let fx_on = !ch.dsp_chain.dsp_bypass;

        let mic = self.effects_mic_tab();
        let header = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                page_title(format!("Effects · {}", ch.name))
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_secondary)
                    .child(if fx_on {
                        "Built-in effects on"
                    } else {
                        "Built-in effects bypassed"
                    })
                    .child(fx_switch(
                        "eff-master-sw",
                        fx_on,
                        "Built-in effects",
                        &p,
                        cx,
                        move |v, cx| v.toggle_fx_bypass(id, cx),
                    )),
            );

        let tabs = self.render_effects_tabs(&p, cx);

        let primary = if mic {
            self.render_mic_cleanup(ch, &p, cx)
        } else {
            self.render_playback_effects(ch, &p, cx)
        };
        let details = if mic {
            self.render_voice_effects(ch, &p, cx)
        } else {
            self.render_spatial_audio_card(ch, &p, cx)
        };

        page_scaffold(
            "effects-page",
            page_column()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(header)
                        .child(self.render_effects_channel_selector(id, &p, cx))
                        .child(tabs)
                        .child(primary),
                )
                .child(self.render_visual_eq_card(ch, &p, cx))
                .child(self.render_plugin_rack_card(ch, &p, cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(TEXT_SECTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if mic {
                                    "Voice and dynamics"
                                } else {
                                    "Spatial audio and dynamics"
                                }),
                        )
                        .child(details)
                        .child(self.render_dynamics(ch, &p, cx)),
                ),
        )
        .tab_group()
        .child(self.fx_keyboard_navigation(cx))
        .on_key_down(stop_fx_shortcuts)
    }

    fn render_effects_channel_selector(
        &self,
        active_id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut row = div()
            .id("eff-ch-strip")
            .w_full()
            .overflow_x_scroll()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .pb(px(2.0));

        for ch in &self.state.channels {
            let cid = ch.id;
            let active = cid == active_id;
            let count = active_fx_stage_count(ch);
            row = row.child(
                div()
                    .id(ElementId::Name(format!("eff-ch-{}", cid.0).into()))
                    .map(|d| fx_focus(d, p))
                    .flex_none()
                    .h(px(40.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(RADIUS_CONTROL + 2.0))
                    .bg(if active {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_surface
                    })
                    .border_1()
                    .border_color(if active { p.accent } else { p.border_subtle })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if active {
                            alpha(p.accent, 0.2)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_effects_channel(cid, cx);
                    }))
                    .child(channel_avatar(ch, 26.0, p))
                    .when(active, |d| d.child(icon(CHECK, 14.0, p.accent)))
                    .child(
                        div()
                            .max_w(px(120.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                p.text_primary
                            } else {
                                p.text_secondary
                            })
                            .child(ch.name.clone()),
                    )
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .px(px(6.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(if active { p.accent } else { p.bg_elevated })
                                .text_size(px(10.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if active {
                                    p.accent_fg
                                } else {
                                    p.text_secondary
                                })
                                .child(format!("{count} FX")),
                        )
                    }),
            );
        }
        row
    }

    fn render_visual_eq_card(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let eq = ch.dsp_chain.eq;
        let sr = self.engine_status.sample_rate.max(44_100);
        let sel_band = self.selected_eq_band.min(EQ_BAND_COUNT - 1);
        let band = eq.bands[sel_band];

        // Quick EQ preset pills
        let mut preset_row = div().flex().flex_wrap().items_center().gap(px(6.0));
        for (preset, label) in QuickEqPreset::ALL {
            preset_row = preset_row.child(
                button(
                    ElementId::Name(format!("eq-pre-{preset:?}").into()),
                    None,
                    label,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .h(px(24.0))
                .px(px(9.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    let target = preset.to_eq_config();
                    view.mutate_channel_dsp(id, |d| d.eq = target, cx);
                })),
            );
        }

        // Interactive 8-Band Frequency Response Canvas with local GPUI gesture state
        let spectrum_backdrop = self.meter_cache.eq_spectrum_backdrop.clone();
        let graph = eq_graph::EqGraphElement::new(
            cx.weak_entity(),
            self.audio.clone(),
            id,
            eq,
            sr,
            sel_band,
            *p,
            spectrum_backdrop,
        );

        // Log-aligned frequency axis captions matching vertical grid lines across any width
        const AXIS_LABELS: [(f32, &str); 5] = [
            (50.0, "50 Hz"),
            (250.0, "250 Hz"),
            (1_000.0, "1 kHz"),
            (4_000.0, "4 kHz"),
            (16_000.0, "16 kHz"),
        ];
        let freq_axis = div()
            .w_full()
            .h(px(14.0))
            .px(px(eq_graph::EQ_PLOT_PAD_X))
            .child(
                div()
                    .relative()
                    .size_full()
                    .children(AXIS_LABELS.map(|(hz, lbl)| {
                        let nx = eq_freq_to_norm_x(hz);
                        div()
                            .absolute()
                            .left(relative(nx))
                            .top_0()
                            .w(px(0.0))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(px(10.0))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_muted)
                                    .child(lbl),
                            )
                    })),
            );

        // 8 clickable band chips (single accent, live Hz & dB)
        let mut band_strip = div().flex().flex_row().gap(px(6.0));
        for idx in 0..EQ_BAND_COUNT {
            let b = eq.bands[idx];
            let selected = idx == sel_band;
            band_strip = band_strip.child(
                div()
                    .id(ElementId::Name(format!("eq-band-tab-{idx}").into()))
                    .map(|d| fx_focus(d, p))
                    .aria_label(format!(
                        "Band {}, {}, {}",
                        idx + 1,
                        eq_graph::format_eq_hz(b.freq_hz),
                        format_db(b.gain_db)
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(if selected {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_inset
                    })
                    .border_1()
                    .border_color(if selected { p.accent } else { p.bg_subtle })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if selected {
                            alpha(p.accent, 0.2)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected_eq_band = idx;
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if b.enabled {
                                        p.text_primary
                                    } else {
                                        p.text_muted
                                    })
                                    .child(format!("B{}", idx + 1)),
                            )
                            .child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(
                                if b.enabled && eq.enabled {
                                    if selected {
                                        p.accent
                                    } else {
                                        alpha(p.accent, 0.45)
                                    }
                                } else {
                                    p.text_muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_secondary)
                            .child(eq_graph::format_eq_hz(b.freq_hz)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if !eq.enabled || !b.enabled || b.gain_db.abs() < 0.05 {
                                p.text_muted
                            } else if selected {
                                p.accent
                            } else {
                                p.text_primary
                            })
                            .child(format_db(b.gain_db)),
                    ),
            );
        }

        // Selected band parameter panel + HPF strip
        let default_hz = EQ_DEFAULT_HZ[sel_band];
        let mut kind_pills = div().flex().items_center().gap(px(4.0));
        for (kind, lbl) in [
            (EqBandKind::LowShelf, "Low Shelf"),
            (EqBandKind::Peak, "Peak"),
            (EqBandKind::HighShelf, "High Shelf"),
        ] {
            kind_pills = kind_pills.child(
                toggle_pill(
                    ElementId::Name(format!("eq-kind-{kind:?}").into()),
                    lbl,
                    band.kind == kind,
                    p.accent,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.mutate_channel_dsp(id, |d| d.eq.bands[sel_band].kind = kind, cx);
                })),
            );
        }

        let band_editor = div()
            .p(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Band {}", sel_band + 1)),
                            )
                            .child(kind_pills),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(if band.enabled { "Active" } else { "Bypassed" }),
                            )
                            .child(fx_switch(
                                ElementId::Name(format!("eq-band-en-{sel_band}").into()),
                                band.enabled,
                                format!("Band {} active", sel_band + 1),
                                p,
                                cx,
                                move |view, cx| {
                                    view.mutate_channel_dsp(
                                        id,
                                        |d| {
                                            d.eq.bands[sel_band].enabled =
                                                !d.eq.bands[sel_band].enabled
                                        },
                                        cx,
                                    );
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-gain-{sel_band}").into()),
                        "Gain",
                        format_db(band.gain_db),
                        range_to_ratio(band.gain_db, MIN_EQ_GAIN_DB, MAX_EQ_GAIN_DB),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.enabled = true;
                                    d.eq.bands[sel_band].gain_db = next_linear(
                                        input,
                                        d.eq.bands[sel_band].gain_db,
                                        MIN_EQ_GAIN_DB,
                                        MAX_EQ_GAIN_DB,
                                        0.5,
                                        0.0,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-freq-{sel_band}").into()),
                        "Freq",
                        eq_graph::format_eq_hz(band.freq_hz),
                        hz_to_ratio(band.freq_hz, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.enabled = true;
                                    d.eq.bands[sel_band].freq_hz = next_hz(
                                        input,
                                        d.eq.bands[sel_band].freq_hz,
                                        MIN_EQ_FREQ_HZ,
                                        MAX_EQ_FREQ_HZ,
                                        default_hz,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-q-{sel_band}").into()),
                        "Q",
                        format!("{:.2}", band.q),
                        range_to_ratio(band.q, MIN_EQ_Q, MAX_EQ_Q),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.bands[sel_band].q = next_linear(
                                        input,
                                        d.eq.bands[sel_band].q,
                                        MIN_EQ_Q,
                                        MAX_EQ_Q,
                                        0.1,
                                        1.0,
                                    );
                                },
                                cx,
                            );
                        },
                    ))),
            );

        let hpf = eq.high_pass;
        let hpf_row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .pt(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(fx_switch(
                        "eq-hpf-sw",
                        hpf.enabled,
                        "Low Cut filter",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.high_pass.enabled = !d.eq.high_pass.enabled;
                                    if d.eq.high_pass.enabled {
                                        d.eq.enabled = true;
                                    }
                                },
                                cx,
                            );
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Low Cut"),
                    ),
            )
            .child(div().flex_1().child(param_slider_row(
                "eq-hpf-hz",
                "Cutoff",
                format_hz(hpf.freq_hz),
                hz_to_ratio(hpf.freq_hz, HPF_MIN_HZ, HPF_MAX_HZ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.eq.high_pass.freq_hz = next_hz(
                                input,
                                d.eq.high_pass.freq_hz,
                                HPF_MIN_HZ,
                                HPF_MAX_HZ,
                                80.0,
                            );
                        },
                        cx,
                    );
                },
            )));

        fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Equalizer"),
                            )
                            .child(fx_switch(
                                "eq-master-sw",
                                eq.enabled,
                                "Equalizer",
                                p,
                                cx,
                                move |view, cx| {
                                    view.mutate_channel_dsp(
                                        id,
                                        |d| d.eq.enabled = !d.eq.enabled,
                                        cx,
                                    );
                                },
                            )),
                    )
                    .child(preset_row),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(graph)
                    .child(freq_axis),
            )
            .child(band_strip)
            .child(band_editor)
            .child(hpf_row)
    }

    fn render_voice_effects(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let dsp = ch.dsp_chain;
        let af = dsp.anti_feedback;
        let de = dsp.de_esser;

        // 1-click Voice Presets bar
        let mut preset_pills = div().flex().flex_wrap().gap(px(8.0));
        for (preset, label) in EFFECTS_VOICE_PRESETS {
            let active = !dsp.dsp_bypass && ch.simple_fx.preset == preset && dsp.eq.enabled;
            preset_pills = preset_pills.child(
                toggle_pill(
                    ElementId::Name(format!("eff-vpre-{preset:?}").into()),
                    label,
                    active,
                    p.accent,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .h(px(28.0))
                .px(px(12.0))
                .text_size(px(TEXT_CONTROL))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_voice_preset(id, preset, cx);
                })),
            );
        }

        let voice_presets_card = fx_card(p)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(icon(MICROPHONE, 15.0, p.accent))
                            .child(
                                div()
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Voice Presets"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Each one sets EQ, noise removal and levels"),
                    ),
            )
            .child(preset_pills);

        // Speaker Anti-Feedback & Karaoke Shield
        let af_pct = (af.strength * 100.0).round() as u8;
        let anti_feedback_card = fx_card(p)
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
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CONTROL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Speaker Anti-Feedback"),
                                    )
                                    .when(af.enabled, |d| {
                                        d.child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(alpha(p.accent, 0.16))
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.accent)
                                                .child(if af.low_latency_mic {
                                                    "Low delay"
                                                } else {
                                                    "Live"
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Reduce feedback when your mic picks up your speakers."),
                            ),
                    )
                    .child(fx_switch(
                        "eff-af-sw",
                        af.enabled,
                        "Speaker anti-feedback",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.enabled = !d.anti_feedback.enabled;
                                    if d.anti_feedback.enabled {
                                        d.dsp_bypass = false;
                                    }
                                },
                                cx,
                            );
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(240.0)).child(param_slider_row(
                        "eff-af-str",
                        "Strength",
                        format!("{af_pct}%"),
                        af.strength,
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.strength = next_linear(
                                        input,
                                        d.anti_feedback.strength,
                                        0.0,
                                        1.0,
                                        0.05,
                                        0.75,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(240.0)).child(param_slider_row(
                        "eff-af-shift",
                        "Phase Shift",
                        format!("+{:.1} Hz", af.freq_shift_hz),
                        range_to_ratio(
                            af.freq_shift_hz,
                            MIN_ANTI_FEEDBACK_SHIFT_HZ,
                            MAX_ANTI_FEEDBACK_SHIFT_HZ,
                        ),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.freq_shift_hz = next_linear(
                                        input,
                                        d.anti_feedback.freq_shift_hz,
                                        MIN_ANTI_FEEDBACK_SHIFT_HZ,
                                        MAX_ANTI_FEEDBACK_SHIFT_HZ,
                                        0.5,
                                        DEFAULT_ANTI_FEEDBACK_SHIFT_HZ,
                                    );
                                },
                                cx,
                            );
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        toggle_pill(
                            "eff-af-aec",
                            "Remove Speaker Echo",
                            af.echo_cancel,
                            p.accent,
                            p,
                        )
                        .map(|d| fx_focus(d, p))
                        .h(px(26.0))
                        .px(px(10.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.anti_feedback.echo_cancel = !d.anti_feedback.echo_cancel,
                                cx,
                            );
                        })),
                    )
                    .child(
                        toggle_pill(
                            "eff-af-lowlat",
                            "Less Mic Delay",
                            af.low_latency_mic,
                            p.accent,
                            p,
                        )
                        .map(|d| fx_focus(d, p))
                        .h(px(26.0))
                        .px(px(10.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.low_latency_mic =
                                        !d.anti_feedback.low_latency_mic
                                },
                                cx,
                            );
                        })),
                    )
                    .when(af.enabled && dsp.noise_suppression.enabled, |d| {
                        d.child(
                            div()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_secondary)
                                .child("For less delay while singing, turn off noise suppression."),
                        )
                    }),
            );

        // De-Esser
        let de_esser_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("De-Esser"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Softens sharp S and T sounds"),
                            ),
                    )
                    .child(fx_switch(
                        "eff-deesser-sw",
                        de.enabled,
                        "De-esser",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.de_esser.enabled = !d.de_esser.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-deesser-hz",
                "Freq",
                format_hz(de.freq_hz),
                hz_to_ratio(de.freq_hz, DEESSER_MIN_HZ, DEESSER_MAX_HZ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.freq_hz = next_hz(
                                input,
                                d.de_esser.freq_hz,
                                DEESSER_MIN_HZ,
                                DEESSER_MAX_HZ,
                                6_500.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-deesser-th",
                "Threshold",
                format_db(de.threshold_db),
                range_to_ratio(de.threshold_db, DEESSER_MIN_TH_DB, DEESSER_MAX_TH_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.threshold_db = next_linear(
                                input,
                                d.de_esser.threshold_db,
                                DEESSER_MIN_TH_DB,
                                DEESSER_MAX_TH_DB,
                                1.0,
                                -24.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-deesser-rng",
                "Max Cut",
                format_db(-de.range_db),
                range_to_ratio(de.range_db, DEESSER_MIN_RANGE_DB, DEESSER_MAX_RANGE_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.range_db = next_linear(
                                input,
                                d.de_esser.range_db,
                                DEESSER_MIN_RANGE_DB,
                                DEESSER_MAX_RANGE_DB,
                                0.5,
                                6.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(
                is_hardware_input_channel(ch).then(|| {
                    fx_card(p).child(render_input_mode_selector(ch, "eff-in-mode", p, cx))
                }),
            )
            .child(voice_presets_card)
            .child(self.render_voice_levels(ch, p, cx))
            .child(de_esser_card.flex_none())
            .child(anti_feedback_card)
    }

    fn render_dynamics(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let comp = ch.dsp_chain.compressor;
        let lim = ch.dsp_chain.limiter;

        // Compressor + live GR bar
        let comp_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Compressor"),
                    )
                    .child(fx_switch(
                        "eff-comp-sw",
                        comp.enabled,
                        "Compressor",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.compressor.enabled = !d.compressor.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-comp-th",
                "Threshold",
                format_db(comp.threshold_db),
                range_to_ratio(
                    comp.threshold_db,
                    MIN_COMP_THRESHOLD_DB,
                    MAX_COMP_THRESHOLD_DB,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.threshold_db = next_linear(
                                input,
                                d.compressor.threshold_db,
                                MIN_COMP_THRESHOLD_DB,
                                MAX_COMP_THRESHOLD_DB,
                                1.0,
                                -18.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-rat",
                "Ratio",
                format_ratio(comp.ratio),
                range_to_ratio(comp.ratio, MIN_COMP_RATIO, MAX_COMP_RATIO),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.ratio = next_linear(
                                input,
                                d.compressor.ratio,
                                MIN_COMP_RATIO,
                                MAX_COMP_RATIO,
                                0.5,
                                3.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-mk",
                "Makeup",
                format_db(comp.makeup_gain_db),
                range_to_ratio(comp.makeup_gain_db, MIN_COMP_MAKEUP_DB, MAX_COMP_MAKEUP_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.makeup_gain_db = next_linear(
                                input,
                                d.compressor.makeup_gain_db,
                                MIN_COMP_MAKEUP_DB,
                                MAX_COMP_MAKEUP_DB,
                                0.5,
                                0.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-knee",
                "Soft Knee",
                format!("{:.1} dB", comp.knee_db),
                range_to_ratio(comp.knee_db, MIN_COMP_KNEE_DB, MAX_COMP_KNEE_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.knee_db = next_linear(
                                input,
                                d.compressor.knee_db,
                                MIN_COMP_KNEE_DB,
                                MAX_COMP_KNEE_DB,
                                1.0,
                                6.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Reduction"),
                    )
                    .child(div().flex_1().child(self.meter_cache.live_gr_bar(id, cx))),
            );

        // Brickwall Limiter
        let lim_card = fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Limiter"),
                    )
                    .child(fx_switch(
                        "eff-lim-sw",
                        lim.enabled,
                        "Limiter",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.limiter.enabled = !d.limiter.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-lim-ceil",
                "Ceiling",
                format_db(lim.ceiling_db),
                range_to_ratio(
                    lim.ceiling_db,
                    MIN_LIMITER_CEILING_DB,
                    MAX_LIMITER_CEILING_DB,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.limiter.ceiling_db = next_linear(
                                input,
                                d.limiter.ceiling_db,
                                MIN_LIMITER_CEILING_DB,
                                MAX_LIMITER_CEILING_DB,
                                0.5,
                                -1.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(304.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(comp_card.flex_none())
                    .child(lim_card),
            )
            .child(self.render_intellipan_card(ch, p, cx).bg(p.bg_surface))
    }

    fn render_voice_levels(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let agc = ch.dsp_chain.auto_gain;
        let ve = ch.dsp_chain.voice_enhancer;

        // Auto-Gain (Speech Leveller)
        let agc_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Auto Gain"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Evens out quiet and loud speech"),
                            ),
                    )
                    .child(fx_switch(
                        "eff-agc-sw",
                        agc.enabled,
                        "Auto gain",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(id, toggle_auto_gain_enabled, cx);
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-agc-target",
                "Target",
                format!("{:.1} LUFS", agc.target_lufs),
                range_to_ratio(agc.target_lufs, MIN_AGC_TARGET_LUFS, MAX_AGC_TARGET_LUFS),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.target_lufs = next_linear(
                                input,
                                d.auto_gain.target_lufs,
                                MIN_AGC_TARGET_LUFS,
                                MAX_AGC_TARGET_LUFS,
                                0.5,
                                -18.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-boost",
                "Max Boost",
                format!("+{:.1} dB", agc.max_boost_db),
                range_to_ratio(agc.max_boost_db, 0.0, MAX_AGC_BOOST_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.max_boost_db = next_linear(
                                input,
                                d.auto_gain.max_boost_db,
                                0.0,
                                MAX_AGC_BOOST_DB,
                                1.0,
                                15.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-cut",
                "Max Cut",
                format!("-{:.1} dB", agc.max_cut_db),
                range_to_ratio(agc.max_cut_db, 0.0, MAX_AGC_CUT_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.max_cut_db = next_linear(
                                input,
                                d.auto_gain.max_cut_db,
                                0.0,
                                MAX_AGC_CUT_DB,
                                1.0,
                                12.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-floor",
                "Floor",
                format_db(agc.noise_floor_db),
                range_to_ratio(agc.noise_floor_db, MIN_AGC_FLOOR_DB, MAX_AGC_FLOOR_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.noise_floor_db = next_linear(
                                input,
                                d.auto_gain.noise_floor_db,
                                MIN_AGC_FLOOR_DB,
                                MAX_AGC_FLOOR_DB,
                                1.0,
                                -52.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-spd",
                "Speed",
                format!("{}%", (agc.speed * 100.0).round() as u8),
                agc.speed,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.speed =
                                next_linear(input, d.auto_gain.speed, 0.0, 1.0, 0.05, 0.45);
                        },
                        cx,
                    );
                },
            ));

        // Voice Enhancer (Plosive Guard, Breath Control, Warmth, Presence)
        let voice_enhancer_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Voice Enhancer"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Softens pops and breaths, adds warmth"),
                            ),
                    )
                    .child(fx_switch(
                        "eff-ve-sw",
                        ve.enabled,
                        "Voice enhancer",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(id, toggle_voice_enhancer_enabled, cx);
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-ve-plosive",
                "Pop Guard",
                format!("{}%", (ve.plosive_reduction * 100.0).round() as u8),
                ve.plosive_reduction,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.plosive_reduction = next_linear(
                                input,
                                d.voice_enhancer.plosive_reduction,
                                0.0,
                                1.0,
                                0.05,
                                0.45,
                            );
                            d.voice_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-breath",
                "Breath Cut",
                format!("{}%", (ve.breath_control * 100.0).round() as u8),
                ve.breath_control,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.breath_control = next_linear(
                                input,
                                d.voice_enhancer.breath_control,
                                0.0,
                                1.0,
                                0.05,
                                0.35,
                            );
                            d.voice_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-warm",
                "Warmth",
                format!("{}%", (ve.warmth * 100.0).round() as u8),
                ve.warmth,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.warmth =
                                next_linear(input, d.voice_enhancer.warmth, 0.0, 1.0, 0.05, 0.30);
                            d.voice_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-pres",
                "Presence",
                format!("{}%", (ve.presence * 100.0).round() as u8),
                ve.presence,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.presence =
                                next_linear(input, d.voice_enhancer.presence, 0.0, 1.0, 0.05, 0.35);
                            d.voice_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ));

        div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .child(agc_card.min_w(px(304.0)))
            .child(voice_enhancer_card.min_w(px(304.0)))
    }

    fn render_playback_effects(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let ae = ch.dsp_chain.audio_enhancer;
        let sd = ch.dsp_chain.sidechain_duck;
        let mut ae_presets = div().flex().flex_wrap().gap(px(6.0));
        for preset in AudioEnhancerPreset::ALL {
            let active = audio_enhancer_preset_pill_active(&ae, preset);
            ae_presets = ae_presets.child(
                toggle_pill(
                    ElementId::Name(format!("eff-ae-pre-{preset:?}").into()),
                    preset.label(),
                    active,
                    p.accent,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .h(px(24.0))
                .px(px(9.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.mutate_channel_dsp(id, |d| apply_audio_enhancer_preset(d, preset), cx);
                })),
            );
        }
        if ae.enabled && ae.preset == AudioEnhancerPreset::Custom {
            ae_presets = ae_presets.child(
                div()
                    .flex_none()
                    .h(px(24.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(alpha(p.accent, 0.16))
                    .border_1()
                    .border_color(alpha(p.accent, 0.35))
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .child("Custom"),
            );
        }
        let audio_enhancer_card = fx_card(p)
            .flex_1()
            .min_w(px(320.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Audio Enhancer"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Shape bass, clarity and stereo width."),
                            ),
                    )
                    .child(fx_switch(
                        "eff-ae-sw",
                        ae.enabled,
                        "Audio enhancer",
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(id, toggle_audio_enhancer_enabled, cx);
                        },
                    )),
            )
            .child(ae_presets)
            .child(param_slider_row(
                "eff-ae-bass",
                "Bass Punch",
                format!("{}%", (ae.bass_boost * 100.0).round() as u8),
                ae.bass_boost,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.bass_boost = next_linear(
                                input,
                                d.audio_enhancer.bass_boost,
                                0.0,
                                1.0,
                                0.05,
                                0.35,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-clr",
                "Clarity",
                format!("{}%", (ae.clarity * 100.0).round() as u8),
                ae.clarity,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.clarity =
                                next_linear(input, d.audio_enhancer.clarity, 0.0, 1.0, 0.05, 0.30);
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-wide",
                "Width",
                format!("{}%", (ae.stereo_width * 100.0).round() as u16),
                range_to_ratio(ae.stereo_width, 0.0, 2.0),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.stereo_width = next_linear(
                                input,
                                d.audio_enhancer.stereo_width,
                                0.0,
                                2.0,
                                0.05,
                                1.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-loud",
                "Night Mode",
                format!("{}%", (ae.loudness_mode * 100.0).round() as u8),
                ae.loudness_mode,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.loudness_mode = next_linear(
                                input,
                                d.audio_enhancer.loudness_mode,
                                0.0,
                                1.0,
                                0.05,
                                0.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-foot",
                "Footsteps",
                format!("{}%", (ae.footsteps_boost * 100.0).round() as u8),
                ae.footsteps_boost,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.footsteps_boost = next_linear(
                                input,
                                d.audio_enhancer.footsteps_boost,
                                0.0,
                                1.0,
                                0.05,
                                0.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                            d.dsp_bypass = false;
                        },
                        cx,
                    );
                },
            ));

        // Only playback sources can duck under a mic.
        let duck_card = (!is_hardware_input_channel(ch)).then(|| {
            fx_card(p)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Duck Under Mic"),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child("Turns this channel down while you talk"),
                                ),
                        )
                        .child(fx_switch(
                            "eff-duck-sw",
                            sd.enabled,
                            "Duck under mic",
                            p,
                            cx,
                            move |view, cx| {
                                view.mutate_channel_dsp(id, toggle_sidechain_duck_enabled, cx);
                            },
                        )),
                )
                .child(param_slider_row(
                    "eff-duck-dep",
                    "Duck Depth",
                    format!("-{:.1} dB", sd.depth_db),
                    range_to_ratio(sd.depth_db, MIN_DUCK_DEPTH_DB, MAX_DUCK_DEPTH_DB),
                    p.accent,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.depth_db = next_linear(
                                    input,
                                    d.sidechain_duck.depth_db,
                                    MIN_DUCK_DEPTH_DB,
                                    MAX_DUCK_DEPTH_DB,
                                    1.0,
                                    8.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-th",
                    "Mic Trigger",
                    format_db(sd.threshold_db),
                    range_to_ratio(
                        sd.threshold_db,
                        MIN_DUCK_THRESHOLD_DB,
                        MAX_DUCK_THRESHOLD_DB,
                    ),
                    p.accent,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.threshold_db = next_linear(
                                    input,
                                    d.sidechain_duck.threshold_db,
                                    MIN_DUCK_THRESHOLD_DB,
                                    MAX_DUCK_THRESHOLD_DB,
                                    1.0,
                                    -32.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-atk",
                    "Attack",
                    format!("{:.0} ms", sd.attack_ms),
                    range_to_ratio(sd.attack_ms, MIN_DUCK_ATTACK_MS, MAX_DUCK_ATTACK_MS),
                    p.accent,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.attack_ms = next_linear(
                                    input,
                                    d.sidechain_duck.attack_ms,
                                    MIN_DUCK_ATTACK_MS,
                                    MAX_DUCK_ATTACK_MS,
                                    2.0,
                                    15.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-rel",
                    "Release",
                    format!("{:.0} ms", sd.release_ms),
                    range_to_ratio(sd.release_ms, MIN_DUCK_RELEASE_MS, MAX_DUCK_RELEASE_MS),
                    p.accent,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.release_ms = next_linear(
                                    input,
                                    d.sidechain_duck.release_ms,
                                    MIN_DUCK_RELEASE_MS,
                                    MAX_DUCK_RELEASE_MS,
                                    25.0,
                                    320.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
        });

        div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .child(audio_enhancer_card)
            .children(duck_card.map(|d| d.min_w(px(304.0))))
    }

    fn render_spatial_audio_card(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let sp = ch.dsp_chain.spatial;
        let mode = sp.mode;
        let active_accent = match mode {
            SpatialMode::Orbit8D | SpatialMode::Spatial3D => p.accent,
            SpatialMode::Off => p.text_muted,
        };

        let make_mode = |target: SpatialMode| -> ViewAction {
            Rc::new(move |v, cx| {
                let mut next = v.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                next.mode = target;
                v.set_channel_spatial(id, next, cx);
            })
        };

        let status_label = match mode {
            SpatialMode::Off => "Bypassed".to_owned(),
            SpatialMode::Spatial3D => format!("3D · {}", format_azimuth_deg(sp.azimuth_deg)),
            SpatialMode::Orbit8D => {
                let dir = match sp.orbit_pattern {
                    OrbitPattern::Clockwise => "CW",
                    OrbitPattern::CounterClockwise => "CCW",
                    OrbitPattern::PingPong => "Ping-Pong",
                };
                format!("8D Orbit · {:.2} Hz · {dir}", sp.orbit_rate_hz)
            }
        };

        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(GLOBE, 16.0, active_accent))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("3D and 8D Sound"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(if mode == SpatialMode::Off {
                                p.bg_elevated
                            } else {
                                alpha(active_accent, 0.14)
                            })
                            .border_1()
                            .border_color(if mode == SpatialMode::Off {
                                p.bg_subtle
                            } else {
                                alpha(active_accent, 0.35)
                            })
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if mode == SpatialMode::Off {
                                p.text_muted
                            } else {
                                active_accent
                            })
                            .child(status_label),
                    ),
            )
            .child(segmented(
                "eff-spatial-mode",
                vec![
                    (
                        "Off".into(),
                        mode == SpatialMode::Off,
                        make_mode(SpatialMode::Off),
                    ),
                    (
                        "3D".into(),
                        mode == SpatialMode::Spatial3D,
                        make_mode(SpatialMode::Spatial3D),
                    ),
                    (
                        "8D".into(),
                        mode == SpatialMode::Orbit8D,
                        make_mode(SpatialMode::Orbit8D),
                    ),
                ],
                p,
                cx,
            ));

        // 7 one-click Spatial & 8D presets
        let mut preset_row = div().flex().flex_wrap().items_center().gap(px(6.0));
        for preset in SpatialPreset::ALL {
            let active = sp == preset.to_spatial_config();
            let accent = p.accent;
            preset_row = preset_row.child(
                toggle_pill(
                    ElementId::Name(format!("eff-sp-pre-{preset:?}").into()),
                    spatial_preset_label(preset),
                    active,
                    accent,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .h(px(26.0))
                .px(px(10.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_channel_spatial_preset(id, preset, cx);
                })),
            );
        }

        // Interactive 360° Soundstage Radar (`gpui::canvas`, zero `.repeat()` animation)
        let radar_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (b_down, b_paint) = (radar_bounds.clone(), radar_bounds);
        let p_paint = *p;
        let sp_paint = sp;
        let (puck_nx, puck_ny) = spatial_azimuth_depth_to_radar_norm(sp.azimuth_deg, sp.depth);

        let radar = div()
            .id("eff-spatial-radar")
            .relative()
            .flex_none()
            .size(px(SPATIAL_RADAR_PX))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if mode == SpatialMode::Off {
                p.border_subtle
            } else {
                alpha(active_accent, 0.42)
            })
            .overflow_hidden()
            .cursor_pointer()
            .child(
                canvas(
                    move |b, _, _| {
                        b_paint.set(b);
                        b
                    },
                    move |b, _, window, _| {
                        let ox = f32::from(b.origin.x);
                        let oy = f32::from(b.origin.y);
                        let w = f32::from(b.size.width).max(1.0);
                        let h = f32::from(b.size.height).max(1.0);
                        let cx = ox + w * 0.5;
                        let cy = oy + h * 0.5;
                        let max_r = w.min(h) * SPATIAL_OUTER_RING_FRAC;

                        // 3 concentric acoustic rings
                        for (idx, frac) in [0.36_f32, 0.68, 1.0].into_iter().enumerate() {
                            let color = if idx == 2 {
                                p_paint.border_subtle
                            } else {
                                p_paint.bg_subtle
                            };
                            paint_radar_circle(cx, cy, max_r * frac, 1.0, color, window);
                        }

                        // Crosshairs inside the outer soundstage circle
                        window.paint_quad(fill(
                            bounds(
                                point(px(cx - max_r), px(cy - 0.5)),
                                size(px(max_r * 2.0), px(1.0)),
                            ),
                            p_paint.bg_subtle,
                        ));
                        window.paint_quad(fill(
                            bounds(
                                point(px(cx - 0.5), px(cy - max_r)),
                                size(px(1.0), px(max_r * 2.0)),
                            ),
                            p_paint.bg_subtle,
                        ));

                        // Centered listener head + headphone earcup silhouette
                        paint_radar_disc(cx, cy, 10.0, alpha(p_paint.bg_elevated, 0.95), window);
                        paint_radar_circle(cx, cy, 10.0, 1.25, p_paint.border_subtle, window);
                        // Nose/front direction pip
                        paint_radar_disc(cx, cy - 11.5, 2.2, p_paint.text_secondary, window);
                        // L/R earcup pads
                        window.paint_quad(fill(
                            bounds(point(px(cx - 13.0), px(cy - 4.5)), size(px(3.0), px(9.0))),
                            p_paint.text_muted,
                        ));
                        window.paint_quad(fill(
                            bounds(point(px(cx + 10.0), px(cy - 4.5)), size(px(3.0), px(9.0))),
                            p_paint.text_muted,
                        ));

                        match sp_paint.mode {
                            SpatialMode::Spatial3D => {
                                let (nx, ny) = spatial_azimuth_depth_to_radar_norm(
                                    sp_paint.azimuth_deg,
                                    sp_paint.depth,
                                );
                                let sx = ox + nx * w;
                                let sy = oy + ny * h;
                                // Acoustic vector ray from listener to sound source
                                let mut ray = PathBuilder::stroke(px(1.5));
                                ray.move_to(point(px(cx), px(cy)));
                                ray.line_to(point(px(sx), px(sy)));
                                if let Ok(path) = ray.build() {
                                    window.paint_path(path, alpha(p_paint.accent, 0.55));
                                }
                                // Soft spatial halo around source puck
                                paint_radar_disc(sx, sy, 14.0, alpha(p_paint.accent, 0.16), window);
                            }
                            SpatialMode::Orbit8D => {
                                let orbit_r = (sp_paint.depth.clamp(0.32, 1.0)) * max_r;
                                match sp_paint.orbit_pattern {
                                    OrbitPattern::Clockwise | OrbitPattern::CounterClockwise => {
                                        paint_radar_circle(
                                            cx,
                                            cy,
                                            orbit_r,
                                            2.0,
                                            alpha(p_paint.success, 0.78),
                                            window,
                                        );
                                        // Static direction arrow at +45° (CW) or -45° (CCW)
                                        let cw = sp_paint.orbit_pattern == OrbitPattern::Clockwise;
                                        let ang = if cw {
                                            std::f32::consts::FRAC_PI_4
                                        } else {
                                            -std::f32::consts::FRAC_PI_4
                                        };
                                        let ax = cx + orbit_r * ang.sin();
                                        let ay = cy - orbit_r * ang.cos();
                                        // Tangent direction along orbit
                                        let (tx, ty) = if cw {
                                            (ang.cos(), ang.sin())
                                        } else {
                                            (-ang.cos(), -ang.sin())
                                        };
                                        let (rx, ry) = (-ty, tx);
                                        let mut arrow = PathBuilder::fill();
                                        arrow.move_to(point(px(ax + tx * 6.5), px(ay + ty * 6.5)));
                                        arrow.line_to(point(
                                            px(ax - tx * 4.5 + rx * 4.5),
                                            px(ay - ty * 4.5 + ry * 4.5),
                                        ));
                                        arrow.line_to(point(
                                            px(ax - tx * 4.5 - rx * 4.5),
                                            px(ay - ty * 4.5 - ry * 4.5),
                                        ));
                                        arrow.close();
                                        if let Ok(path) = arrow.build() {
                                            window.paint_path(path, p_paint.success);
                                        }
                                    }
                                    OrbitPattern::PingPong => {
                                        // Front ±90° semicircular sweep arc
                                        let mut arc = PathBuilder::stroke(px(2.2));
                                        for i in 0..=32 {
                                            let a = -std::f32::consts::FRAC_PI_2
                                                + (i as f32 / 32.0) * std::f32::consts::PI;
                                            let pt = point(
                                                px(cx + orbit_r * a.sin()),
                                                px(cy - orbit_r * a.cos()),
                                            );
                                            if i == 0 {
                                                arc.move_to(pt);
                                            } else {
                                                arc.line_to(pt);
                                            }
                                        }
                                        if let Ok(path) = arc.build() {
                                            window.paint_path(path, alpha(p_paint.success, 0.82));
                                        }
                                        paint_radar_disc(
                                            cx - orbit_r,
                                            cy,
                                            4.0,
                                            p_paint.success,
                                            window,
                                        );
                                        paint_radar_disc(
                                            cx + orbit_r,
                                            cy,
                                            4.0,
                                            p_paint.success,
                                            window,
                                        );
                                    }
                                }
                            }
                            SpatialMode::Off => {}
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            // Directional angle captions
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("Front 0°"),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("Back 180°"),
            )
            .child(
                div()
                    .absolute()
                    .left(px(5.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("L -90°"),
            )
            .child(
                div()
                    .absolute()
                    .right(px(5.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("R +90°"),
            )
            // Draggable source puck (Spatial 3D mode)
            .when(mode == SpatialMode::Spatial3D, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(puck_nx))
                        .top(relative(puck_ny))
                        .size(px(0.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(16.0))
                                .flex_none()
                                .rounded(px(RADIUS_PILL))
                                .bg(p.accent)
                                .border_2()
                                .border_color(if p.is_dark { p.white } else { p.text_primary })
                                .shadow_sm(),
                        ),
                )
            })
            // Static 8D orbit speed badge (no animation loop)
            .when(mode == SpatialMode::Orbit8D, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(22.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(8.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.bg_surface, 0.92))
                                .border_1()
                                .border_color(alpha(p.accent, 0.45))
                                .text_size(px(10.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.accent)
                                .child(format!("{:.2} Hz", sp.orbit_rate_hz)),
                        ),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        view.active_drag = None;
                        let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                        next.azimuth_deg = 0.0;
                        next.depth = 0.30;
                        view.set_channel_spatial(id, next, cx);
                    } else {
                        let b_drag = b_down.clone();
                        let drag = ActivePointerDrag::new(move |view, pos, cx| {
                            let b = b_drag.get();
                            let mut next =
                                view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                            let (az, depth) = spatial_radar_point_to_azimuth_depth(
                                f32::from(pos.x - b.origin.x),
                                f32::from(pos.y - b.origin.y),
                                f32::from(b.size.width),
                                f32::from(b.size.height),
                            );
                            if next.mode == SpatialMode::Off {
                                next.mode = SpatialMode::Spatial3D;
                            }
                            if next.mode == SpatialMode::Spatial3D {
                                next.azimuth_deg = az;
                            }
                            next.depth = depth;
                            view.set_channel_spatial(id, next, cx);
                        });
                        drag.apply(view, ev.position, cx);
                        view.active_drag = Some(drag);
                    }
                }),
            );

        let make_pattern = |pat: OrbitPattern| -> ViewAction {
            Rc::new(move |v, cx| {
                let mut next = v.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                next.orbit_pattern = pat;
                if next.mode == SpatialMode::Off {
                    next.mode = SpatialMode::Orbit8D;
                }
                v.set_channel_spatial(id, next, cx);
            })
        };

        let sliders_col = div()
            .flex_1()
            .min_w(px(260.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(param_slider_row(
                "eff-sp-az",
                "Azimuth",
                format_azimuth_deg(sp.azimuth_deg),
                range_to_ratio(
                    sp.azimuth_deg,
                    MIN_SPATIAL_AZIMUTH_DEG,
                    MAX_SPATIAL_AZIMUTH_DEG,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.azimuth_deg = next_linear(
                        input,
                        next.azimuth_deg,
                        MIN_SPATIAL_AZIMUTH_DEG,
                        MAX_SPATIAL_AZIMUTH_DEG,
                        5.0,
                        0.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-width",
                "Width",
                format!("{}%", (sp.width * 100.0).round() as u32),
                range_to_ratio(sp.width, MIN_SPATIAL_WIDTH, MAX_SPATIAL_WIDTH),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.width = next_linear(
                        input,
                        next.width,
                        MIN_SPATIAL_WIDTH,
                        MAX_SPATIAL_WIDTH,
                        0.05,
                        1.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-depth",
                "Room Depth",
                format!("{}%", (sp.depth * 100.0).round() as u32),
                range_to_ratio(sp.depth, MIN_SPATIAL_DEPTH, MAX_SPATIAL_DEPTH),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.depth = next_linear(
                        input,
                        next.depth,
                        MIN_SPATIAL_DEPTH,
                        MAX_SPATIAL_DEPTH,
                        0.05,
                        0.30,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-xfeed",
                "Crossfeed",
                format!("{}%", (sp.crossfeed * 100.0).round() as u32),
                range_to_ratio(sp.crossfeed, MIN_SPATIAL_CROSSFEED, MAX_SPATIAL_CROSSFEED),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.crossfeed = next_linear(
                        input,
                        next.crossfeed,
                        MIN_SPATIAL_CROSSFEED,
                        MAX_SPATIAL_CROSSFEED,
                        0.05,
                        0.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-rate",
                "8D Speed",
                format!("{:.2} Hz", sp.orbit_rate_hz),
                range_to_ratio(
                    sp.orbit_rate_hz,
                    MIN_SPATIAL_ORBIT_RATE_HZ,
                    MAX_SPATIAL_ORBIT_RATE_HZ,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.orbit_rate_hz = next_linear(
                        input,
                        next.orbit_rate_hz,
                        MIN_SPATIAL_ORBIT_RATE_HZ,
                        MAX_SPATIAL_ORBIT_RATE_HZ,
                        0.05,
                        0.20,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Orbit8D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Orbit Pattern"),
                            )
                            .child(segmented_compact(
                                "eff-sp-pat",
                                vec![
                                    (
                                        "Clockwise".into(),
                                        sp.orbit_pattern == OrbitPattern::Clockwise,
                                        make_pattern(OrbitPattern::Clockwise),
                                    ),
                                    (
                                        "Counter-CW".into(),
                                        sp.orbit_pattern == OrbitPattern::CounterClockwise,
                                        make_pattern(OrbitPattern::CounterClockwise),
                                    ),
                                    (
                                        "Ping-Pong".into(),
                                        sp.orbit_pattern == OrbitPattern::PingPong,
                                        make_pattern(OrbitPattern::PingPong),
                                    ),
                                ],
                                p,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Bass Mono (<120 Hz)"),
                            )
                            .child(fx_switch(
                                "eff-sp-bass-mono",
                                sp.bass_mono,
                                "Bass mono",
                                p,
                                cx,
                                move |view, cx| {
                                    let mut next: SpatialConfig =
                                        view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                                    next.bass_mono = !next.bass_mono;
                                    view.set_channel_spatial(id, next, cx);
                                },
                            )),
                    ),
            );

        fx_card(p).child(header).child(preset_row).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(radar)
                        .child(div().text_size(px(10.5)).text_color(p.text_muted).child(
                            if mode == SpatialMode::Orbit8D {
                                "Click the ring to change room size"
                            } else {
                                "Drag to place the sound. Double-click to reset"
                            },
                        )),
                )
                .child(sliders_col),
        )
    }

    fn render_plugin_rack_card(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let catalog = self.plugin_catalog.as_deref().unwrap_or(&[]);

        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(PLUG, 16.0, p.accent))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Plugins"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.bg_elevated)
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_secondary)
                            .child(format!("{} installed", catalog.len())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button(
                            "eff-add-plug-toggle",
                            Some(PLUS),
                            if self.plugin_picker_open {
                                "Hide Browser"
                            } else {
                                "Add Plugin"
                            },
                            p,
                        )
                        .map(|d| fx_focus(d, p))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.plugin_picker_open = !view.plugin_picker_open;
                            if view.plugin_picker_open {
                                window.focus(&view.focus_handle, cx);
                                view.focus_text_field(TextFieldId::PluginSearch, cx);
                                if view.plugin_catalog.is_none() && !view.scanning_plugins {
                                    view.scan_plugins_async(cx);
                                }
                            } else {
                                view.blur_text_field(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "eff-scan-plugs",
                            Some(REFRESH),
                            if self.scanning_plugins {
                                "Scanning..."
                            } else {
                                "Scan Plugins"
                            },
                            p,
                        )
                        .map(|d| fx_focus(d, p))
                        .on_click(cx.listener(|view, _, _, cx| view.scan_plugins_async(cx))),
                    )
                    .child({
                        let ch_id = ch.id;
                        fx_focus(
                            button("eff-import-chain", Some(FOLDER), "Import Chain…", p),
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.pick_and_import_vst_chain(ch_id, cx)
                        }))
                    }),
            );

        // Ordered channel plugin chain
        let chain_section: gpui::AnyElement = if ch.plugins.is_empty() {
            div()
                .px(px(14.0))
                .py(px(16.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .text_size(px(TEXT_CONTROL))
                .text_color(p.text_muted)
                .child("No plugins on this channel yet. Add a VST3, VST2 or CLAP plugin, or import a chain from Wave Link, Cantabile or Light Host.")
                .into_any_element()
        } else {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, slot) in ch.plugins.iter().enumerate() {
                rows = rows.child(self.render_plugin_slot_row(id, idx, slot, p, cx));
            }
            rows.into_any_element()
        };

        // Gated scan skeleton (ONLY mounted while `scanning_plugins == true`)
        let scan_skeleton = self.scanning_plugins.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child("Looking for plugins…"),
                )
                .child(gated_skeleton_rows("vst", 4, self.scan_nonce, p))
        });

        // Searchable + Add Plugin picker
        let picker = (!self.scanning_plugins && self.plugin_picker_open)
            .then(|| self.render_plugin_picker(id, catalog, p, cx));

        fx_card(p)
            .child(header)
            .child(chain_section)
            .children(scan_skeleton)
            .children(picker)
    }

    fn render_plugin_slot_row(
        &self,
        ch_id: ChannelId,
        idx: usize,
        slot: &PluginSlotState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let slot_id = slot.slot_id;
        let drag_name = slot.name.clone();
        let drag_palette = *p;
        let drop_accent = p.accent;
        let hover_bg = p.bg_hover;
        div()
            .id(ElementId::Name(format!("plug-slot-{slot_id}").into()))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_grab()
            .on_drag(
                DragPluginSlot {
                    channel_id: ch_id,
                    slot_id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragPluginSlot>(move |style, dragged, _, _| {
                if dragged.channel_id == ch_id && dragged.slot_id != slot_id {
                    style.border_2().border_color(drop_accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragPluginSlot, _, cx| {
                if dragged.channel_id == ch_id {
                    view.reorder_channel_plugin_to(ch_id, dragged.slot_id, slot_id, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .opacity(0.5)
                    .child(icon(GRIP_VERTICAL, 13.0, p.text_muted)),
            )
            .child(
                div()
                    .w(px(18.0))
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child(format!("{}", idx + 1)),
            )
            .child(fx_switch(
                ElementId::Name(format!("plug-en-{slot_id}").into()),
                slot.enabled,
                slot.name.clone(),
                p,
                cx,
                move |view, cx| view.toggle_channel_plugin(ch_id, slot_id, cx),
            ))
            .child(format_pill(slot.format, p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if slot.enabled {
                        p.text_primary
                    } else {
                        p.text_muted
                    })
                    .child(slot.name.clone()),
            )
            .child(
                button(
                    ElementId::Name(format!("plug-ui-{slot_id}").into()),
                    Some(SLIDERS),
                    "Open UI",
                    p,
                )
                .map(|d| fx_focus(d, p))
                .h(px(26.0))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.open_plugin_editor(ch_id, slot_id, cx);
                })),
            )
            .child(
                danger_icon_button(
                    ElementId::Name(format!("plug-rm-{slot_id}").into()),
                    TRASH,
                    p.text_muted,
                    p,
                )
                .size(px(24.0))
                .aria_label(format!("Remove {}", slot.name))
                .map(|d| fx_focus(d, p))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.remove_channel_plugin(ch_id, slot_id, cx);
                })),
            )
    }

    fn render_plugin_picker(
        &self,
        ch_id: ChannelId,
        catalog: &[PluginDescriptor],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let filtered =
            filter_plugin_catalog(catalog, &self.plugin_search, self.plugin_format_filter);

        let mut filters = div().flex().items_center().gap(px(5.0));
        for (fmt, label) in PluginFormatFilter::ALL {
            filters = filters.child(
                toggle_pill(
                    ElementId::Name(format!("plug-flt-{fmt:?}").into()),
                    label,
                    self.plugin_format_filter == fmt,
                    p.accent,
                    p,
                )
                .map(|d| fx_focus(d, p))
                .aria_toggled((self.plugin_format_filter == fmt).into())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.plugin_format_filter = fmt;
                    cx.notify();
                })),
            );
        }

        let mut list = div()
            .id("eff-plugin-catalog")
            .w_full()
            .max_h(px(240.0))
            .overflow_y_scroll()
            .track_scroll(&self.plugin_catalog_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.plugin_catalog_scroll);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(4.0));

        if filtered.is_empty() {
            list = list.child(
                div()
                    .py(px(16.0))
                    .text_center()
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_muted)
                    .child(if catalog.is_empty() {
                        "No plugins found. Add their folder in Settings, then click Scan Plugins."
                    } else {
                        "No plugins match your search."
                    }),
            );
        } else {
            for (idx, desc) in filtered.into_iter().enumerate() {
                let plugin_clone = desc.clone();
                list = list.child(
                    div()
                        .id(ElementId::Name(format!("plug-cat-{idx}").into()))
                        .map(|d| fx_focus(d, p))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(p.bg_elevated)
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.add_channel_plugin(ch_id, plugin_clone.clone(), cx);
                        }))
                        .child(format_pill(desc.format, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(desc.name.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(160.0))
                                .truncate()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_muted)
                                .child(desc.vendor.clone()),
                        )
                        .child(icon(PLUS, 14.0, p.accent)),
                );
            }
        }

        div()
            .p(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_wrap()
                    .child(div().flex_1().min_w(px(192.0)).child(text_input(
                        "eff-plug-search",
                        TextFieldId::PluginSearch,
                        &self.plugin_search,
                        "Search by plugin or maker",
                        Some(SEARCH),
                        self.focused_field == Some(TextFieldId::PluginSearch),
                        p,
                        cx,
                    )))
                    .child(filters),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_graph_coordinates_and_nearest_band_map_accurately() {
        assert!((eq_freq_to_norm_x(20.0) - 0.0).abs() < 1e-6);
        assert!((eq_freq_to_norm_x(20_000.0) - 1.0).abs() < 1e-6);
        assert!((eq_db_to_norm_y(0.0) - 0.5).abs() < 1e-6);
        assert!((eq_db_to_norm_y(18.0) - 0.0).abs() < 1e-6);
        assert!((eq_db_to_norm_y(-18.0) - 1.0).abs() < 1e-6);

        let (f, g) = eq_point_to_freq_gain(200.0, 100.0, 400.0, 200.0);
        assert!((f - 632.0).abs() <= 2.0);
        assert!((g - 0.0).abs() < 1e-4);

        let eq = QuickEqPreset::PodcastWarm.to_eq_config();
        assert!(eq.enabled && eq.high_pass.enabled);
        assert!(QuickEqPreset::FpsFootsteps.to_eq_config().enabled);
        assert!(EFFECTS_VOICE_PRESETS
            .iter()
            .any(|(p, _)| *p == VoicePreset::StudioAutoLevel));
        assert!(EFFECTS_VOICE_PRESETS
            .iter()
            .any(|(p, _)| *p == VoicePreset::GamingComms));
        let idx = nearest_eq_band(&eq, eq_freq_to_norm_x(14_000.0), eq_db_to_norm_y(0.0));
        assert_eq!(idx, 7);
    }

    #[test]
    fn plugin_catalog_filter_matches_vendor_name_and_format() {
        let catalog = vec![
            PluginDescriptor {
                id: "1".into(),
                name: "Elgato EQ".into(),
                vendor: "Corsair / Elgato".into(),
                format: PluginFormat::Vst3,
                path: "a.vst3".into(),
            },
            PluginDescriptor {
                id: "2".into(),
                name: "ReaComp".into(),
                vendor: "Cockos".into(),
                format: PluginFormat::Vst2,
                path: "b.dll".into(),
            },
            PluginDescriptor {
                id: "3".into(),
                name: "MONOCORE Gate".into(),
                vendor: "MuseFX".into(),
                format: PluginFormat::Clap,
                path: "c.clap".into(),
            },
        ];
        assert_eq!(
            filter_plugin_catalog(&catalog, "elgato", PluginFormatFilter::All).len(),
            1
        );
        assert_eq!(
            filter_plugin_catalog(&catalog, "", PluginFormatFilter::Clap)[0].name,
            "MONOCORE Gate"
        );
        assert!(filter_plugin_catalog(&catalog, "musefx", PluginFormatFilter::Vst3).is_empty());
    }

    #[test]
    fn spatial_radar_maps_cardinal_directions_and_roundtrips() {
        let (az_front, depth_front) =
            spatial_radar_point_to_azimuth_depth(108.0, 20.0, 216.0, 216.0);
        assert!((az_front - 0.0).abs() <= 1.0);
        assert!(depth_front > 0.9);

        let (az_right, _) = spatial_radar_point_to_azimuth_depth(196.0, 108.0, 216.0, 216.0);
        assert!((az_right - 90.0).abs() <= 1.0);

        let (az_left, _) = spatial_radar_point_to_azimuth_depth(20.0, 108.0, 216.0, 216.0);
        assert!((az_left + 90.0).abs() <= 1.0);

        let (az_back, _) = spatial_radar_point_to_azimuth_depth(108.0, 196.0, 216.0, 216.0);
        assert!((az_back.abs() - 180.0).abs() <= 1.0);

        let (nx, ny) = spatial_azimuth_depth_to_radar_norm(90.0, 1.0);
        assert!((nx - (0.5 + SPATIAL_OUTER_RING_FRAC)).abs() < 1e-4);
        assert!((ny - 0.5).abs() < 1e-4);

        assert_eq!(format_azimuth_deg(0.0), "0° Front");
        assert_eq!(format_azimuth_deg(45.0), "+45° R");
        assert_eq!(format_azimuth_deg(-90.0), "-90° L");
        assert_eq!(format_azimuth_deg(180.0), "180° Back");
    }

    #[test]
    fn enhancer_toggles_clear_bypass_and_avoid_audio_enhancer_noop() {
        let mut dsp = DspChainConfig {
            dsp_bypass: true,
            ..DspChainConfig::default()
        };
        assert!(is_audio_enhancer_neutral(&dsp.audio_enhancer));
        assert!(audio_enhancer_preset_pill_active(
            &dsp.audio_enhancer,
            AudioEnhancerPreset::Off
        ));

        // Toggling Audio Enhancer ON from neutral Off activates MusicClarity and clears bypass.
        toggle_audio_enhancer_enabled(&mut dsp);
        assert!(dsp.audio_enhancer.enabled);
        assert_eq!(dsp.audio_enhancer.preset, AudioEnhancerPreset::MusicClarity);
        assert!(!is_audio_enhancer_neutral(&dsp.audio_enhancer));
        assert!(!dsp.dsp_bypass);
        assert!(!audio_enhancer_preset_pill_active(
            &dsp.audio_enhancer,
            AudioEnhancerPreset::Off
        ));
        assert!(audio_enhancer_preset_pill_active(
            &dsp.audio_enhancer,
            AudioEnhancerPreset::MusicClarity
        ));

        // Toggling OFF highlights the Off pill while remembering the user's preset.
        toggle_audio_enhancer_enabled(&mut dsp);
        assert!(!dsp.audio_enhancer.enabled);
        assert_eq!(dsp.audio_enhancer.preset, AudioEnhancerPreset::MusicClarity);
        assert!(audio_enhancer_preset_pill_active(
            &dsp.audio_enhancer,
            AudioEnhancerPreset::Off
        ));
        assert!(!audio_enhancer_preset_pill_active(
            &dsp.audio_enhancer,
            AudioEnhancerPreset::MusicClarity
        ));

        // Re-enabling preserves custom slider settings and clears bypass.
        dsp.audio_enhancer.preset = AudioEnhancerPreset::Custom;
        dsp.audio_enhancer.bass_boost = 0.7;
        dsp.dsp_bypass = true;
        toggle_audio_enhancer_enabled(&mut dsp);
        assert!(dsp.audio_enhancer.enabled);
        assert_eq!(dsp.audio_enhancer.preset, AudioEnhancerPreset::Custom);
        assert!((dsp.audio_enhancer.bass_boost - 0.7).abs() < 1e-6);
        assert!(!dsp.dsp_bypass);
        for preset in AudioEnhancerPreset::ALL {
            assert!(!audio_enhancer_preset_pill_active(
                &dsp.audio_enhancer,
                preset
            ));
        }

        // Neutral Custom Audio Enhancer also seeds MusicClarity instead of becoming a no-op.
        dsp.audio_enhancer = AudioEnhancerConfig {
            preset: AudioEnhancerPreset::Custom,
            ..AudioEnhancerConfig::default()
        };
        assert!(is_audio_enhancer_neutral(&dsp.audio_enhancer));
        dsp.dsp_bypass = true;
        set_audio_enhancer_enabled(&mut dsp, true);
        assert!(dsp.audio_enhancer.enabled);
        assert_eq!(dsp.audio_enhancer.preset, AudioEnhancerPreset::MusicClarity);
        assert!(!is_audio_enhancer_neutral(&dsp.audio_enhancer));
        assert!(!dsp.dsp_bypass);

        // Preset clicks clear bypass for active presets, and preserve bypass when clicking Off.
        dsp.dsp_bypass = true;
        apply_audio_enhancer_preset(&mut dsp, AudioEnhancerPreset::Off);
        assert!(!dsp.audio_enhancer.enabled);
        assert!(dsp.dsp_bypass);

        apply_audio_enhancer_preset(&mut dsp, AudioEnhancerPreset::WarmBass);
        assert!(dsp.audio_enhancer.enabled);
        assert_eq!(dsp.audio_enhancer.preset, AudioEnhancerPreset::WarmBass);
        assert!(!dsp.dsp_bypass);

        // Voice Enhancer seeds gentle broadcast defaults when enabled from neutral all-zero state.
        assert!(is_voice_enhancer_neutral(&dsp.voice_enhancer));
        dsp.dsp_bypass = true;
        toggle_voice_enhancer_enabled(&mut dsp);
        assert!(dsp.voice_enhancer.enabled && !dsp.dsp_bypass);
        assert!(!is_voice_enhancer_neutral(&dsp.voice_enhancer));
        assert!((dsp.voice_enhancer.plosive_reduction - 0.45).abs() < 1e-6);
        assert!((dsp.voice_enhancer.breath_control - 0.30).abs() < 1e-6);
        assert!((dsp.voice_enhancer.warmth - 0.25).abs() < 1e-6);
        assert!((dsp.voice_enhancer.presence - 0.30).abs() < 1e-6);

        // Toggling OFF preserves settings and keeps dsp_bypass untouched.
        dsp.dsp_bypass = true;
        toggle_voice_enhancer_enabled(&mut dsp);
        assert!(!dsp.voice_enhancer.enabled && dsp.dsp_bypass);
        assert!((dsp.voice_enhancer.plosive_reduction - 0.45).abs() < 1e-6);

        // Re-enabling preserves non-neutral custom Voice Enhancer settings.
        dsp.voice_enhancer.warmth = 0.8;
        set_voice_enhancer_enabled(&mut dsp, true);
        assert!(dsp.voice_enhancer.enabled && !dsp.dsp_bypass);
        assert!((dsp.voice_enhancer.warmth - 0.8).abs() < 1e-6);

        toggle_auto_gain_enabled(&mut dsp);
        assert!(dsp.auto_gain.enabled && !dsp.dsp_bypass);
        dsp.dsp_bypass = true;
        toggle_sidechain_duck_enabled(&mut dsp);
        assert!(dsp.sidechain_duck.enabled && !dsp.dsp_bypass);
    }

    #[test]
    fn eq_coordinates_are_continuous_invertible_and_clamped() {
        let (w, h) = (960.0_f32, 186.0_f32);
        // Sub-pixel / 1px steps near 20 Hz and vertically must move continuously (no 3px/7px stair-steps).
        let (f0, g0) = eq_point_to_freq_gain(1.0, 93.0, w, h);
        let (f1, g1) = eq_point_to_freq_gain(2.0, 92.0, w, h);
        assert!(f1 > f0 && (f1 - f0) < 0.5, "f0={f0} f1={f1}");
        assert!(g1 > g0 && (g1 - g0) < 0.25, "g0={g0} g1={g1}");

        // Exact round-trip across interior points.
        for &(rx, ry) in &[
            (0.0_f32, 0.0_f32),
            (18.5, 14.25),
            (480.0, 93.0),
            (725.5, 151.75),
            (w, h),
        ] {
            let (freq, db) = eq_point_to_freq_gain(rx, ry, w, h);
            let back_x = eq_freq_to_norm_x(freq) * w;
            let back_y = eq_db_to_norm_y(db) * h;
            assert!((back_x - rx).abs() < 1e-2, "rx={rx} back_x={back_x}");
            assert!((back_y - ry).abs() < 1e-2, "ry={ry} back_y={back_y}");
        }

        // Clamping beyond bounds and safe fallbacks for degenerate/non-finite inputs.
        assert_eq!(
            eq_point_to_freq_gain(-250.0, -100.0, w, h),
            (MIN_EQ_FREQ_HZ, EQ_MAX_DB)
        );
        assert_eq!(
            eq_point_to_freq_gain(w + 400.0, h + 300.0, w, h),
            (MAX_EQ_FREQ_HZ, EQ_MIN_DB)
        );
        assert_eq!(eq_point_to_freq_gain(f32::NAN, 50.0, w, h), (1_000.0, 0.0));
        assert_eq!(eq_point_to_freq_gain(50.0, 50.0, 0.0, h), (1_000.0, 0.0));
        assert!((eq_db_to_norm_y(f32::NAN) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn eq_pixel_hit_test_avoids_aspect_distortion_and_respects_selected_z_order() {
        let mut eq = EqConfig::default();
        let (w, h) = (960.0_f32, 186.0_f32);
        // Band 2 at 1 kHz, 0 dB; Band 3 nearby horizontally at 1.25 kHz, 0 dB.
        eq.bands[2].freq_hz = 1_000.0;
        eq.bands[2].gain_db = 0.0;
        eq.bands[3].freq_hz = 1_250.0;
        eq.bands[3].gain_db = 0.0;

        let (b2x, b2y) = eq_graph::eq_band_center_px(&eq.bands[2], w, h);
        // 16px directly above Band 2: closer in true pixels to Band 2 than Band 3 (~31px right),
        // even though normalized dy (16/186=0.086) > normalized dx (~31/960=0.032).
        let hit = eq_graph::pick_eq_band_in_pixels(&eq, 0, b2x, b2y - 16.0, w, h);
        assert_eq!(
            hit,
            eq_graph::EqBandHit::Handle {
                idx: 2,
                grab_offset_px: (0.0, 16.0),
            }
        );

        // When Band 5 and Band 2 are stacked at the exact same point and Band 5 is selected
        // (rendered on top), clicking directly on the stack MUST grab Band 5, not Band 2.
        eq.bands[5].freq_hz = 1_000.0;
        eq.bands[5].gain_db = 0.0;
        let stacked_hit = eq_graph::pick_eq_band_in_pixels(&eq, 5, b2x + 3.0, b2y - 2.0, w, h);
        assert_eq!(
            stacked_hit,
            eq_graph::EqBandHit::Handle {
                idx: 5,
                grab_offset_px: (-3.0, 2.0),
            }
        );
    }

    #[test]
    fn eq_drag_preserves_grab_offset_prevents_band_swap_tracks_resize_and_coalesces_audio() {
        let ch = ChannelId(uuid::Uuid::new_v4());
        let mut eq = EqConfig::default();
        eq.bands[2].freq_hz = 500.0;
        eq.bands[2].gain_db = 2.0;
        eq.bands[3].freq_hz = 1_000.0;
        eq.bands[3].gain_db = 2.0;
        eq.bands[4].freq_hz = 2_000.0;
        eq.bands[4].gain_db = 2.0;

        let plot = eq_graph::EqPlotRect {
            origin_x: 40.0,
            origin_y: 120.0,
            width: 800.0,
            height: 186.0,
        };
        let (b2x, b2y) = eq_graph::eq_band_center_px(&eq.bands[2], plot.width, plot.height);
        // Press 7px right and 5px below Band 2's center.
        let press = (plot.origin_x + b2x + 7.0, plot.origin_y + b2y + 5.0);
        let (mut drag, changed_on_press) = eq_graph::EqDragSession::begin(ch, eq, 2, press, plot);

        // Zero jump on press: handle does not move until drag slop is exceeded.
        assert!(!changed_on_press);
        assert_eq!(drag.band_idx, 2);
        assert!(!drag.dirty);
        assert!(drag.commit_band().is_none());
        assert!((drag.grab_offset_px.0 + 7.0).abs() < 1e-4);
        assert!((drag.grab_offset_px.1 + 5.0).abs() < 1e-4);

        // Sub-slop 1px jitter does not dirty or shift the handle (keeps click/dblclick clean).
        assert!(!drag.move_pointer((press.0 + 1.0, press.1), plot));
        assert!(!drag.dirty);

        // Drag Band 2 all the way across Band 3 (1 kHz) and Band 4 (2 kHz) to 4 kHz, +6 dB.
        let target_x = eq_freq_to_norm_x(4_000.0) * plot.width;
        let target_y = eq_db_to_norm_y(6.0) * plot.height;
        // Pointer is still offset by (+7, +5) relative to the desired handle center.
        for step in 1..=20 {
            let t = step as f32 / 20.0;
            let px_x = plot.origin_x + b2x + (target_x - b2x) * t + 7.0;
            let px_y = plot.origin_y + b2y + (target_y - b2y) * t + 5.0;
            assert!(drag.move_pointer((px_x, px_y), plot));
        }

        // Still locked to Band 2 (no swapping on crossing Band 3 & Band 4!).
        assert_eq!(drag.band_idx, 2);
        assert!((drag.preview_eq.bands[2].freq_hz - 4_000.0).abs() < 2.0);
        assert!((drag.preview_eq.bands[2].gain_db - 6.0).abs() < 0.05);
        // Band 3 & Band 4 untouched.
        assert!((drag.preview_eq.bands[3].freq_hz - 1_000.0).abs() < 1e-4);
        assert!((drag.preview_eq.bands[4].freq_hz - 2_000.0).abs() < 1e-4);

        // 20 rapid moves coalesce into ONE VSync audio flush carrying the newest position.
        let flushed = drag.take_audio_flush().expect("one coalesced flush");
        assert_eq!(flushed.0, ch);
        assert_eq!(flushed.1, 2);
        assert!((flushed.2.freq_hz - 4_000.0).abs() < 2.0);
        assert!(drag.take_audio_flush().is_none());

        // Mid-drag resize / scroll updates live plot bounds accurately (no stale bounds!).
        let resized = eq_graph::EqPlotRect {
            origin_x: 80.0,
            origin_y: 160.0,
            width: 500.0,
            height: 186.0,
        };
        let mid_x = resized.origin_x + resized.width * 0.5 + 7.0;
        let mid_y = resized.origin_y + resized.height * 0.5 + 5.0;
        assert!(drag.move_pointer((mid_x, mid_y), resized));
        assert!((drag.preview_eq.bands[2].freq_hz - 632.45).abs() < 1.0);
        assert!(drag.preview_eq.bands[2].gain_db.abs() < 0.05);

        // Drag far outside window -> clamps cleanly to [20 Hz, +18 dB].
        assert!(drag.move_pointer((-500.0, -500.0), resized));
        assert_eq!(drag.preview_eq.bands[2].freq_hz, MIN_EQ_FREQ_HZ);
        assert_eq!(drag.preview_eq.bands[2].gain_db, EQ_MAX_DB);

        // Overlay prevents stale async service snapshots from rubber-banding the dragged band,
        // while preserving concurrent edits to other bands.
        let mut stale = eq;
        stale.bands[0].gain_db = -5.0;
        let overlaid = drag.overlay_onto(stale);
        assert_eq!(overlaid.bands[2].freq_hz, MIN_EQ_FREQ_HZ);
        assert_eq!(overlaid.bands[2].gain_db, EQ_MAX_DB);
        assert_eq!(overlaid.bands[0].gain_db, -5.0);

        // Capture-loss + re-entry (`!left_button_held`) triggers ReleaseAndCommit with final value.
        assert_eq!(
            eq_graph::classify_eq_mouse_move(true, false),
            eq_graph::EqMoveAction::ReleaseAndCommit
        );
        assert_eq!(
            eq_graph::classify_eq_mouse_move(true, true),
            eq_graph::EqMoveAction::UpdateDrag
        );
        assert_eq!(
            eq_graph::classify_eq_mouse_move(false, false),
            eq_graph::EqMoveAction::UpdateHover
        );
        let committed = drag.commit_band().expect("final value committed");
        assert_eq!(committed.1, 2);
        assert_eq!(committed.2.freq_hz, MIN_EQ_FREQ_HZ);
        assert_eq!(committed.2.gain_db, EQ_MAX_DB);
    }

    #[test]
    fn eq_keyboard_nudges_and_fast_curve_sampling_match_dsp() {
        assert_eq!(
            eq_graph::map_eq_key("left", false, false),
            Some(eq_graph::EqKeyAction::NudgeFreqNorm(-0.015))
        );
        assert_eq!(
            eq_graph::map_eq_key("up", true, false),
            Some(eq_graph::EqKeyAction::NudgeGainDb(0.1))
        );
        assert_eq!(
            eq_graph::map_eq_key("3", false, false),
            Some(eq_graph::EqKeyAction::SelectBand(2))
        );
        assert_eq!(
            eq_graph::map_eq_key("escape", false, false),
            Some(eq_graph::EqKeyAction::CancelOrBlur)
        );
        // Ctrl/Alt/Meta combos and non-EQ shortcuts bubble up untouched.
        assert_eq!(eq_graph::map_eq_key("left", false, true), None);
        assert_eq!(eq_graph::map_eq_key("m", false, false), None);

        let mut eq = EqConfig::default();
        assert!(eq_graph::apply_eq_key_nudge(
            &mut eq,
            2,
            eq_graph::EqKeyAction::NudgeGainDb(0.5)
        ));
        assert!(eq.enabled && eq.bands[2].enabled);
        assert!((eq.bands[2].gain_db - 0.5).abs() < 1e-5);
        assert!(eq_graph::apply_eq_key_nudge(
            &mut eq,
            2,
            eq_graph::EqKeyAction::ResetGain
        ));
        assert!((eq.bands[2].gain_db - 0.0).abs() < 1e-5);

        // Precomputed curve sampler must match `evaluate_eq_response_db` across all points.
        let preset_eq = QuickEqPreset::PodcastWarm.to_eq_config();
        let sampled = eq_graph::sample_eq_curve_db(&preset_eq, 48_000);
        let denom = (EQ_CURVE_POINTS - 1) as f32;
        for (i, &db) in sampled.iter().enumerate() {
            let hz = eq_graph::eq_norm_x_to_freq(i as f32 / denom);
            let expected = evaluate_eq_response_db(&preset_eq, 48_000, hz);
            assert!(
                (db - expected).abs() < 1e-4,
                "i={i} hz={hz} sampled={db} expected={expected}"
            );
        }

        assert!(eq_graph::hud_on_left(0.8, 0.2));
        assert!(!eq_graph::hud_on_left(0.3, 0.2));
        assert!(!eq_graph::hud_on_left(0.8, 0.7));
        assert_eq!(eq_graph::format_eq_hz(60.5), "60.5 Hz");
        assert_eq!(eq_graph::format_eq_hz(250.0), "250 Hz");
        assert_eq!(eq_graph::format_eq_hz(1_250.0), "1.25 kHz");
        assert_eq!(eq_graph::format_eq_hz(14_000.0), "14.0 kHz");
    }

    #[test]
    fn eq_empty_canvas_click_cancel_and_degenerate_bounds_behave_safely() {
        let ch = ChannelId(uuid::Uuid::new_v4());
        let mut eq = EqConfig::default();
        // Band 0 pushed past graph display edge (+22 dB from slider) still grabs safely at top edge.
        eq.bands[0].freq_hz = 60.0;
        eq.bands[0].gain_db = 22.0;

        let plot = eq_graph::EqPlotRect {
            origin_x: 12.0,
            origin_y: 12.0,
            width: 900.0,
            height: 186.0,
        };

        // Empty-canvas click far from every handle places nearest band immediately with zero offset.
        let click_x = plot.origin_x + eq_freq_to_norm_x(1_000.0) * plot.width;
        let click_y = plot.origin_y + eq_db_to_norm_y(-12.0) * plot.height;
        let (mut drag, changed) =
            eq_graph::EqDragSession::begin(ch, eq, 0, (click_x, click_y), plot);
        assert!(changed);
        assert!(drag.engaged && drag.dirty && drag.audio_dirty);
        assert_eq!(drag.grab_offset_px, (0.0, 0.0));
        assert!((drag.preview_eq.bands[drag.band_idx].freq_hz - 1_000.0).abs() < 2.0);
        assert!((drag.preview_eq.bands[drag.band_idx].gain_db + 12.0).abs() < 0.05);
        // Immediate release without moving still commits the placed coordinates.
        assert!(drag.commit_band().is_some());
        // Original start_eq remains intact for Escape-cancel restoration.
        assert!((drag.start_eq.bands[drag.band_idx].gain_db - 0.0).abs() < 1e-6);

        // Non-finite pointer move is ignored safely.
        assert!(!drag.move_pointer((f32::NAN, click_y), plot));

        // Degenerate / zero-sized plot falls back cleanly without panicking.
        let hit = eq_graph::pick_eq_band_in_pixels(&eq, 0, 10.0, 10.0, 0.0, 0.0);
        assert!(hit.band_idx() < EQ_BAND_COUNT);
        let tiny_rect = eq_graph::EqPlotRect::from_outer_bounds(gpui::bounds(
            point(px(0.0), px(0.0)),
            size(px(0.0), px(0.0)),
        ));
        assert!(tiny_rect.width >= 1.0 && tiny_rect.height >= 1.0);
    }
}
