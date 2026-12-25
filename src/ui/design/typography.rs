//! Studio typography: UI and numeric-readout font families plus the 5-step type scale.
//!
//! Unknown families fall back through GPUI's platform stack (which includes Segoe UI on
//! Windows), so older Windows builds without Segoe UI Variable still render cleanly.

use std::sync::{Arc, LazyLock};

use gpui::FontFeatures;

/// Interface face (Windows 11 optical-size "Text" cut of Segoe UI Variable).
#[cfg(not(target_family = "wasm"))]
pub const UI_FONT_FAMILY: &str = "Segoe UI Variable Text";
/// A browser has no Segoe UI, so the web demo brings Microsoft's open font with the same metrics.
#[cfg(target_family = "wasm")]
pub const UI_FONT_FAMILY: &str = "Selawik";
/// Numeric readouts: dB, Hz, %, timers, byte sizes.
pub const MONO_FONT_FAMILY: &str = "Cascadia Mono";

// Type scale (px). Weights: titles SEMIBOLD, body/control/caption MEDIUM.
pub const TEXT_PAGE_TITLE: f32 = 20.0;
pub const TEXT_SECTION: f32 = 15.0;
pub const TEXT_BODY: f32 = 14.0;
pub const TEXT_CONTROL: f32 = 13.0;
pub const TEXT_CAPTION: f32 = 11.5;

/// Every face of the web demo: a browser app can only draw text in fonts it brings along.
#[cfg(target_family = "wasm")]
pub fn web_fonts() -> Vec<std::borrow::Cow<'static, [u8]>> {
    vec![
        include_bytes!("../../../web/fonts/selawk.ttf").into(),
        include_bytes!("../../../web/fonts/selawksb.ttf").into(),
        include_bytes!("../../../web/fonts/selawkb.ttf").into(),
        include_bytes!("../../../web/fonts/CascadiaMono-Regular.ttf").into(),
        include_bytes!("../../../web/fonts/CascadiaMono-SemiBold.ttf").into(),
    ]
}

/// Shared OpenType `tnum` feature list for live dB, Hz, byte-size, and timer readouts.
pub fn tabular_nums() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)])));
    TNUM.clone()
}
