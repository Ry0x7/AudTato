//! Interactive 8-band parametric EQ graph element & local GPUI gesture controller.
//!
//! Owns persistent per-element interaction state (`FocusHandle`, live `plot_rect`,
//! hover state, and `EqDragSession`) via `Window::with_element_state` so drags stay
//! 1:1 with stable grab offset, zero band swapping, VSync-coalesced live audio pushes,
//! reliable outside/re-entry/focus-loss release with final `MixerService` commit, and
//! keyboard nudging — with zero timers, zero polling, and zero `MixerView` struct churn.

use std::sync::Arc;

use gpui::{
    bounds, canvas, div, fill, point, prelude::*, px, size, AnyElement, App, AvailableSpace,
    Bounds, Context, CursorStyle, DispatchPhase, Element, ElementId, Entity, FocusHandle,
    FontWeight, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, ScrollDelta, ScrollEvent, Size, Style, WeakEntity, Window,
};

use crate::domain::models::{
    ChannelId, EqBandKind, EqConfig, ParametricEqBand, EQ_BAND_COUNT, MAX_EQ_FREQ_HZ, MAX_EQ_Q,
    MIN_EQ_FREQ_HZ, MIN_EQ_Q,
};
use crate::domain::ports::AudioBackend;
use crate::domain::validation::validate_eq;
use crate::dsp::BiquadCoefficients;
use crate::ui::components::controls::slider_wheel_step;
use crate::ui::components::live_meters::LiveSpectrumView;
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY};
use crate::ui::model::format_db;
use crate::ui::state::MixerView;

use super::{
    eq_db_to_norm_y, eq_freq_to_norm_x, eq_point_to_freq_gain, evaluate_eq_response_db, ink_on,
    nearest_eq_band, ratio_to_hz, Point, EQ_CURVE_POINTS, EQ_GRID_DB, EQ_GRID_HZ, EQ_MAX_DB,
    EQ_MIN_DB,
};

pub(crate) const EQ_GRAPH_HEIGHT_PX: f32 = 210.0;
pub(crate) const EQ_PLOT_PAD_X: f32 = 12.0;
pub(crate) const EQ_PLOT_PAD_Y: f32 = 12.0;

/// Comfortable pointer grab radius around each band handle (44px diameter).
pub(crate) const EQ_HANDLE_HIT_RADIUS_PX: f32 = 22.0;
/// Direct hit radius matching the drawn selected handle; gives the top-most selected band
/// z-order priority when handles overlap or sit stacked on the exact same point.
pub(crate) const EQ_HANDLE_DIRECT_RADIUS_PX: f32 = 11.0;
/// Tiny drag activation slop on handle presses so clicking to select or double-clicking to
/// reset never introduces 1px accidental drift; once exceeded, tracking is strictly 1:1.
pub(crate) const EQ_DRAG_SLOP_PX: f32 = 2.0;

/// Continuous inverse of [`eq_freq_to_norm_x`] without integer Hz stair-stepping.
#[inline]
pub(crate) fn eq_norm_x_to_freq(norm_x: f32) -> f32 {
    if !norm_x.is_finite() {
        return 1_000.0;
    }
    let r = norm_x.clamp(0.0, 1.0);
    if r <= 0.0 || r >= 1.0 {
        return ratio_to_hz(r, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ);
    }
    (MIN_EQ_FREQ_HZ.ln() + r * (MAX_EQ_FREQ_HZ.ln() - MIN_EQ_FREQ_HZ.ln()))
        .exp()
        .clamp(MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ)
}

/// Continuous inverse of [`eq_db_to_norm_y`] without coarse 0.5 dB stair-stepping.
#[inline]
pub(crate) fn eq_norm_y_to_db(norm_y: f32) -> f32 {
    if !norm_y.is_finite() {
        return 0.0;
    }
    let ry = norm_y.clamp(0.0, 1.0);
    (EQ_MAX_DB - ry * (EQ_MAX_DB - EQ_MIN_DB)).clamp(EQ_MIN_DB, EQ_MAX_DB)
}

/// Exact pixel center of a band handle inside a `w × h` plot rect.
#[inline]
pub(crate) fn eq_band_center_px(band: &ParametricEqBand, w: f32, h: f32) -> (f32, f32) {
    (
        eq_freq_to_norm_x(band.freq_hz) * w.max(1.0),
        eq_db_to_norm_y(band.gain_db) * h.max(1.0),
    )
}

/// Readable live frequency label with fine sub-kHz/kHz resolution for smooth drag feedback.
pub(crate) fn format_eq_hz(hz: f32) -> String {
    if !hz.is_finite() {
        return "1.00 kHz".to_owned();
    }
    if hz >= 10_000.0 {
        format!("{:.1} kHz", hz / 1_000.0)
    } else if hz >= 1_000.0 {
        format!("{:.2} kHz", hz / 1_000.0)
    } else if hz >= 100.0 {
        format!("{hz:.0} Hz")
    } else {
        format!("{hz:.1} Hz")
    }
}

/// Flips the live HUD pill to top-left whenever the active handle enters the top-right quadrant.
#[inline]
pub(crate) fn hud_on_left(active_norm_x: f32, active_norm_y: f32) -> bool {
    active_norm_x > 0.56 && active_norm_y < 0.44
}

/// Result of pixel-space hit-testing on the EQ plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum EqBandHit {
    /// Pointer landed within [`EQ_HANDLE_HIT_RADIUS_PX`] of a handle; carries stable pixel offset.
    Handle {
        idx: usize,
        grab_offset_px: (f32, f32),
    },
    /// Pointer landed in open plot space; picks the pixel-nearest band.
    EmptyCanvas { nearest_idx: usize },
}

impl EqBandHit {
    pub(crate) const fn band_idx(self) -> usize {
        match self {
            Self::Handle { idx, .. } => idx,
            Self::EmptyCanvas { nearest_idx } => nearest_idx,
        }
    }
}

