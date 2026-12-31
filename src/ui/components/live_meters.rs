//! Decoupled, event-driven GPUI entities for live VU meters, 32-band FFT spectrums,
//! capsule fader overlays, Pro peak-hold badges, compressor GR bars, and recorder meters.
//!
//! Incoming ~30 Hz audio meter snapshots update ONLY [`MeterStore`] and its mounted leaf
//! canvas entities — `MixerView::render` is never woken on meter ticks, eliminating
//! full-window DOM rebuilds, hover/click glitches, and spectrum jitter while keeping
//! silent/hidden idle CPU strictly at zero.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, px, Bounds, Context, ElementId, Entity, Hsla, IntoElement,
    MouseButton, Pixels, Render, Window,
};

use crate::domain::models::{
    ChannelId, MeterReading, MeterSnapshot, MixColumnId, MixId, MixerState, OutputBus,
    RecordingSource, SpectrumData, MIN_GAIN_DB, SPECTRUM_BANDS,
};
use crate::domain::service::MixerService;
use crate::system::settings::SpectrumStyle;
use crate::ui::components::capsule_fader::{
    paint_capsule, COMPACT_INSET, COMPACT_THUMB, COMPACT_TRACK_H, INSET, THUMB, TRACK_H,
};
use crate::ui::components::controls::{slider_gestures, SliderHandler, SliderInput};
use crate::ui::components::meter_bar::{gr_bar, horizontal_meter, vertical_meter};
use crate::ui::components::spectrum_view::{
    paint_eco_spectrum_floor, paint_spectrum_bands, paint_studio_spectrum, spectrum_db_to_ratio,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::RADIUS_PILL;
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY};
use crate::ui::model::{format_db, meter_db_to_height_pct};
use crate::ui::state::MixerView;

/// Identifies which signal in [`MeterStore`] feeds a live meter widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MeterSource {
    Channel(ChannelId),
    MonitorMaster,
    StreamMaster,
    CustomMix(MixId),
    Recording(RecordingSource),
}

struct TelemetryWake {
    service: Arc<MixerService>,
    window_hwnd: Rc<Cell<isize>>,
    ui_hidden: Rc<Cell<bool>>,
    ui_hidden_flag: Arc<AtomicBool>,
    ui_visibility_notify: Arc<tokio::sync::Notify>,
    suppress_wake_until: Rc<Cell<Option<web_time::Instant>>>,
}

/// Returns `true` when paint-driven telemetry wakeups are temporarily suppressed, clearing an
/// expired deadline automatically so steady-state frames avoid clock syscalls.
pub(crate) fn is_wake_suppressed(
    suppress_until: &Cell<Option<web_time::Instant>>,
    now: web_time::Instant,
) -> bool {
    let Some(deadline) = suppress_until.get() else {
        return false;
    };
    if now < deadline {
        true
    } else {
        suppress_until.set(None);
        false
    }
}

#[inline]
pub(crate) fn should_notify_sig<T: Copy + PartialEq>(last: &mut Option<T>, next: T) -> bool {
    if *last == Some(next) {
        return false;
    }
    *last = Some(next);
    true
}

#[inline]
pub(crate) fn quantize_meter_pct(db: f32) -> u16 {
    (meter_db_to_height_pct(db) * 400.0).round() as u16
}

#[inline]
pub(crate) fn quantize_peak_tenths_db(db: f32) -> i16 {
    if !db.is_finite() || db <= MIN_GAIN_DB + 0.05 {
        i16::MIN
    } else {
        (db.clamp(MIN_GAIN_DB, 24.0) * 10.0).round() as i16
    }
}

#[inline]
pub(crate) fn quantize_gr_tenths_db(comp_gain_reduction_db: f32) -> u16 {
    if !comp_gain_reduction_db.is_finite() {
        0
    } else {
        (comp_gain_reduction_db.abs().clamp(0.0, 96.0) * 10.0).round() as u16
    }
}

