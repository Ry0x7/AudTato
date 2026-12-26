//! The six sidebar pages plus the mixer channel cards.

pub mod channel_card;
pub mod effects;
pub mod matrix_mixer;
pub mod mixer;
pub mod recorder;
pub mod routing;
pub mod settings;
pub mod soundboard;

use gpui::{div, prelude::*, px, Div, FontWeight, SharedString, Stateful};

use crate::ui::design::typography::TEXT_PAGE_TITLE;

/// Shown on the Mixer and Routing pages while `MeterSnapshot::system_paused` is set.
pub(crate) const SYSTEM_PAUSED_MESSAGE: &str = "System Audio is off while Voicemeeter is open, because Voicemeeter plays AudTato's sound back and it builds up into a loud buzz. Close Voicemeeter (also in the tray) to hear it again.";

/// Shared "studio air" page scaffold: a scrolling canvas (28px sides, 24px top/bottom) around
/// a centered 1020px column whose sections sit 22px apart.
pub(crate) fn page_scaffold(id: &'static str, column: Div) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_y_scroll()
        .px(px(28.0))
        .py(px(24.0))
        .child(column)
}

/// Centered 1020px page column with 22px section rhythm (pair with [`page_scaffold`]).
pub(crate) fn page_column() -> Div {
    div()
        .w_full()
        .max_w(px(1020.0))
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(22.0))
}

pub(crate) fn page_title(title: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(TEXT_PAGE_TITLE))
        .font_weight(FontWeight::BOLD)
        .child(title.into())
}