/// True pixel-space hit-test avoiding the ~4.7:1 normalized aspect distortion and respecting
/// visual z-order (the currently selected handle painted on top wins overlaps/ties).
pub(crate) fn pick_eq_band_in_pixels(
    eq: &EqConfig,
    selected_band: usize,
    rel_x: f32,
    rel_y: f32,
    w: f32,
    h: f32,
) -> EqBandHit {
    let sel = selected_band.min(EQ_BAND_COUNT - 1);
    if !(w > 1.0 && h > 1.0) {
        return EqBandHit::EmptyCanvas {
            nearest_idx: nearest_eq_band(eq, 0.5, 0.5),
        };
    }
    if !rel_x.is_finite() || !rel_y.is_finite() {
        return EqBandHit::EmptyCanvas { nearest_idx: sel };
    }

    // Selected handle renders last (on top), so clicking directly on it always grabs it even when
    // another band is stacked underneath at the exact same frequency and gain.
    let (sel_x, sel_y) = eq_band_center_px(&eq.bands[sel], w, h);
    let sel_dx = sel_x - rel_x;
    let sel_dy = sel_y - rel_y;
    let sel_d2 = sel_dx * sel_dx + sel_dy * sel_dy;
    if sel_d2 <= EQ_HANDLE_DIRECT_RADIUS_PX * EQ_HANDLE_DIRECT_RADIUS_PX {
        return EqBandHit::Handle {
            idx: sel,
            grab_offset_px: (sel_dx, sel_dy),
        };
    }

    let hit_r2 = EQ_HANDLE_HIT_RADIUS_PX * EQ_HANDLE_HIT_RADIUS_PX;
    let mut best_hit: Option<(usize, f32, (f32, f32))> = None;
    let mut best_any: (usize, f32) = (sel, f32::INFINITY);

    for (idx, band) in eq.bands.iter().enumerate() {
        let (bx, by) = eq_band_center_px(band, w, h);
        let dx = bx - rel_x;
        let dy = by - rel_y;
        let d2 = dx * dx + dy * dy;

        let beats_any = d2 + 0.25 < best_any.1
            || ((d2 - best_any.1).abs() <= 0.25
                && (idx == sel || (best_any.0 != sel && idx > best_any.0)));
        if beats_any {
            best_any = (idx, d2);
        }

        if d2 <= hit_r2 {
            let beats_hit = match best_hit {
                None => true,
                Some((prev_idx, prev_d2, _)) => {
                    d2 + 0.25 < prev_d2
                        || ((d2 - prev_d2).abs() <= 0.25
                            && (idx == sel || (prev_idx != sel && idx > prev_idx)))
                }
            };
            if beats_hit {
                best_hit = Some((idx, d2, (dx, dy)));
            }
        }
    }

    if let Some((idx, _, grab_offset_px)) = best_hit {
        EqBandHit::Handle {
            idx,
            grab_offset_px,
        }
    } else {
        EqBandHit::EmptyCanvas {
            nearest_idx: best_any.0,
        }
    }
}

/// Returns `Some(idx)` iff the pointer is within handle hit radius of band `idx`.
pub(crate) fn hovered_eq_band_in_pixels(
    eq: &EqConfig,
    selected_band: usize,
    rel_x: f32,
    rel_y: f32,
    w: f32,
    h: f32,
) -> Option<usize> {
    match pick_eq_band_in_pixels(eq, selected_band, rel_x, rel_y, w, h) {
        EqBandHit::Handle { idx, .. } => Some(idx),
        EqBandHit::EmptyCanvas { .. } => None,
    }
}

/// Active inner plot rectangle in window pixels, refreshed on every GPUI `prepaint` so resizes
/// and scroll offsets immediately update pointer mapping with zero stale closures.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct EqPlotRect {
    pub origin_x: f32,
    pub origin_y: f32,
    pub width: f32,
    pub height: f32,
}

impl EqPlotRect {
    pub(crate) fn from_outer_bounds(b: Bounds<Pixels>) -> Self {
        let outer_w = f32::from(b.size.width);
        let outer_h = f32::from(b.size.height);
        let pad_x = EQ_PLOT_PAD_X.min((outer_w * 0.25).max(0.0));
        let pad_y = EQ_PLOT_PAD_Y.min((outer_h * 0.25).max(0.0));
        Self {
            origin_x: f32::from(b.origin.x) + pad_x,
            origin_y: f32::from(b.origin.y) + pad_y,
            width: (outer_w - pad_x * 2.0).max(1.0),
            height: (outer_h - pad_y * 2.0).max(1.0),
        }
    }
}

/// Pure, deterministic drag state machine for one grabbed EQ handle.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EqDragSession {
    pub channel_id: ChannelId,
    pub band_idx: usize,
    pub press_pos_px: (f32, f32),
    pub grab_offset_px: (f32, f32),
    pub engaged: bool,
    pub dirty: bool,
    pub audio_dirty: bool,
    pub start_eq: EqConfig,
    pub preview_eq: EqConfig,
}

impl EqDragSession {
    /// Starts a drag session from a left-button press. Handle hits preserve exact grab offset
    /// without moving the band until drag slop is crossed; empty-canvas clicks place the nearest
    /// band immediately at the pointer with zero grab offset.
    pub(crate) fn begin(
        channel_id: ChannelId,
        eq: EqConfig,
        selected_band: usize,
        pointer_px: (f32, f32),
        plot: EqPlotRect,
    ) -> (Self, bool) {
        let rel_x = pointer_px.0 - plot.origin_x;
        let rel_y = pointer_px.1 - plot.origin_y;
        match pick_eq_band_in_pixels(&eq, selected_band, rel_x, rel_y, plot.width, plot.height) {
            EqBandHit::Handle {
                idx,
                grab_offset_px,
            } => (
                Self {
                    channel_id,
                    band_idx: idx,
                    press_pos_px: pointer_px,
                    grab_offset_px,
                    engaged: false,
                    dirty: false,
                    audio_dirty: false,
                    start_eq: eq,
                    preview_eq: eq,
                },
                false,
            ),
            EqBandHit::EmptyCanvas { nearest_idx } => {
                let (freq, gain) = eq_point_to_freq_gain(rel_x, rel_y, plot.width, plot.height);
                let mut preview_eq = eq;
                preview_eq.enabled = true;
                preview_eq.bands[nearest_idx].enabled = true;
                preview_eq.bands[nearest_idx].freq_hz = freq;
                preview_eq.bands[nearest_idx].gain_db = gain;
                (
                    Self {
                        channel_id,
                        band_idx: nearest_idx,
                        press_pos_px: pointer_px,
                        grab_offset_px: (0.0, 0.0),
                        engaged: true,
                        dirty: true,
                        audio_dirty: true,
                        start_eq: eq,
                        preview_eq,
                    },
                    true,
                )
            }
        }
    }

    /// Advances the grabbed handle using the latest pointer position and live `plot` rect.
    /// Never swaps `band_idx` even when crossing directly over other bands.
    pub(crate) fn move_pointer(&mut self, pointer_px: (f32, f32), plot: EqPlotRect) -> bool {
        if !pointer_px.0.is_finite() || !pointer_px.1.is_finite() {
            return false;
        }
        if !self.engaged {
            let dx = pointer_px.0 - self.press_pos_px.0;
            let dy = pointer_px.1 - self.press_pos_px.1;
            if dx * dx + dy * dy < EQ_DRAG_SLOP_PX * EQ_DRAG_SLOP_PX {
                return false;
            }
            self.engaged = true;
        }

        let target_x = (pointer_px.0 - plot.origin_x) + self.grab_offset_px.0;
        let target_y = (pointer_px.1 - plot.origin_y) + self.grab_offset_px.1;
        let (freq, gain) = eq_point_to_freq_gain(target_x, target_y, plot.width, plot.height);

        let b = &mut self.preview_eq.bands[self.band_idx];
        let already_on = self.preview_eq.enabled && b.enabled;
        if already_on && (b.freq_hz - freq).abs() < 1e-4 && (b.gain_db - gain).abs() < 1e-4 {
            return false;
        }

        self.preview_eq.enabled = true;
        b.enabled = true;
        b.freq_hz = freq;
        b.gain_db = gain;
        self.dirty = true;
        self.audio_dirty = true;
        true
    }