#[inline]
pub(crate) fn quantize_spectrum_ratio(ratio: f32) -> u8 {
    if !ratio.is_finite() || ratio <= 0.0 {
        0
    } else {
        (ratio.clamp(0.0, 1.0) * 128.0).round() as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuantizedSpectrum {
    pub bands: [u8; SPECTRUM_BANDS],
    pub peaks: [u8; SPECTRUM_BANDS],
}

pub(crate) fn quantize_spectrum(data: &SpectrumData) -> QuantizedSpectrum {
    let mut bands = [0u8; SPECTRUM_BANDS];
    let mut peaks = [0u8; SPECTRUM_BANDS];
    for i in 0..SPECTRUM_BANDS {
        bands[i] = quantize_spectrum_ratio(spectrum_db_to_ratio(data.bands_db[i]));
        peaks[i] = quantize_spectrum_ratio(spectrum_db_to_ratio(data.peaks_db[i]));
    }
    QuantizedSpectrum { bands, peaks }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MeterReadingSig {
    pub peak_l: u16,
    pub peak_r: u16,
    pub rms_l: u16,
    pub rms_r: u16,
    pub clipping: bool,
}

pub(crate) fn meter_reading_sig(reading: MeterReading) -> MeterReadingSig {
    MeterReadingSig {
        peak_l: quantize_meter_pct(reading.peak_left_db),
        peak_r: quantize_meter_pct(reading.peak_right_db),
        rms_l: quantize_meter_pct(reading.rms_left_db),
        rms_r: quantize_meter_pct(reading.rms_right_db),
        clipping: reading.clipping,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveMeterSig {
    pub visual_epoch: u64,
    pub source: MeterSource,
    pub reading: MeterReadingSig,
}

pub(crate) fn live_meter_sig(
    visual_epoch: u64,
    source: MeterSource,
    reading: MeterReading,
) -> LiveMeterSig {
    LiveMeterSig {
        visual_epoch,
        source,
        reading: meter_reading_sig(reading),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PeakBadgeSig {
    pub visual_epoch: u64,
    pub peak_tenths_db: i16,
    pub warn: bool,
    pub clips: u32,
}

pub(crate) fn peak_badge_sig(visual_epoch: u64, peak_hold_db: f32, clips: u32) -> PeakBadgeSig {
    PeakBadgeSig {
        visual_epoch,
        peak_tenths_db: quantize_peak_tenths_db(peak_hold_db),
        warn: peak_hold_db.is_finite() && peak_hold_db > -6.0,
        clips,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GateBadgeSig {
    pub visual_epoch: u64,
    pub gate_open: bool,
}

pub(crate) const fn gate_badge_sig(visual_epoch: u64, gate_open: bool) -> GateBadgeSig {
    GateBadgeSig {
        visual_epoch,
        gate_open,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GrBarSig {
    pub visual_epoch: u64,
    pub gr_tenths_db: u16,
}

pub(crate) fn gr_bar_sig(visual_epoch: u64, comp_gain_reduction_db: f32) -> GrBarSig {
    GrBarSig {
        visual_epoch,
        gr_tenths_db: quantize_gr_tenths_db(comp_gain_reduction_db),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapsuleSig {
    pub visual_epoch: u64,
    pub source: Option<MeterSource>,
    pub ratio_bits: u32,
    pub dimmed: bool,
    pub compact: bool,
    pub meter_pct: Option<(u16, u16)>,
}

pub(crate) fn capsule_sig(
    visual_epoch: u64,
    vis: CapsuleVisual,
    reading: Option<MeterReading>,
) -> CapsuleSig {
    let normalized_ratio = if vis.ratio == 0.0 { 0.0 } else { vis.ratio };
    let meter_pct = vis.source.and_then(|_| {
        reading.map(|m| {
            (
                quantize_meter_pct(m.rms_left_db.max(m.rms_right_db)),
                quantize_meter_pct(m.peak_left_db.max(m.peak_right_db)),
            )
        })
    });
    CapsuleSig {
        visual_epoch,
        source: vis.source,
        ratio_bits: normalized_ratio.to_bits(),
        dimmed: vis.dimmed,
        compact: vis.compact,
        meter_pct,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecorderMeterSig {
    pub visual_epoch: u64,
    pub cfg: RecorderMeterCfg,
    pub reading: MeterReadingSig,
    pub pro_tenths_db: Option<(i16, i16, i16, i16)>,
}

pub(crate) fn recorder_meter_sig(
    visual_epoch: u64,
    cfg: RecorderMeterCfg,
    reading: MeterReading,
) -> RecorderMeterSig {
    let pro_tenths_db = cfg.pro.then(|| {
        (
            quantize_peak_tenths_db(reading.peak_left_db),
            quantize_peak_tenths_db(reading.peak_right_db),
            quantize_peak_tenths_db(reading.rms_left_db),
            quantize_peak_tenths_db(reading.rms_right_db),
        )
    });
    RecorderMeterSig {
        visual_epoch,
        cfg,
        reading: meter_reading_sig(reading),
        pro_tenths_db,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveSpectrumSig {
    pub visual_epoch: u64,
    pub eco_mode: bool,
    pub selected_channel: bool,
    pub spectrum: Option<QuantizedSpectrum>,
}

pub(crate) fn live_spectrum_sig(
    visual_epoch: u64,
    eco_mode: bool,
    selected_channel: bool,
    data: &SpectrumData,
) -> LiveSpectrumSig {
    LiveSpectrumSig {
        visual_epoch,
        eco_mode,
        selected_channel,
        spectrum: (!eco_mode).then(|| quantize_spectrum(data)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LiveStudioSpectrumSig {
    pub visual_epoch: u64,
    pub eco_mode: bool,
    pub cfg: StudioSpectrumCfg,
    pub spectrum: Option<QuantizedSpectrum>,
}

pub(crate) fn live_studio_spectrum_sig(
    visual_epoch: u64,
    eco_mode: bool,
    cfg: StudioSpectrumCfg,
    data: &SpectrumData,
) -> LiveStudioSpectrumSig {
    LiveStudioSpectrumSig {
        visual_epoch,
        eco_mode,
        cfg,
        spectrum: (!eco_mode).then(|| quantize_spectrum(data)),
    }
}

/// Shared reactive store holding the latest `MeterSnapshot`, Pro peak-hold/clip counters,
/// and current visual theme/accent tokens for all live meter & spectrum widgets.
pub(crate) struct MeterStore {
    pub snapshot: MeterSnapshot,
    pub channel_peak_hold: HashMap<ChannelId, f32>,
    pub channel_clips: HashMap<ChannelId, u32>,
    pub palette: Palette,
    pub master_spectrum_accent: Hsla,
    pub eq_spectrum_accent: Hsla,
    pub eco_mode: bool,
    pub visual_epoch: u64,
    telemetry_wake: Option<TelemetryWake>,
}

impl MeterStore {
    pub fn new(snapshot: MeterSnapshot, palette: Palette) -> Self {
        Self {
            snapshot,
            channel_peak_hold: HashMap::new(),
            channel_clips: HashMap::new(),
            master_spectrum_accent: palette.accent,
            eq_spectrum_accent: palette.accent,
            palette,
            eco_mode: false,
            visual_epoch: 0,
            telemetry_wake: None,
        }
    }

    pub fn bump_visual_epoch(&mut self) {
        self.visual_epoch = self.visual_epoch.wrapping_add(1);
    }

    pub fn set_eco_mode(&mut self, eco: bool) {
        if self.eco_mode != eco {
            self.eco_mode = eco;
            self.bump_visual_epoch();
        }
    }

    pub fn attach_telemetry_wake(
        &mut self,
        service: Arc<MixerService>,
        window_hwnd: Rc<Cell<isize>>,
        ui_hidden: Rc<Cell<bool>>,
        ui_hidden_flag: Arc<AtomicBool>,
        ui_visibility_notify: Arc<tokio::sync::Notify>,
        suppress_wake_until: Rc<Cell<Option<web_time::Instant>>>,
    ) {
        self.telemetry_wake = Some(TelemetryWake {
            service,
            window_hwnd,
            ui_hidden,
            ui_hidden_flag,
            ui_visibility_notify,
            suppress_wake_until,
        });
    }

    /// Re-enables backend telemetry immediately on the first painted meter frame after tray/taskbar restore.
    pub fn wake_telemetry_if_visible(&self) {
        if let Some(wake) = &self.telemetry_wake {
            if wake.suppress_wake_until.get().is_some()
                && is_wake_suppressed(&wake.suppress_wake_until, web_time::Instant::now())
            {
                return;
            }
            if wake.ui_hidden.get()
                && crate::ui::window_render_tier(wake.window_hwnd.get())
                    != crate::ui::WindowRenderTier::Hidden
            {
                wake.ui_hidden.set(false);
                wake.ui_hidden_flag.store(false, Ordering::Release);
                wake.service.set_telemetry_power_mode(self.eco_mode, false);
                wake.ui_visibility_notify.notify_one();
            }
        }
    }

    pub fn update_snapshot(&mut self, snap: MeterSnapshot) {
        for ch in &snap.channels {
            let peak = ch.reading.peak_left_db.max(ch.reading.peak_right_db);
            let entry = self
                .channel_peak_hold
                .entry(ch.channel_id)
                .or_insert(MIN_GAIN_DB);
            if peak > *entry {
                *entry = peak;
            }
            if ch.reading.clipping {
                let cnt = self.channel_clips.entry(ch.channel_id).or_insert(0);
                *cnt = cnt.saturating_add(1);
            }
        }
        self.snapshot = snap;
    }

    pub fn clear_snapshot(&mut self) {
        self.snapshot = MeterSnapshot::default();
        self.bump_visual_epoch();
    }

    pub fn reset_channel_peak_hold(&mut self, id: ChannelId) {
        self.channel_peak_hold.insert(id, MIN_GAIN_DB);
        self.channel_clips.insert(id, 0);
        self.bump_visual_epoch();
    }

    pub fn sync_visuals(&mut self, palette: Palette, master_accent: Hsla, eq_accent: Hsla) -> bool {
        let changed = self.palette != palette
            || self.master_spectrum_accent != master_accent
            || self.eq_spectrum_accent != eq_accent;
        if changed {
            self.palette = palette;
            self.master_spectrum_accent = master_accent;
            self.eq_spectrum_accent = eq_accent;
            self.bump_visual_epoch();
        }
        changed
    }

    pub fn reading_for_channel(&self, id: ChannelId) -> MeterReading {
        self.snapshot
            .channels
            .iter()
            .find(|m| m.channel_id == id)
            .map(|m| m.reading)
            .unwrap_or_default()
    }

    pub fn reading_for_custom_mix(&self, id: MixId) -> MeterReading {
        self.snapshot
            .custom_mix_meters
            .iter()
            .find(|m| m.mix_id == id)
            .map(|m| m.reading)
            .unwrap_or_default()
    }

    pub fn reading_for(&self, source: MeterSource) -> MeterReading {
        match source {
            MeterSource::Channel(id) => self.reading_for_channel(id),
            MeterSource::MonitorMaster => self.snapshot.monitor_master,
            MeterSource::StreamMaster => self.snapshot.stream_master,
            MeterSource::CustomMix(id) => self.reading_for_custom_mix(id),
            MeterSource::Recording(rec_src) => match rec_src {
                RecordingSource::Monitor => self.snapshot.monitor_master,
                RecordingSource::Stream => self.snapshot.stream_master,
                RecordingSource::Both => {
                    let a = self.snapshot.monitor_master;
                    let b = self.snapshot.stream_master;
                    MeterReading {
                        peak_left_db: a.peak_left_db.max(b.peak_left_db),
                        peak_right_db: a.peak_right_db.max(b.peak_right_db),
                        rms_left_db: a.rms_left_db.max(b.rms_left_db),
                        rms_right_db: a.rms_right_db.max(b.rms_right_db),
                        clipping: a.clipping || b.clipping,
                        gate_open: a.gate_open || b.gate_open,
                        comp_gain_reduction_db: a
                            .comp_gain_reduction_db
                            .min(b.comp_gain_reduction_db),
                        agc_gain_db: if a.agc_gain_db.abs() >= b.agc_gain_db.abs() {
                            a.agc_gain_db
                        } else {
                            b.agc_gain_db
                        },
                        duck_gain_reduction_db: a
                            .duck_gain_reduction_db
                            .min(b.duck_gain_reduction_db),
                    }
                }
                RecordingSource::Custom { id } => self.reading_for_custom_mix(id),
            },
        }
    }

    pub fn peak_hold_and_clips(&self, id: ChannelId) -> (f32, u32) {
        let reading = self.reading_for_channel(id);
        let peak_hold = self
            .channel_peak_hold
            .get(&id)
            .copied()
            .unwrap_or(MIN_GAIN_DB)
            .max(reading.peak_left_db.max(reading.peak_right_db));
        let clips = self.channel_clips.get(&id).copied().unwrap_or(0);
        (peak_hold, clips)
    }

    pub fn spectrum_ref(&self, selected_channel: bool) -> &SpectrumData {
        if selected_channel {
            &self.snapshot.selected_spectrum
        } else {
            &self.snapshot.master_spectrum
        }
    }

    pub fn spectrum(&self, selected_channel: bool) -> SpectrumData {
        *self.spectrum_ref(selected_channel)
    }
}

/// Leaf view rendering a live 32-band logarithmic spectrum (dock, Matrix header, or EQ backdrop).
pub(crate) struct LiveSpectrumView {
    store: Entity<MeterStore>,
    selected_channel: bool,
    height_px: Option<f32>,
    compact: bool,
    eq_backdrop: bool,
    last_sig: Option<LiveSpectrumSig>,
}

impl LiveSpectrumView {
    pub fn new(
        store: Entity<MeterStore>,
        selected_channel: bool,
        height_px: Option<f32>,
        compact: bool,
        eq_backdrop: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            live_spectrum_sig(
                s.visual_epoch,
                s.eco_mode,
                selected_channel,
                s.spectrum_ref(selected_channel),
            )
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            selected_channel,
            height_px,
            compact,
            eq_backdrop,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> LiveSpectrumSig {
        live_spectrum_sig(
            store.visual_epoch,
            store.eco_mode,
            self.selected_channel,
            store.spectrum_ref(self.selected_channel),
        )
    }
}

impl Render for LiveSpectrumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        self.last_sig = Some(self.current_sig(store));
        let palette = store.palette;
        let compact = self.compact;
        let eq_backdrop = self.eq_backdrop;

        let el: gpui::AnyElement = if store.eco_mode {
            if eq_backdrop {
                div().size_full().into_any_element()
            } else {
                canvas(
                    |b, _, _| b,
                    move |b, _, window, _| {
                        paint_eco_spectrum_floor(b, &palette, false, window);
                    },
                )
                .size_full()
                .into_any_element()
            }
        } else {
            let data = store.spectrum(self.selected_channel);
            let accent = if self.selected_channel {
                store.eq_spectrum_accent
            } else {
                store.master_spectrum_accent
            };
            canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    paint_spectrum_bands(b, &data, accent, &palette, compact, eq_backdrop, window);
                },
            )
            .size_full()
            .into_any_element()
        };

        if let Some(h) = self.height_px {
            div().w_full().h(px(h)).child(el)
        } else {
            div().size_full().child(el)
        }
    }
}

/// Visual configuration synced from `MixerView` into [`LiveStudioSpectrumView`] without leases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StudioSpectrumCfg {
    pub selected_channel: bool,
    pub style: SpectrumStyle,
}

/// Full-size Studio Dock live 32-band FFT analyzer supporting `Bars`, `Curve`, and `Mirror`
/// styles and live `Master` vs `Selected Strip` signal switching without waking `MixerView`.
pub(crate) struct LiveStudioSpectrumView {
    store: Entity<MeterStore>,
    cfg: Rc<Cell<StudioSpectrumCfg>>,
    last_sig: Option<LiveStudioSpectrumSig>,
}

impl LiveStudioSpectrumView {
    pub fn new(
        store: Entity<MeterStore>,
        cfg: Rc<Cell<StudioSpectrumCfg>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            let cur_cfg = cfg.get();
            live_studio_spectrum_sig(
                s.visual_epoch,
                s.eco_mode,
                cur_cfg,
                s.spectrum_ref(cur_cfg.selected_channel),
            )
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            cfg,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> LiveStudioSpectrumSig {
        let cfg = self.cfg.get();
        live_studio_spectrum_sig(
            store.visual_epoch,
            store.eco_mode,
            cfg,
            store.spectrum_ref(cfg.selected_channel),
        )
    }
}

impl Render for LiveStudioSpectrumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        self.last_sig = Some(self.current_sig(store));
        let palette = store.palette;
        let cfg = self.cfg.get();

        if store.eco_mode {
            return canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    paint_eco_spectrum_floor(b, &palette, false, window);
                },
            )
            .size_full()
            .into_any_element();
        }

        let data = store.spectrum(cfg.selected_channel);
        let accent = if cfg.selected_channel {
            store.eq_spectrum_accent
        } else {
            store.master_spectrum_accent
        };
        let style = cfg.style;
        canvas(
            |b, _, _| b,
            move |b, _, window, _| {
                paint_studio_spectrum(b, &data, style, accent, &palette, window);
            },
        )
        .size_full()
        .into_any_element()
    }
}

/// Leaf view rendering a live stereo vertical or horizontal level meter.
pub(crate) struct LiveMeterView {
    store: Entity<MeterStore>,
    source: Rc<Cell<MeterSource>>,
    vertical: bool,
    last_sig: Option<LiveMeterSig>,
}

impl LiveMeterView {
    pub fn new(
        store: Entity<MeterStore>,
        source: Rc<Cell<MeterSource>>,
        vertical: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            let src = source.get();
            live_meter_sig(s.visual_epoch, src, s.reading_for(src))
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            source,
            vertical,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> LiveMeterSig {
        let src = self.source.get();
        live_meter_sig(store.visual_epoch, src, store.reading_for(src))
    }
}

impl Render for LiveMeterView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let src = self.source.get();
        let reading = store.reading_for(src);
        self.last_sig = Some(live_meter_sig(store.visual_epoch, src, reading));
        let p = store.palette;
        if self.vertical {
            div().h_full().child(vertical_meter(reading, &p))
        } else {
            div().w_full().child(horizontal_meter(reading, &p))
        }
    }
}

/// Leaf view rendering the compressor gain-reduction bar + live `-X.X dB` readout for a channel.
pub(crate) struct LiveGrBarView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
    last_sig: Option<GrBarSig>,
}

impl LiveGrBarView {
    pub fn new(store: Entity<MeterStore>, channel_id: ChannelId, cx: &mut Context<Self>) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            gr_bar_sig(
                s.visual_epoch,
                s.reading_for_channel(channel_id).comp_gain_reduction_db,
            )
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            channel_id,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> GrBarSig {
        gr_bar_sig(
            store.visual_epoch,
            store
                .reading_for_channel(self.channel_id)
                .comp_gain_reduction_db,
        )
    }
}

impl Render for LiveGrBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let reading = store.reading_for_channel(self.channel_id);
        self.last_sig = Some(gr_bar_sig(
            store.visual_epoch,
            reading.comp_gain_reduction_db,
        ));
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .child(gr_bar(reading.comp_gain_reduction_db, &p)),
            )
            .child(
                div()
                    .w(px(58.0))
                    .text_right()
                    .text_size(px(11.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.warn)
                    .child(format!("-{:.1} dB", reading.comp_gain_reduction_db.abs())),
            )
    }
}

/// Leaf view rendering the live Noise Gate `Open`/`Closed` status pill for a channel.
pub(crate) struct LiveGateBadgeView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
    last_sig: Option<GateBadgeSig>,
}

impl LiveGateBadgeView {
    pub fn new(store: Entity<MeterStore>, channel_id: ChannelId, cx: &mut Context<Self>) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            gate_badge_sig(s.visual_epoch, s.reading_for_channel(channel_id).gate_open)
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            channel_id,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> GateBadgeSig {
        gate_badge_sig(
            store.visual_epoch,
            store.reading_for_channel(self.channel_id).gate_open,
        )
    }
}

impl Render for LiveGateBadgeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let open = store.reading_for_channel(self.channel_id).gate_open;
        self.last_sig = Some(gate_badge_sig(store.visual_epoch, open));
        div()
            .px(px(7.0))
            .h(px(20.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(RADIUS_PILL))
            .bg(p.bg_inset)
            .child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(if open {
                p.success
            } else {
                p.text_muted
            }))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(if open { p.success } else { p.text_muted })
                    .child(if open { "Open" } else { "Closed" }),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PeakBadgeVariant {
    VerticalCard,
    HorizontalCard,
}

/// Leaf view rendering the clickable Pro peak-hold / CLIP badge for a channel.
pub(crate) struct LivePeakBadgeView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
    variant: PeakBadgeVariant,
    last_sig: Option<PeakBadgeSig>,
}

impl LivePeakBadgeView {
    pub fn new(
        store: Entity<MeterStore>,
        channel_id: ChannelId,
        variant: PeakBadgeVariant,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            let (peak_hold, clips) = s.peak_hold_and_clips(channel_id);
            peak_badge_sig(s.visual_epoch, peak_hold, clips)
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            channel_id,
            variant,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> PeakBadgeSig {
        let (peak_hold, clips) = store.peak_hold_and_clips(self.channel_id);
        peak_badge_sig(store.visual_epoch, peak_hold, clips)
    }
}

impl Render for LivePeakBadgeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let (peak_hold, clips) = store.peak_hold_and_clips(self.channel_id);
        self.last_sig = Some(peak_badge_sig(store.visual_epoch, peak_hold, clips));
        let id = self.channel_id;
        let label = if clips > 0 {
            format!("CLIP {clips}")
        } else {
            format_db(peak_hold)
        };
        let text_col = if clips > 0 {
            p.danger
        } else if peak_hold > -6.0 {
            p.warn
        } else if self.variant == PeakBadgeVariant::HorizontalCard {
            p.text_secondary
        } else {
            p.text_muted
        };
        let store_handle = self.store.clone();
        let on_reset = move |_: &gpui::ClickEvent, _w: &mut Window, cx: &mut gpui::App| {
            store_handle.update(cx, |s, cx| {
                s.reset_channel_peak_hold(id);
                cx.notify();
            });
        };

        match self.variant {
            PeakBadgeVariant::VerticalCard => div()
                .id(ElementId::Name(format!("live-pk-v-{}", id.0).into()))
                .px(px(5.0))
                .h(px(20.0))
                .flex()
                .items_center()
                .rounded(px(5.0))
                .bg(if clips > 0 {
                    alpha(p.danger, 0.20)
                } else {
                    p.bg_inset
                })
                .text_size(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(text_col)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_reset)
                .child(label),
            PeakBadgeVariant::HorizontalCard => div()
                .id(ElementId::Name(format!("live-pk-h-{}", id.0).into()))
                .w(px(68.0))
                .flex_none()
                .h(px(24.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .rounded(px(RADIUS_PILL))
                .bg(if clips > 0 {
                    alpha(p.danger, 0.20)
                } else {
                    p.bg_inset
                })
                .border_1()
                .border_color(if clips > 0 {
                    alpha(p.danger, 0.45)
                } else {
                    p.border_subtle
                })
                .text_size(px(10.5))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(text_col)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_reset)
                .child(label),
        }
    }
}

/// Visual state synced from `MixerView` into a cached [`LiveCapsuleView`] without entity leases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CapsuleVisual {
    pub source: Option<MeterSource>,
    pub ratio: f32,
    pub dimmed: bool,
    pub compact: bool,
}

/// Leaf view painting a Wave Link-style capsule fader canvas directly from [`MeterStore`].
pub(crate) struct LiveCapsuleView {
    store: Entity<MeterStore>,
    visual: Rc<Cell<CapsuleVisual>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    last_sig: Option<CapsuleSig>,
}

impl LiveCapsuleView {
    pub fn new(
        store: Entity<MeterStore>,
        visual: Rc<Cell<CapsuleVisual>>,
        bounds: Rc<Cell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            let vis = visual.get();
            let reading = vis.source.map(|src| s.reading_for(src));
            capsule_sig(s.visual_epoch, vis, reading)
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            visual,
            bounds,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> CapsuleSig {
        let vis = self.visual.get();
        let reading = vis.source.map(|src| store.reading_for(src));
        capsule_sig(store.visual_epoch, vis, reading)
    }
}

impl Render for LiveCapsuleView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let p = store.palette;
        let vis = self.visual.get();
        let reading = vis.source.map(|src| store.reading_for(src));
        self.last_sig = Some(capsule_sig(store.visual_epoch, vis, reading));
        let meter = reading.map(|m| {
            (
                meter_db_to_height_pct(m.rms_left_db.max(m.rms_right_db)),
                meter_db_to_height_pct(m.peak_left_db.max(m.peak_right_db)),
            )
        });
        let (track_h, thumb_sz, inset) = if vis.compact {
            (COMPACT_TRACK_H, COMPACT_THUMB, COMPACT_INSET)
        } else {
            (TRACK_H, THUMB, INSET)
        };
        let b_paint = self.bounds.clone();
        canvas(
            move |b, _, _| b_paint.set(b),
            move |b, _, window, _| {
                paint_capsule(
                    b, vis.ratio, meter, vis.dimmed, track_h, thumb_sz, inset, &p, window,
                );
            },
        )
        .size_full()
    }
}

/// Recorder page live meter + optional Pro Peak/RMS/Headroom readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecorderMeterCfg {
    pub source: RecordingSource,
    pub pro: bool,
}

pub(crate) struct LiveRecorderMeterView {
    store: Entity<MeterStore>,
    cfg: Rc<Cell<RecorderMeterCfg>>,
    last_sig: Option<RecorderMeterSig>,
}

impl LiveRecorderMeterView {
    pub fn new(
        store: Entity<MeterStore>,
        cfg: Rc<Cell<RecorderMeterCfg>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_sig = {
            let s = store.read(cx);
            let cur_cfg = cfg.get();
            recorder_meter_sig(
                s.visual_epoch,
                cur_cfg,
                s.reading_for(MeterSource::Recording(cur_cfg.source)),
            )
        };
        cx.observe(&store, |this, store, cx| {
            let next = this.current_sig(store.read(cx));
            if should_notify_sig(&mut this.last_sig, next) {
                cx.notify();
            }
        })
        .detach();
        Self {
            store,
            cfg,
            last_sig: Some(initial_sig),
        }
    }

    fn current_sig(&self, store: &MeterStore) -> RecorderMeterSig {
        let cfg = self.cfg.get();
        recorder_meter_sig(
            store.visual_epoch,
            cfg,
            store.reading_for(MeterSource::Recording(cfg.source)),
        )
    }
}

impl Render for LiveRecorderMeterView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let p = store.palette;
        let cfg = self.cfg.get();
        let meter = store.reading_for(MeterSource::Recording(cfg.source));
        self.last_sig = Some(recorder_meter_sig(store.visual_epoch, cfg, meter));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(horizontal_meter(meter, &p))
            .when(cfg.pro, |d| {
                let peak_max = meter.peak_left_db.max(meter.peak_right_db);
                let headroom = (-peak_max).max(0.0);
                d.child(
                    div()
                        .pt(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .text_size(px(11.0))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "Peak L {} / R {}",
                                    format_db(meter.peak_left_db),
                                    format_db(meter.peak_right_db)
                                ))
                                .child(format!(
                                    "RMS L {} / R {}",
                                    format_db(meter.rms_left_db),
                                    format_db(meter.rms_right_db)
                                )),
                        )
                        .child(
                            div()
                                .text_color(if meter.clipping {
                                    p.danger
                                } else if headroom < 3.0 {
                                    p.warn
                                } else {
                                    p.success
                                })
                                .child(if meter.clipping {
                                    "CLIP!".to_owned()
                                } else {
                                    format!("Headroom {headroom:.1} dB")
                                }),
                        ),
                )
            })
    }
}

/// Stable cache keys for live meter widgets owned by `MixerView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MeterKey {
    ChannelVertical(ChannelId),
    ChannelHorizontal(ChannelId),
    ChannelMini(ChannelId),
    DockBus(OutputBus),
    DockCustomMix(MixId),
    RackBus(OutputBus),
    RackCustomMix(MixId),
    MiniMaster,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CapsuleKey {
    ChannelMaster(ChannelId),
    ChannelCell(ChannelId, MixColumnId),
    MixHeader(MixColumnId),
}

struct CachedMeter {
    entity: Entity<LiveMeterView>,
    source: Rc<Cell<MeterSource>>,
}

struct CachedCapsule {
    entity: Entity<LiveCapsuleView>,
    visual: Rc<Cell<CapsuleVisual>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// Persistent cache of leaf meter/spectrum entities so `MixerView::render` never allocates
/// new GPUI entities on re-render and meter ticks never wake `MixerView`.
pub(crate) struct MeterViewCache {
    pub store: Entity<MeterStore>,
    pub master_spectrum_dock: Entity<LiveSpectrumView>,
    pub master_spectrum_matrix: Entity<LiveSpectrumView>,
    pub eq_spectrum_backdrop: Entity<LiveSpectrumView>,
    studio_spectrum: Entity<LiveStudioSpectrumView>,
    studio_spectrum_cfg: Rc<Cell<StudioSpectrumCfg>>,
    recorder_meter: Entity<LiveRecorderMeterView>,
    recorder_cfg: Rc<Cell<RecorderMeterCfg>>,
    meters: RefCell<HashMap<MeterKey, CachedMeter>>,
    capsules: RefCell<HashMap<CapsuleKey, CachedCapsule>>,
    peak_badges: RefCell<HashMap<(ChannelId, PeakBadgeVariant), Entity<LivePeakBadgeView>>>,
    gr_bars: RefCell<HashMap<ChannelId, Entity<LiveGrBarView>>>,
    gate_badges: RefCell<HashMap<ChannelId, Entity<LiveGateBadgeView>>>,
}

impl MeterViewCache {
    pub fn new(store: Entity<MeterStore>, cx: &mut Context<MixerView>) -> Self {
        let master_spectrum_dock =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), false, Some(34.0), true, false, cx));
        let master_spectrum_matrix =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), false, Some(24.0), true, false, cx));
        let eq_spectrum_backdrop =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), true, None, false, true, cx));
        let studio_spectrum_cfg = Rc::new(Cell::new(StudioSpectrumCfg {
            selected_channel: false,
            style: SpectrumStyle::Bars,
        }));
        let studio_spectrum = cx
            .new(|cx| LiveStudioSpectrumView::new(store.clone(), studio_spectrum_cfg.clone(), cx));
        let recorder_cfg = Rc::new(Cell::new(RecorderMeterCfg {
            source: RecordingSource::Stream,
            pro: false,
        }));
        let recorder_meter =
            cx.new(|cx| LiveRecorderMeterView::new(store.clone(), recorder_cfg.clone(), cx));
        Self {
            store,
            master_spectrum_dock,
            master_spectrum_matrix,
            eq_spectrum_backdrop,
            studio_spectrum,
            studio_spectrum_cfg,
            recorder_meter,
            recorder_cfg,
            meters: RefCell::new(HashMap::new()),
            capsules: RefCell::new(HashMap::new()),
            peak_badges: RefCell::new(HashMap::new()),
            gr_bars: RefCell::new(HashMap::new()),
            gate_badges: RefCell::new(HashMap::new()),
        }
    }

    pub fn live_meter(
        &self,
        key: MeterKey,
        source: MeterSource,
        vertical: bool,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveMeterView> {
        let mut map = self.meters.borrow_mut();
        if let Some(entry) = map.get(&key) {
            entry.source.set(source);
            return entry.entity.clone();
        }
        let cell = Rc::new(Cell::new(source));
        let store = self.store.clone();
        let entity = cx.new(|cx| LiveMeterView::new(store, cell.clone(), vertical, cx));
        map.insert(
            key,
            CachedMeter {
                entity: entity.clone(),
                source: cell,
            },
        );
        entity
    }

    pub fn live_gr_bar(
        &self,
        channel_id: ChannelId,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveGrBarView> {
        let mut map = self.gr_bars.borrow_mut();
        if let Some(ent) = map.get(&channel_id) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LiveGrBarView::new(store, channel_id, cx));
        map.insert(channel_id, ent.clone());
        ent
    }

    pub fn live_gate_badge(
        &self,
        channel_id: ChannelId,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveGateBadgeView> {
        let mut map = self.gate_badges.borrow_mut();
        if let Some(ent) = map.get(&channel_id) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LiveGateBadgeView::new(store, channel_id, cx));
        map.insert(channel_id, ent.clone());
        ent
    }

    pub fn live_peak_badge(
        &self,
        channel_id: ChannelId,
        variant: PeakBadgeVariant,
        cx: &mut Context<MixerView>,
    ) -> Entity<LivePeakBadgeView> {
        let mut map = self.peak_badges.borrow_mut();
        let key = (channel_id, variant);
        if let Some(ent) = map.get(&key) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LivePeakBadgeView::new(store, channel_id, variant, cx));
        map.insert(key, ent.clone());
        ent
    }

    pub fn live_studio_spectrum(
        &self,
        selected_channel: bool,
        style: SpectrumStyle,
    ) -> Entity<LiveStudioSpectrumView> {
        self.studio_spectrum_cfg.set(StudioSpectrumCfg {
            selected_channel,
            style,
        });
        self.studio_spectrum.clone()
    }

    pub fn live_recorder_meter(
        &self,
        source: RecordingSource,
        pro: bool,
    ) -> Entity<LiveRecorderMeterView> {
        self.recorder_cfg.set(RecorderMeterCfg { source, pro });
        self.recorder_meter.clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn live_capsule_fader(
        &self,
        key: CapsuleKey,
        id: impl Into<ElementId>,
        ratio: f32,
        source: Option<MeterSource>,
        dimmed: bool,
        compact: bool,
        cx: &mut Context<MixerView>,
        on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let ratio = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let vis = CapsuleVisual {
            source,
            ratio,
            dimmed,
            compact,
        };
        let (entity, bounds) = {
            let mut map = self.capsules.borrow_mut();
            if let Some(entry) = map.get(&key) {
                entry.visual.set(vis);
                (entry.entity.clone(), entry.bounds.clone())
            } else {
                let visual_cell = Rc::new(Cell::new(vis));
                let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
                let store = self.store.clone();
                let entity = cx.new(|cx| {
                    LiveCapsuleView::new(store, visual_cell.clone(), bounds_cell.clone(), cx)
                });
                map.insert(
                    key,
                    CachedCapsule {
                        entity: entity.clone(),
                        visual: visual_cell,
                        bounds: bounds_cell.clone(),
                    },
                );
                (entity, bounds_cell)
            }
        };

        let thumb_sz = if compact { COMPACT_THUMB } else { THUMB };
        let handler: SliderHandler = Rc::new(on_input);
        let el = div()
            .id(id)
            .flex_1()
            .min_w(px(60.0))
            .h(px(thumb_sz))
            .cursor_pointer()
            .child(entity);

        slider_gestures(
            el,
            handler,
            bounds,
            move |b, pos| {
                Some(crate::ui::components::capsule_fader::ratio_at_with(
                    b,
                    f32::from(pos.x),
                    thumb_sz,
                ))
            },
            cx,
        )
    }

    /// Drops cached entities for channels or custom mixes that no longer exist.
    pub fn prune(&self, state: &MixerState) {
        let ch_ids: HashSet<ChannelId> = state.channels.iter().map(|c| c.id).collect();
        let mix_ids: HashSet<MixId> = state.custom_mixes.iter().map(|m| m.id).collect();

        self.meters.borrow_mut().retain(|k, _| match k {
            MeterKey::ChannelVertical(id)
            | MeterKey::ChannelHorizontal(id)
            | MeterKey::ChannelMini(id) => ch_ids.contains(id),
            MeterKey::DockCustomMix(id) | MeterKey::RackCustomMix(id) => mix_ids.contains(id),
            MeterKey::DockBus(_) | MeterKey::RackBus(_) | MeterKey::MiniMaster => true,
        });
        self.capsules.borrow_mut().retain(|k, _| match k {
            CapsuleKey::ChannelMaster(id) => ch_ids.contains(id),
            CapsuleKey::ChannelCell(ch_id, col) => {
                ch_ids.contains(ch_id)
                    && match col {
                        MixColumnId::Custom { id } => mix_ids.contains(id),
                        MixColumnId::Monitor | MixColumnId::Stream => true,
                    }
            }
            CapsuleKey::MixHeader(col) => match col {
                MixColumnId::Custom { id } => mix_ids.contains(id),
                MixColumnId::Monitor | MixColumnId::Stream => true,
            },
        });
        self.peak_badges
            .borrow_mut()
            .retain(|(id, _), _| ch_ids.contains(id));
        self.gr_bars
            .borrow_mut()
            .retain(|id, _| ch_ids.contains(id));
        self.gate_badges
            .borrow_mut()
            .retain(|id, _| ch_ids.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::system::settings::ThemeId;

    #[test]
    fn meter_store_eco_mode_defaults_false_and_visual_epoch_tracks_mutations() {
        let dark = Palette::for_theme(ThemeId::ObsidianPro);
        let light = Palette::for_theme(ThemeId::StudioLight);
        let mut store = MeterStore::new(MeterSnapshot::default(), dark);
        assert!(!store.eco_mode);
        assert_eq!(store.visual_epoch, 0);

        // No-op eco / visual syncs must NOT bump visual_epoch.
        store.set_eco_mode(false);
        assert_eq!(store.visual_epoch, 0);
        assert!(!store.sync_visuals(dark, dark.accent, dark.accent));
        assert_eq!(store.visual_epoch, 0);

        // Real eco, visual, peak-reset, and clear mutations each bump visual_epoch.
        store.set_eco_mode(true);
        assert!(store.eco_mode);
        assert_eq!(store.visual_epoch, 1);

        store.set_eco_mode(false);
        assert!(!store.eco_mode);
        assert_eq!(store.visual_epoch, 2);

        assert!(store.sync_visuals(light, light.accent, light.accent));
        assert_eq!(store.visual_epoch, 3);

        store.reset_channel_peak_hold(ChannelId::new());
        assert_eq!(store.visual_epoch, 4);

        store.clear_snapshot();
        assert_eq!(store.visual_epoch, 5);
    }

    #[test]
    fn per_widget_diff_skips_silent_and_unchanged_and_notifies_on_real_changes() {
        let silent = MeterReading::default();
        let mut active = MeterReading {
            peak_left_db: -18.0,
            peak_right_db: -20.0,
            rms_left_db: -24.0,
            rms_right_db: -26.0,
            clipping: false,
            gate_open: true,
            comp_gain_reduction_db: -3.4,
            agc_gain_db: 0.0,
            duck_gain_reduction_db: 0.0,
        };

        // LiveMeterView: silent stays quiet, meaningful level/clip/epoch changes notify.
        let mut meter_last = Some(live_meter_sig(0, MeterSource::MonitorMaster, silent));
        assert!(!should_notify_sig(
            &mut meter_last,
            live_meter_sig(0, MeterSource::MonitorMaster, silent),
        ));
        assert!(should_notify_sig(
            &mut meter_last,
            live_meter_sig(0, MeterSource::MonitorMaster, active),
        ));
        assert!(!should_notify_sig(
            &mut meter_last,
            live_meter_sig(0, MeterSource::MonitorMaster, active),
        ));
        active.clipping = true;
        assert!(should_notify_sig(
            &mut meter_last,
            live_meter_sig(0, MeterSource::MonitorMaster, active),
        ));
        assert!(should_notify_sig(
            &mut meter_last,
            live_meter_sig(1, MeterSource::MonitorMaster, active),
        ));

        // LivePeakBadgeView: silent & sub-0.1 dB noise skip; 0.1 dB / clips / epoch notify.
        let mut peak_last = Some(peak_badge_sig(0, MIN_GAIN_DB, 0));
        assert!(!should_notify_sig(
            &mut peak_last,
            peak_badge_sig(0, -120.0, 0),
        ));
        assert!(should_notify_sig(
            &mut peak_last,
            peak_badge_sig(0, -12.4, 0),
        ));
        assert!(!should_notify_sig(
            &mut peak_last,
            peak_badge_sig(0, -12.42, 0),
        ));
        assert!(should_notify_sig(
            &mut peak_last,
            peak_badge_sig(0, -12.2, 0),
        ));
        assert!(should_notify_sig(
            &mut peak_last,
            peak_badge_sig(0, -12.2, 1),
        ));
        assert!(should_notify_sig(
            &mut peak_last,
            peak_badge_sig(1, -12.2, 1),
        ));

        // LiveGateBadgeView: skips unchanged gate state, notifies on flip or epoch.
        let mut gate_last = Some(gate_badge_sig(0, false));
        assert!(!should_notify_sig(&mut gate_last, gate_badge_sig(0, false)));
        assert!(should_notify_sig(&mut gate_last, gate_badge_sig(0, true)));
        assert!(!should_notify_sig(&mut gate_last, gate_badge_sig(0, true)));
        assert!(should_notify_sig(&mut gate_last, gate_badge_sig(1, true)));

        // LiveGrBarView: skips sub-0.1 dB jitter, notifies on >= 0.1 dB change or epoch.
        let mut gr_last = Some(gr_bar_sig(0, 0.0));
        assert!(!should_notify_sig(&mut gr_last, gr_bar_sig(0, -0.02)));
        assert!(should_notify_sig(&mut gr_last, gr_bar_sig(0, -2.5)));
        assert!(!should_notify_sig(&mut gr_last, gr_bar_sig(0, -2.52)));
        assert!(should_notify_sig(&mut gr_last, gr_bar_sig(1, -2.52)));

        // LiveCapsuleView: source=None never repaints on meter ticks unless visual/epoch changes.
        let mut vis = CapsuleVisual {
            source: None,
            ratio: 0.75,
            dimmed: false,
            compact: false,
        };
        let mut cap_last = Some(capsule_sig(0, vis, Some(silent)));
        assert!(!should_notify_sig(
            &mut cap_last,
            capsule_sig(0, vis, Some(active)),
        ));
        vis.ratio = 0.5;
        assert!(should_notify_sig(
            &mut cap_last,
            capsule_sig(0, vis, Some(active)),
        ));
        vis.source = Some(MeterSource::MonitorMaster);
        assert!(should_notify_sig(
            &mut cap_last,
            capsule_sig(0, vis, Some(silent)),
        ));
        assert!(should_notify_sig(
            &mut cap_last,
            capsule_sig(0, vis, Some(active)),
        ));

        // LiveRecorderMeterView: silent stays quiet, level or cfg changes notify.
        let rec_cfg = RecorderMeterCfg {
            source: RecordingSource::Stream,
            pro: true,
        };
        let mut rec_last = Some(recorder_meter_sig(0, rec_cfg, silent));
        assert!(!should_notify_sig(
            &mut rec_last,
            recorder_meter_sig(0, rec_cfg, silent),
        ));
        assert!(should_notify_sig(
            &mut rec_last,
            recorder_meter_sig(0, rec_cfg, active),
        ));

        // LiveSpectrumView & LiveStudioSpectrumView: silent & Eco stay quiet, band energy notifies.
        let zero_spec = SpectrumData::default();
        let mut hot_spec = SpectrumData::default();
        hot_spec.bands_db[4] = -18.0;
        hot_spec.peaks_db[4] = -15.0;

        let mut spec_last = Some(live_spectrum_sig(0, false, false, &zero_spec));
        assert!(!should_notify_sig(
            &mut spec_last,
            live_spectrum_sig(0, false, false, &zero_spec),
        ));
        assert!(should_notify_sig(
            &mut spec_last,
            live_spectrum_sig(0, false, false, &hot_spec),
        ));
        assert!(!should_notify_sig(
            &mut spec_last,
            live_spectrum_sig(0, false, false, &hot_spec),
        ));

        let studio_cfg = StudioSpectrumCfg {
            selected_channel: false,
            style: SpectrumStyle::Bars,
        };
        let mut studio_last = Some(live_studio_spectrum_sig(0, true, studio_cfg, &zero_spec));
        // Eco mode ignores live FFT data completely.
        assert!(!should_notify_sig(
            &mut studio_last,
            live_studio_spectrum_sig(0, true, studio_cfg, &hot_spec),
        ));
        // Switching out of Eco mode or changing style/epoch notifies immediately.
        assert!(should_notify_sig(
            &mut studio_last,
            live_studio_spectrum_sig(1, false, studio_cfg, &hot_spec),
        ));
    }

    #[test]
    fn wake_suppression_blocks_before_deadline_and_clears_after_expiry() {
        let now = web_time::Instant::now();
        let cell = Cell::new(None);
        assert!(!is_wake_suppressed(&cell, now));

        let deadline = now + Duration::from_millis(250);
        cell.set(Some(deadline));
        assert!(is_wake_suppressed(&cell, now + Duration::from_millis(100)));
        assert_eq!(cell.get(), Some(deadline));

        assert!(!is_wake_suppressed(&cell, deadline));
        assert_eq!(cell.get(), None);
    }
}