    /// Overlays only the actively dragged band onto `base_eq`, making the graph immune to
    /// stale async `ChannelUpdated` snapshots while preserving concurrent edits to other bands.
    pub(crate) fn overlay_onto(&self, mut base_eq: EqConfig) -> EqConfig {
        if self.dirty {
            base_eq.enabled = true;
            let src = self.preview_eq.bands[self.band_idx];
            let dst = &mut base_eq.bands[self.band_idx];
            dst.enabled = true;
            dst.freq_hz = src.freq_hz;
            dst.gain_db = src.gain_db;
        }
        base_eq
    }

    /// Consumes a pending VSync-coalesced live audio preview update if the band moved since last flush.
    pub(crate) fn take_audio_flush(&mut self) -> Option<(ChannelId, usize, ParametricEqBand)> {
        if self.audio_dirty {
            self.audio_dirty = false;
            Some((
                self.channel_id,
                self.band_idx,
                self.preview_eq.bands[self.band_idx],
            ))
        } else {
            None
        }
    }

    /// Returns the final dragged band to commit to `MixerService` if the drag actually mutated it.
    pub(crate) fn commit_band(&self) -> Option<(ChannelId, usize, ParametricEqBand)> {
        self.dirty.then_some((
            self.channel_id,
            self.band_idx,
            self.preview_eq.bands[self.band_idx],
        ))
    }
}

/// Pure decision for `Capture`-phase mouse move events on the EQ graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EqMoveAction {
    UpdateDrag,
    ReleaseAndCommit,
    UpdateHover,
}

#[inline]
pub(crate) const fn classify_eq_mouse_move(
    has_active_drag: bool,
    left_button_held: bool,
) -> EqMoveAction {
    match (has_active_drag, left_button_held) {
        (true, true) => EqMoveAction::UpdateDrag,
        (true, false) => EqMoveAction::ReleaseAndCommit,
        (false, _) => EqMoveAction::UpdateHover,
    }
}

/// Keyboard actions when the EQ graph owns focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum EqKeyAction {
    SelectBand(usize),
    NudgeFreqNorm(f32),
    NudgeGainDb(f32),
    NudgeQ(f32),
    ResetGain,
    CancelOrBlur,
}

pub(crate) fn map_eq_key(key: &str, shift: bool, has_non_shift_mod: bool) -> Option<EqKeyAction> {
    if has_non_shift_mod {
        return None;
    }
    match key.to_ascii_lowercase().as_str() {
        "left" => Some(EqKeyAction::NudgeFreqNorm(if shift {
            -0.003
        } else {
            -0.015
        })),
        "right" => Some(EqKeyAction::NudgeFreqNorm(if shift {
            0.003
        } else {
            0.015
        })),
        "up" => Some(EqKeyAction::NudgeGainDb(if shift { 0.1 } else { 0.5 })),
        "down" => Some(EqKeyAction::NudgeGainDb(if shift { -0.1 } else { -0.5 })),
        "[" => Some(EqKeyAction::NudgeQ(if shift { -0.05 } else { -0.15 })),
        "]" => Some(EqKeyAction::NudgeQ(if shift { 0.05 } else { 0.15 })),
        "0" | "backspace" | "delete" => Some(EqKeyAction::ResetGain),
        "escape" => Some(EqKeyAction::CancelOrBlur),
        "1" => Some(EqKeyAction::SelectBand(0)),
        "2" => Some(EqKeyAction::SelectBand(1)),
        "3" => Some(EqKeyAction::SelectBand(2)),
        "4" => Some(EqKeyAction::SelectBand(3)),
        "5" => Some(EqKeyAction::SelectBand(4)),
        "6" => Some(EqKeyAction::SelectBand(5)),
        "7" => Some(EqKeyAction::SelectBand(6)),
        "8" => Some(EqKeyAction::SelectBand(7)),
        _ => None,
    }
}

/// Applies a keyboard nudge to `eq.bands[band_idx]`, returning `true` if `eq` changed.
pub(crate) fn apply_eq_key_nudge(eq: &mut EqConfig, band_idx: usize, action: EqKeyAction) -> bool {
    let idx = band_idx.min(EQ_BAND_COUNT - 1);
    let before = *eq;
    match action {
        EqKeyAction::NudgeFreqNorm(delta) => {
            eq.enabled = true;
            let b = &mut eq.bands[idx];
            b.enabled = true;
            let next_nx = (eq_freq_to_norm_x(b.freq_hz) + delta).clamp(0.0, 1.0);
            b.freq_hz = eq_norm_x_to_freq(next_nx);
        }
        EqKeyAction::NudgeGainDb(delta) => {
            eq.enabled = true;
            let b = &mut eq.bands[idx];
            b.enabled = true;
            let next = ((b.gain_db + delta) * 10.0).round() / 10.0;
            b.gain_db = next.clamp(EQ_MIN_DB, EQ_MAX_DB);
        }
        EqKeyAction::NudgeQ(delta) => {
            eq.enabled = true;
            let b = &mut eq.bands[idx];
            let next = ((b.q + delta) * 100.0).round() / 100.0;
            b.q = next.clamp(MIN_EQ_Q, MAX_EQ_Q);
        }
        EqKeyAction::ResetGain => {
            eq.enabled = true;
            eq.bands[idx].enabled = true;
            eq.bands[idx].gain_db = 0.0;
        }
        EqKeyAction::SelectBand(_) | EqKeyAction::CancelOrBlur => return false,
    }
    *eq != before
}

#[inline]
fn band_biquad_coeff(band: &ParametricEqBand, sr: f32) -> BiquadCoefficients {
    match band.kind {
        EqBandKind::HighPass => BiquadCoefficients::high_pass(band.freq_hz, band.q, sr),
        EqBandKind::LowShelf => {
            BiquadCoefficients::low_shelf(band.freq_hz, band.gain_db, band.q, sr)
        }
        EqBandKind::Peak => BiquadCoefficients::peaking(band.freq_hz, band.gain_db, band.q, sr),
        EqBandKind::HighShelf => {
            BiquadCoefficients::high_shelf(band.freq_hz, band.gain_db, band.q, sr)
        }
    }
}

/// Evaluates the combined EQ magnitude curve into `out` in one pass by precomputing up to 9 biquad
/// filter designs once per frame instead of `out.len() * 9` times. Matches `evaluate_eq_response_db`.
pub(crate) fn sample_eq_curve_db_into(eq: &EqConfig, sample_rate: u32, out: &mut [f32]) {
    if out.is_empty() {
        return;
    }
    if out.len() == 1 {
        out[0] = evaluate_eq_response_db(eq, sample_rate, MIN_EQ_FREQ_HZ);
        return;
    }
    out.fill(0.0);
    if !eq.enabled {
        return;
    }
    let sr = sample_rate.max(1) as f32;
    let mut coeffs = [BiquadCoefficients::IDENTITY; EQ_BAND_COUNT + 1];
    let mut count = 0usize;
    if eq.high_pass.enabled {
        coeffs[count] = BiquadCoefficients::high_pass(eq.high_pass.freq_hz, eq.high_pass.q, sr);
        count += 1;
    }
    for band in eq.bands.iter().filter(|b| b.enabled) {
        coeffs[count] = band_biquad_coeff(band, sr);
        count += 1;
    }
    if count == 0 {
        return;
    }
    let active = &coeffs[..count];
    let denom = (out.len() - 1) as f32;
    for (i, slot) in out.iter_mut().enumerate() {
        let hz = eq_norm_x_to_freq(i as f32 / denom);
        let mut db = 0.0_f32;
        for c in active {
            db += c.magnitude_db(hz, sr);
        }
        *slot = db;
    }
}

/// Evaluates the combined EQ magnitude curve across [`EQ_CURVE_POINTS`] log-spaced points.
pub(crate) fn sample_eq_curve_db(eq: &EqConfig, sample_rate: u32) -> [f32; EQ_CURVE_POINTS] {
    let mut out = [0.0_f32; EQ_CURVE_POINTS];
    sample_eq_curve_db_into(eq, sample_rate, &mut out);
    out
}

/// Evaluates a single band's isolated bell/shelf response for subtle active-band visual guidance.
pub(crate) fn sample_single_band_curve_db(
    band: &ParametricEqBand,
    sample_rate: u32,
) -> [f32; EQ_CURVE_POINTS] {
    let mut out = [0.0_f32; EQ_CURVE_POINTS];
    if !band.enabled {
        return out;
    }
    let sr = sample_rate.max(1) as f32;
    let coeff = band_biquad_coeff(band, sr);
    let denom = (EQ_CURVE_POINTS - 1) as f32;
    for (i, slot) in out.iter_mut().enumerate() {
        let hz = eq_norm_x_to_freq(i as f32 / denom);
        *slot = coeff.magnitude_db(hz, sr);
    }
    out
}

// ---------------------------------------------------------------------------
// Persistent local GPUI interaction host + custom Element
// ---------------------------------------------------------------------------

struct EqGraphHost {
    mixer: WeakEntity<MixerView>,
    focus_handle: FocusHandle,
    plot_rect: EqPlotRect,
    channel_id: ChannelId,
    eq: EqConfig,
    selected_band: usize,
    hover_band: Option<usize>,
    active_drag: Option<EqDragSession>,
}

impl EqGraphHost {
    fn new(
        mixer: WeakEntity<MixerView>,
        channel_id: ChannelId,
        eq: EqConfig,
        selected_band: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        // Window deactivation (Alt+Tab, UAC, OS focus steal) releases & commits any active drag
        // immediately so a handle can never remain stuck after capture loss.
        cx.observe_window_activation(window, |host, window, cx| {
            if !window.is_window_active() {
                if let Some(drag) = host.active_drag.take() {
                    host.hover_band = None;
                    if let Some((ch_id, band_idx, band)) = drag.commit_band() {
                        let mixer = host.mixer.clone();
                        window.defer(cx, move |_window, cx| {
                            commit_drag_to_mixer(&mixer, ch_id, band_idx, band, cx);
                        });
                    }
                    window.refresh();
                }
            }
        })
        .detach();

        Self {
            mixer,
            focus_handle,
            plot_rect: EqPlotRect::default(),
            channel_id,
            eq,
            selected_band,
            hover_band: None,
            active_drag: None,
        }
    }

    fn hovered_band_at(&self, pos: Point<Pixels>) -> Option<usize> {
        let rel_x = f32::from(pos.x) - self.plot_rect.origin_x;
        let rel_y = f32::from(pos.y) - self.plot_rect.origin_y;
        hovered_eq_band_in_pixels(
            &self.eq,
            self.selected_band,
            rel_x,
            rel_y,
            self.plot_rect.width,
            self.plot_rect.height,
        )
    }

    fn move_drag(&mut self, pos: Point<Pixels>) -> Option<(ChannelId, usize, ParametricEqBand)> {
        let plot = self.plot_rect;
        let drag = self.active_drag.as_mut()?;
        if drag.move_pointer((f32::from(pos.x), f32::from(pos.y)), plot) {
            Some((
                drag.channel_id,
                drag.band_idx,
                drag.preview_eq.bands[drag.band_idx],
            ))
        } else {
            None
        }
    }
}

/// Fast in-place preview update on `MixerView::state`: zero `MixerState` clone, zero locks,
/// zero broadcast events, zero `sync_meter_store` fanout.
fn apply_drag_band_preview_in_place(
    view: &mut MixerView,
    channel_id: ChannelId,
    band_idx: usize,
    band: ParametricEqBand,
) {
    if let Some(ch) = view.state.channels.iter_mut().find(|c| c.id == channel_id) {
        ch.dsp_chain.eq.enabled = true;
        if let Some(slot) = ch.dsp_chain.eq.bands.get_mut(band_idx) {
            slot.enabled = true;
            slot.freq_hz = band.freq_hz;
            slot.gain_db = band.gain_db;
        }
    }
}

/// Pushes one VSync-coalesced live preview to the real audio backend without emitting service
/// broadcasts or triggering redundant `MixerView` re-renders.
fn flush_live_eq_audio(
    mixer: &WeakEntity<MixerView>,
    audio: &Arc<dyn AudioBackend>,
    channel_id: ChannelId,
    band_idx: usize,
    band: ParametricEqBand,
    cx: &mut App,
) {
    let _ = mixer.update(cx, |view, _| {
        apply_drag_band_preview_in_place(view, channel_id, band_idx, band);
        if let Some(ch) = view.channel(channel_id) {
            if validate_eq(&ch.dsp_chain.eq).is_ok() {
                let _ = audio.apply_mixer_state(&view.state);
            }
        }
    });
}

/// Commits the exact final dragged band to `MixerService` + `MixerView` once on drag release,
/// merging onto the authoritative service DSP chain so concurrent external edits are preserved.
fn commit_drag_to_mixer(
    mixer: &WeakEntity<MixerView>,
    channel_id: ChannelId,
    band_idx: usize,
    band: ParametricEqBand,
    cx: &mut App,
) {
    let _ = mixer.update(cx, |view, cx| {
        let mut dsp = match view.service.get_channel(channel_id) {
            Ok(ch) => ch.dsp_chain,
            Err(_) => match view.channel(channel_id) {
                Some(ch) => ch.dsp_chain,
                None => return,
            },
        };
        let before = dsp;
        dsp.eq.enabled = true;
        if let Some(slot) = dsp.eq.bands.get_mut(band_idx) {
            slot.enabled = true;
            slot.freq_hz = band.freq_hz;
            slot.gain_db = band.gain_db;
        }
        if dsp != before {
            let res = view.service.update_channel_dsp(channel_id, dsp);
            view.commit(res, cx);
        } else {
            cx.notify();
        }
    });
}

/// Reverts an in-flight drag back to `start_eq` (used on `Escape` during drag).
fn cancel_drag_to_mixer(
    mixer: &WeakEntity<MixerView>,
    audio: &Arc<dyn AudioBackend>,
    channel_id: ChannelId,
    start_eq: EqConfig,
    cx: &mut App,
) {
    let _ = mixer.update(cx, |view, cx| {
        if let Some(ch) = view.state.channels.iter_mut().find(|c| c.id == channel_id) {
            ch.dsp_chain.eq = start_eq;
        }
        if validate_eq(&start_eq).is_ok() {
            let _ = audio.apply_mixer_state(&view.state);
        }
        cx.notify();
    });
}

fn finish_active_drag(
    host: &Entity<EqGraphHost>,
    mixer: &WeakEntity<MixerView>,
    audio: &Arc<dyn AudioBackend>,
    commit: bool,
    pointer_if_hovered: Option<Point<Pixels>>,
    window: &mut Window,
    cx: &mut App,
) {
    let taken = host.update(cx, |h, _| {
        let drag = h.active_drag.take();
        if let Some(ref d) = drag {
            if commit {
                h.eq = d.overlay_onto(h.eq);
            } else {
                h.eq = d.start_eq;
            }
        }
        h.hover_band = pointer_if_hovered.and_then(|pt| h.hovered_band_at(pt));
        drag
    });

    if let Some(drag) = taken {
        if commit {
            if let Some((ch_id, band_idx, band)) = drag.commit_band() {
                commit_drag_to_mixer(mixer, ch_id, band_idx, band, cx);
            }
        } else if drag.dirty {
            cancel_drag_to_mixer(mixer, audio, drag.channel_id, drag.start_eq, cx);
        }
        window.refresh();
    }
}

/// Interactive GPUI `Element` wrapping the 8-band EQ canvas, handles, HUD readout, and local
/// gesture/keyboard state.
pub(crate) struct EqGraphElement {
    mixer: WeakEntity<MixerView>,
    audio: Arc<dyn AudioBackend>,
    channel_id: ChannelId,
    eq: EqConfig,
    sample_rate: u32,
    selected_band: usize,
    palette: Palette,
    spectrum_backdrop: Entity<LiveSpectrumView>,
}

impl EqGraphElement {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        mixer: WeakEntity<MixerView>,
        audio: Arc<dyn AudioBackend>,
        channel_id: ChannelId,
        eq: EqConfig,
        sample_rate: u32,
        selected_band: usize,
        palette: Palette,
        spectrum_backdrop: Entity<LiveSpectrumView>,
    ) -> Self {
        Self {
            mixer,
            audio,
            channel_id,
            eq,
            sample_rate,
            selected_band,
            palette,
            spectrum_backdrop,
        }
    }
}

pub(crate) struct EqGraphPrepaintState {
    host: Entity<EqGraphHost>,
    hitbox: Hitbox,
    child: AnyElement,
    is_dragging: bool,
    hover_band: Option<usize>,
}

impl Element for EqGraphElement {
    type RequestLayoutState = ();
    type PrepaintState = EqGraphPrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name("eq-graph-surface".into()))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.size.height = px(EQ_GRAPH_HEIGHT_PX).into();
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let mixer_init = self.mixer.clone();
        let ch_init = self.channel_id;
        let eq_init = self.eq;
        let sel_init = self.selected_band.min(EQ_BAND_COUNT - 1);

        let host: Entity<EqGraphHost> = window.with_element_state(
            global_id.unwrap(),
            |existing: Option<Entity<EqGraphHost>>, window| {
                if let Some(host) = existing {
                    (host.clone(), host)
                } else {
                    let host = cx.new(|cx| {
                        EqGraphHost::new(mixer_init, ch_init, eq_init, sel_init, window, cx)
                    });
                    (host.clone(), host)
                }
            },
        );

        let plot_rect = EqPlotRect::from_outer_bounds(bounds);
        let window_active = window.is_window_active();

        let (
            focus_handle,
            effective_eq,
            effective_sel,
            is_dragging,
            hover_band,
            stale_commit,
            audio_flush,
        ) = host.update(cx, |h, _| {
            h.plot_rect = plot_rect;
            h.channel_id = self.channel_id;
            h.selected_band = self.selected_band.min(EQ_BAND_COUNT - 1);

            // Commit & release if channel changed or window lost focus mid-drag.
            let stale_commit = if let Some(ref drag) = h.active_drag {
                if drag.channel_id != self.channel_id || !window_active {
                    let finished = h.active_drag.take();
                    h.hover_band = None;
                    finished.and_then(|d| d.commit_band())
                } else {
                    None
                }
            } else {
                None
            };

            let audio_flush = h.active_drag.as_mut().and_then(|d| d.take_audio_flush());

            let (effective_eq, effective_sel, is_dragging) = if let Some(ref drag) = h.active_drag {
                (drag.overlay_onto(self.eq), drag.band_idx, true)
            } else {
                (self.eq, h.selected_band, false)
            };
            h.eq = effective_eq;

            (
                h.focus_handle.clone(),
                effective_eq,
                effective_sel,
                is_dragging,
                h.hover_band,
                stale_commit,
                audio_flush,
            )
        });

        // Flush at most one coalesced live preview to the real audio backend per VSync frame.
        if let Some((ch_id, band_idx, band)) = audio_flush {
            flush_live_eq_audio(&self.mixer, &self.audio, ch_id, band_idx, band, cx);
        }

        // Defer any cross-channel/deactivation commit until right after this draw pass.
        if let Some((ch_id, band_idx, band)) = stale_commit {
            let mixer = self.mixer.clone();
            window.defer(cx, move |_window, cx| {
                commit_drag_to_mixer(&mixer, ch_id, band_idx, band, cx);
            });
        }

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let is_focused = focus_handle.is_focused(window);

        let mut child = build_eq_graph_tree(
            bounds,
            plot_rect,
            host.clone(),
            self.mixer.clone(),
            self.audio.clone(),
            focus_handle,
            self.channel_id,
            effective_eq,
            self.sample_rate,
            effective_sel,
            is_dragging,
            is_focused,
            hover_band,
            self.palette,
            self.spectrum_backdrop.clone(),
        )
        .into_any_element();

        child.layout_as_root(Size::<AvailableSpace>::from(bounds.size), window, cx);
        child.prepaint_at(bounds.origin, window, cx);

        EqGraphPrepaintState {
            host,
            hitbox,
            child,
            is_dragging,
            hover_band,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        prepaint.child.paint(window, cx);

        if prepaint.is_dragging {
            window.set_window_cursor_style(CursorStyle::ClosedHand);
        } else if prepaint.hover_band.is_some() {
            window.set_cursor_style(CursorStyle::OpenHand, &prepaint.hitbox);
        } else {
            window.set_cursor_style(CursorStyle::Crosshair, &prepaint.hitbox);
        }

        // Window-level Capture move listener: tracks continuously outside the graph/window and
        // detects release-outside + re-entry (`!ev.dragging()`) without timers or polling.
        let host_move = prepaint.host.clone();
        let mixer_move = self.mixer.clone();
        let audio_move = self.audio.clone();
        let hitbox_move = prepaint.hitbox.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let has_drag = host_move.read(cx).active_drag.is_some();
            match classify_eq_mouse_move(has_drag, ev.dragging()) {
                EqMoveAction::UpdateDrag => {
                    cx.stop_propagation();
                    let update = host_move.update(cx, |h, _| h.move_drag(ev.position));
                    if let Some((ch_id, band_idx, band)) = update {
                        let _ = mixer_move.update(cx, |view, _| {
                            apply_drag_band_preview_in_place(view, ch_id, band_idx, band);
                        });
                        window.refresh();
                    }
                }
                EqMoveAction::ReleaseAndCommit => {
                    let hovered = hitbox_move.is_hovered(window).then_some(ev.position);
                    finish_active_drag(
                        &host_move,
                        &mixer_move,
                        &audio_move,
                        true,
                        hovered,
                        window,
                        cx,
                    );
                }
                EqMoveAction::UpdateHover => {
                    let hovered = if hitbox_move.is_hovered(window) {
                        host_move.read(cx).hovered_band_at(ev.position)
                    } else {
                        None
                    };
                    let changed = host_move.update(cx, |h, _| {
                        if h.hover_band != hovered {
                            h.hover_band = hovered;
                            true
                        } else {
                            false
                        }
                    });
                    if changed {
                        window.refresh();
                    }
                }
            }
        });

        // Window-level Capture mouse-up listener: commits final value reliably even when released
        // outside the graph, across modal layers, or outside the OS window.
        let host_up = prepaint.host.clone();
        let mixer_up = self.mixer.clone();
        let audio_up = self.audio.clone();
        let hitbox_up = prepaint.hitbox.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                return;
            }
            if host_up.read(cx).active_drag.is_some() {
                cx.stop_propagation();
                let hovered = hitbox_up.is_hovered(window).then_some(ev.position);
                finish_active_drag(&host_up, &mixer_up, &audio_up, true, hovered, window, cx);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn build_eq_graph_tree(
    outer_bounds: Bounds<Pixels>,
    plot_rect: EqPlotRect,
    host: Entity<EqGraphHost>,
    mixer: WeakEntity<MixerView>,
    audio: Arc<dyn AudioBackend>,
    focus_handle: FocusHandle,
    channel_id: ChannelId,
    eq: EqConfig,
    sample_rate: u32,
    sel_band: usize,
    is_dragging: bool,
    is_focused: bool,
    hover_band: Option<usize>,
    p: Palette,
    spectrum_backdrop: Entity<LiveSpectrumView>,
) -> impl IntoElement {
    let active_band = eq.bands[sel_band];
    let active_nx = eq_freq_to_norm_x(active_band.freq_hz);
    let active_ny = eq_db_to_norm_y(active_band.gain_db);
    let hud_left = hud_on_left(active_nx, active_ny);

    let pad_x = (plot_rect.origin_x - f32::from(outer_bounds.origin.x)).max(0.0);
    let pad_y = (plot_rect.origin_y - f32::from(outer_bounds.origin.y)).max(0.0);

    // Pre-build visual z-order: unselected bands first, hovered band next, selected band ALWAYS
    // last so dragging across other bands glides cleanly on top with zero visual swapping.
    let mut z_order = [0usize; EQ_BAND_COUNT];
    let mut z_len = 0usize;
    for idx in 0..EQ_BAND_COUNT {
        if idx != sel_band && Some(idx) != hover_band {
            z_order[z_len] = idx;
            z_len += 1;
        }
    }
    if let Some(h_idx) = hover_band {
        if h_idx != sel_band {
            z_order[z_len] = h_idx;
            z_len += 1;
        }
    }
    z_order[z_len] = sel_band;

    let live_readout = if !eq.enabled {
        format!(
            "B{} · {} · {} · Q {:.2} · EQ Off",
            sel_band + 1,
            format_eq_hz(active_band.freq_hz),
            format_db(active_band.gain_db),
            active_band.q
        )
    } else if !active_band.enabled {
        format!(
            "B{} · {} · {} · Q {:.2} · Bypassed",
            sel_band + 1,
            format_eq_hz(active_band.freq_hz),
            format_db(active_band.gain_db),
            active_band.q
        )
    } else {
        format!(
            "B{} · {} · {} · Q {:.2}",
            sel_band + 1,
            format_eq_hz(active_band.freq_hz),
            format_db(active_band.gain_db),
            active_band.q
        )
    };

    let host_down = host.clone();
    let mixer_down = mixer.clone();
    let audio_down = audio.clone();
    let focus_down = focus_handle.clone();

    let host_key = host.clone();
    let mixer_key = mixer.clone();
    let audio_key = audio;

    let mixer_scroll = mixer;

    let eq_for_paint = eq;
    let p_paint = p;

    div()
        .id("eq-curve-canvas")
        .track_focus(&focus_handle)
        .tab_index(0)
        .role(gpui::Role::Slider)
        .aria_label(format!(
            "Equalizer graph, band {} at {}, {}, Q {:.2}",
            sel_band + 1,
            format_eq_hz(active_band.freq_hz),
            format_db(active_band.gain_db),
            active_band.q
        ))
        .focus_visible(move |s| {
            s.shadow(vec![gpui::BoxShadow {
                color: p.text_primary,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(2.0),
                inset: false,
            }])
        })
        .relative()
        .w(outer_bounds.size.width)
        .h(outer_bounds.size.height)
        .rounded(px(RADIUS_CONTROL + 2.0))
        .bg(p.bg_inset)
        .border_1()
        .border_color(if is_dragging || is_focused {
            p.accent
        } else if eq.enabled {
            alpha(p.accent, 0.35)
        } else {
            p.border_subtle
        })
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            window.focus(&focus_down, cx);

            // Commit any lingering drag before starting a fresh interaction.
            if host_down.read(cx).active_drag.is_some() {
                finish_active_drag(
                    &host_down,
                    &mixer_down,
                    &audio_down,
                    true,
                    Some(ev.position),
                    window,
                    cx,
                );
            }

            let (plot, current_eq, current_sel) = {
                let h = host_down.read(cx);
                let cur_eq = mixer_down
                    .upgrade()
                    .and_then(|m| m.read(cx).channel(channel_id).map(|c| c.dsp_chain.eq))
                    .unwrap_or(h.eq);
                let cur_sel = mixer_down
                    .upgrade()
                    .map(|m| m.read(cx).selected_eq_band.min(EQ_BAND_COUNT - 1))
                    .unwrap_or(h.selected_band);
                (h.plot_rect, cur_eq, cur_sel)
            };

            let rel_x = f32::from(ev.position.x) - plot.origin_x;
            let rel_y = f32::from(ev.position.y) - plot.origin_y;

            if ev.click_count >= 2 {
                let idx = pick_eq_band_in_pixels(
                    &current_eq,
                    current_sel,
                    rel_x,
                    rel_y,
                    plot.width,
                    plot.height,
                )
                .band_idx();
                host_down.update(cx, |h, _| {
                    h.active_drag = None;
                    h.selected_band = idx;
                });
                let _ = mixer_down.update(cx, |view, cx| {
                    view.active_drag = None;
                    view.blur_text_field(cx);
                    view.selected_eq_band = idx;
                    view.mutate_channel_dsp(
                        channel_id,
                        |d| {
                            d.eq.enabled = true;
                            d.eq.bands[idx].enabled = true;
                            d.eq.bands[idx].gain_db = 0.0;
                        },
                        cx,
                    );
                });
                window.refresh();
                return;
            }

            let (session, preview_changed) = EqDragSession::begin(
                channel_id,
                current_eq,
                current_sel,
                (f32::from(ev.position.x), f32::from(ev.position.y)),
                plot,
            );
            let picked_idx = session.band_idx;
            let picked_band = session.preview_eq.bands[picked_idx];

            host_down.update(cx, |h, _| {
                h.selected_band = picked_idx;
                h.hover_band = Some(picked_idx);
                h.active_drag = Some(session);
            });

            let _ = mixer_down.update(cx, |view, cx| {
                view.active_drag = None;
                view.blur_text_field(cx);
                view.selected_eq_band = picked_idx;
                if preview_changed {
                    apply_drag_band_preview_in_place(view, channel_id, picked_idx, picked_band);
                }
            });
            window.refresh();
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            let mods = &ev.keystroke.modifiers;
            let Some(action) = map_eq_key(
                &ev.keystroke.key,
                mods.shift,
                mods.control || mods.alt || mods.platform,
            ) else {
                return;
            };
            cx.stop_propagation();

            match action {
                EqKeyAction::CancelOrBlur => {
                    if host_key.read(cx).active_drag.is_some() {
                        finish_active_drag(
                            &host_key, &mixer_key, &audio_key, false, None, window, cx,
                        );
                    } else if let Some(m) = mixer_key.upgrade() {
                        let root_focus = m.read(cx).focus_handle.clone();
                        window.focus(&root_focus, cx);
                    }
                }
                EqKeyAction::SelectBand(idx) => {
                    if host_key.read(cx).active_drag.is_some() {
                        finish_active_drag(
                            &host_key, &mixer_key, &audio_key, true, None, window, cx,
                        );
                    }
                    host_key.update(cx, |h, _| h.selected_band = idx);
                    let _ = mixer_key.update(cx, |view, cx| {
                        view.selected_eq_band = idx;
                        cx.notify();
                    });
                }
                nudge => {
                    if host_key.read(cx).active_drag.is_some() {
                        finish_active_drag(
                            &host_key, &mixer_key, &audio_key, true, None, window, cx,
                        );
                    }
                    let _ = mixer_key.update(cx, |view, cx| {
                        let idx = view.selected_eq_band.min(EQ_BAND_COUNT - 1);
                        view.mutate_channel_dsp(
                            channel_id,
                            |d| {
                                let _ = apply_eq_key_nudge(&mut d.eq, idx, nudge);
                            },
                            cx,
                        );
                    });
                }
            }
        })
        .on_scroll(move |ev: &ScrollEvent, _window, cx| {
            if !ev.modifiers.shift {
                return;
            }
            let d = match ev.delta {
                ScrollDelta::Lines(pt) => {
                    if pt.y.abs() > 0.01 {
                        pt.y
                    } else {
                        pt.x
                    }
                }
                ScrollDelta::Pixels(pt) => {
                    let y = pt.y.as_f32() / 24.0;
                    if y.abs() > 0.01 {
                        y
                    } else {
                        pt.x.as_f32() / 24.0
                    }
                }
            };
            if let Some(step) = slider_wheel_step(ev.modifiers.shift, d) {
                cx.stop_propagation();
                let _ = mixer_scroll.update(cx, |view, cx| {
                    let idx = view.selected_eq_band.min(EQ_BAND_COUNT - 1);
                    view.mutate_channel_dsp(
                        channel_id,
                        |d| {
                            let _ = apply_eq_key_nudge(
                                &mut d.eq,
                                idx,
                                EqKeyAction::NudgeQ(step * 0.15),
                            );
                        },
                        cx,
                    );
                });
            }
        })
        // Spectrum backdrop aligned 1:1 with the EQ plot inset
        .child(
            div()
                .absolute()
                .left(px(pad_x))
                .right(px(pad_x))
                .top(px(pad_y))
                .bottom(px(pad_y))
                .child(spectrum_backdrop),
        )
        // Gridlines, crosshair guide, active-band preview, and fast combined response curve
        .child(
            canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    let plot = EqPlotRect::from_outer_bounds(b);
                    let ox = f32::from(b.origin.x);
                    let oy = f32::from(b.origin.y);
                    let outer_w = f32::from(b.size.width).max(1.0);
                    let outer_h = f32::from(b.size.height).max(1.0);

                    // Vertical log-frequency grid lines aligned to plot_rect
                    for &hz in &EQ_GRID_HZ {
                        let x = (plot.origin_x + eq_freq_to_norm_x(hz) * plot.width).round();
                        window.paint_quad(fill(
                            bounds(point(px(x), px(oy)), size(px(1.0), px(outer_h))),
                            p_paint.bg_subtle,
                        ));
                    }
                    // Horizontal dB grid lines (0 dB stronger)
                    for &db in &EQ_GRID_DB {
                        let y = (plot.origin_y + eq_db_to_norm_y(db) * plot.height).round();
                        let color = if db == 0.0 {
                            p_paint.border_subtle
                        } else {
                            p_paint.bg_subtle
                        };
                        window.paint_quad(fill(
                            bounds(point(px(ox), px(y)), size(px(outer_w), px(1.0))),
                            color,
                        ));
                    }

                    // Active-handle alignment crosshair during drag or keyboard focus
                    if is_dragging || is_focused {
                        let (ax, ay) = eq_band_center_px(
                            &eq_for_paint.bands[sel_band],
                            plot.width,
                            plot.height,
                        );
                        let gx = (plot.origin_x + ax).round();
                        let gy = (plot.origin_y + ay).round();
                        let guide = alpha(p_paint.accent, if is_dragging { 0.28 } else { 0.18 });
                        window.paint_quad(fill(
                            bounds(point(px(gx), px(oy)), size(px(1.0), px(outer_h))),
                            guide,
                        ));
                        window.paint_quad(fill(
                            bounds(point(px(ox), px(gy)), size(px(outer_w), px(1.0))),
                            guide,
                        ));
                    }

                    let curve_color = if eq_for_paint.enabled {
                        p_paint.accent
                    } else {
                        p_paint.text_muted
                    };
                    let zero_y = plot.origin_y + eq_db_to_norm_y(0.0) * plot.height;
                    let denom = (EQ_CURVE_POINTS - 1) as f32;

                    // Subtle isolated single-band guide curve (same single accent)
                    let sel_b = &eq_for_paint.bands[sel_band];
                    if eq_for_paint.enabled
                        && sel_b.enabled
                        && (is_dragging || sel_b.gain_db.abs() >= 0.05)
                    {
                        let band_dbs = sample_single_band_curve_db(sel_b, sample_rate);
                        let mut guide_path = PathBuilder::stroke(px(1.25));
                        for (i, &db) in band_dbs.iter().enumerate() {
                            let pt = point(
                                px(plot.origin_x + (i as f32 / denom) * plot.width),
                                px(plot.origin_y + eq_db_to_norm_y(db) * plot.height),
                            );
                            if i == 0 {
                                guide_path.move_to(pt);
                            } else {
                                guide_path.line_to(pt);
                            }
                        }
                        if let Ok(path) = guide_path.build() {
                            window.paint_path(
                                path,
                                alpha(p_paint.accent, if is_dragging { 0.42 } else { 0.26 }),
                            );
                        }
                    }

                    // Combined EQ response curve (single-pass precomputed biquads)
                    let curve_dbs = sample_eq_curve_db(&eq_for_paint, sample_rate);
                    let mut pts = [Point::<Pixels>::default(); EQ_CURVE_POINTS];
                    for (i, (&db, pt_slot)) in curve_dbs.iter().zip(pts.iter_mut()).enumerate() {
                        let t = i as f32 / denom;
                        *pt_slot = point(
                            px(plot.origin_x + t * plot.width),
                            px(plot.origin_y + eq_db_to_norm_y(db) * plot.height),
                        );
                    }

                    let first = pts[0];
                    let last = pts[EQ_CURVE_POINTS - 1];

                    let mut fill_path = PathBuilder::fill();
                    fill_path.move_to(point(first.x, px(zero_y)));
                    for &pt in &pts {
                        fill_path.line_to(pt);
                    }
                    fill_path.line_to(point(last.x, px(zero_y)));
                    fill_path.close();
                    if let Ok(path) = fill_path.build() {
                        window.paint_path(path, alpha(curve_color, 0.16));
                    }

                    let mut stroke_path = PathBuilder::stroke(px(2.0));
                    stroke_path.move_to(first);
                    for &pt in &pts[1..] {
                        stroke_path.line_to(pt);
                    }
                    if let Ok(path) = stroke_path.build() {
                        window.paint_path(path, curve_color);
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        // Axis dB captions
        .child(
            div()
                .absolute()
                .left(px(8.0))
                .top(px(6.0))
                .text_size(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(p.text_muted)
                .child("+18 dB"),
        )
        .child(
            div()
                .absolute()
                .left(px(8.0))
                .top(px((pad_y + plot_rect.height * 0.5 - 14.0).max(20.0)))
                .text_size(px(9.5))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(alpha(p.text_muted, 0.72))
                .child("0 dB"),
        )
        .child(
            div()
                .absolute()
                .left(px(6.0))
                .bottom(px(6.0))
                .px(px(2.0))
                .rounded(px(3.0))
                .bg(alpha(p.bg_inset, 0.85))
                .text_size(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(p.text_muted)
                .child("-18 dB"),
        )
        // 8 pixel-aligned band handles in visual z-order (selected always on top), single accent
        .child(
            div()
                .absolute()
                .left(px(pad_x))
                .top(px(pad_y))
                .w(px(plot_rect.width))
                .h(px(plot_rect.height))
                .children(z_order.into_iter().map(|idx| {
                    let b = eq.bands[idx];
                    let (bx, by) = eq_band_center_px(&b, plot_rect.width, plot_rect.height);
                    let is_sel = idx == sel_band;
                    let is_hov = hover_band == Some(idx);
                    let is_active = eq.enabled && b.enabled;
                    let active_drag_handle = is_sel && is_dragging;

                    let (node_bg, node_fg, border_color, sz) = if !is_active {
                        (
                            p.bg_inset,
                            p.text_muted,
                            if is_sel {
                                alpha(p.accent, 0.65)
                            } else {
                                p.border_subtle
                            },
                            if is_sel { 18.0 } else { 16.0 },
                        )
                    } else if is_sel {
                        (
                            p.accent,
                            ink_on(p.accent),
                            p.white,
                            if active_drag_handle { 22.0 } else { 20.0 },
                        )
                    } else {
                        (
                            p.bg_elevated,
                            p.text_primary,
                            if is_hov {
                                p.accent
                            } else {
                                alpha(p.text_primary, 0.36)
                            },
                            if is_hov { 18.0 } else { 16.0 },
                        )
                    };

                    let halo = if active_drag_handle {
                        Some((30.0_f32, alpha(p.accent, 0.24)))
                    } else if is_sel && (is_hov || is_focused) {
                        Some((26.0_f32, alpha(p.accent, 0.16)))
                    } else if is_hov && is_active {
                        Some((24.0_f32, alpha(p.accent, 0.12)))
                    } else {
                        None
                    };

                    div()
                        .absolute()
                        .left(px(bx))
                        .top(px(by))
                        .size(px(0.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when_some(halo, |d, (halo_sz, halo_color)| {
                            d.child(
                                div()
                                    .absolute()
                                    .size(px(halo_sz))
                                    .rounded(px(RADIUS_PILL))
                                    .bg(halo_color),
                            )
                        })
                        .child(
                            div()
                                .size(px(sz))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(node_bg)
                                .border_2()
                                .border_color(border_color)
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(node_fg)
                                .shadow_sm()
                                .child(format!("{}", idx + 1)),
                        )
                })),
        )
        // Smart-anchored live readout pill (flips away from the active handle so it never collides)
        .child(
            div()
                .absolute()
                .top(px(6.0))
                .when(hud_left, |d| d.left(px(52.0)))
                .when(!hud_left, |d| d.right(px(8.0)))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.bg_surface, 0.92))
                .border_1()
                .border_color(if is_dragging {
                    alpha(p.accent, 0.65)
                } else {
                    p.border_subtle
                })
                .text_size(px(10.5))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .font_weight(FontWeight::MEDIUM)
                .text_color(if eq.enabled && active_band.enabled {
                    p.text_primary
                } else {
                    p.text_muted
                })
                .child(live_readout),
        )
}
