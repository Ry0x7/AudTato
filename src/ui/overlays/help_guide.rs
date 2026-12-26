//! `?` / F1 Guide overlay: five tabs of plain-English feature cards plus the keyboard map.
//! Uses the proven two-sibling backdrop pattern (occluding scrim + card sibling with its own
//! `help_scroll` handle) so wheel events never bleed into the mixer or lock the card.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton,
};

use crate::ui::components::controls::{button, primary_button, segmented, ViewAction};
use crate::ui::design::icons::{brand_mark, GEAR, ROUTING, WAVE};
use crate::ui::design::theme::{modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::model::NavPage;
use crate::ui::state::{clamp_scroll_y, MixerView};

/// Guide tabs, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HelpTab {
    #[default]
    QuickStart,
    MixerAudio,
    FxSpatial,
    VirtualSinks,
    Shortcuts,
}

/// One guide entry: title and body.
pub struct HelpCard {
    pub title: &'static str,
    pub body: &'static str,
}

const fn card(title: &'static str, body: &'static str) -> HelpCard {
    HelpCard { title, body }
}

const QUICK_START: [HelpCard; 8] = [
    card("Run the Setup Wizard", "It sets up your headphones, mic and Discord in four steps. The button below opens it again."),
    card("My Mix and Stream Mix", "Every channel has two faders. My Mix is what you hear. Stream Mix is what your stream and recordings get. Link them to move both at once."),
    card("Wave Link and Potato", "Two mixer layouts, switched at the top of the Mixer. Each one keeps its own channels, routing and settings."),
    card("Hearing", "Picks what you listen to: My Mix, Stream or Both. Space switches between them."),
    card("Add a channel", "Click Create channel to give an app, mic or device its own fader. Auto-Separate Apps does it for every app that's playing."),
    card("Apps inside a channel", "In Potato, virtual channels show a slider for each app they carry. Open shows them all in a bigger window."),
    card("Themes", "Pick a theme and accent color in Settings."),
    card("Saving and updates", "Your setup saves by itself. AudTato checks for updates only if you turn that on in Settings."),
];

const MIXER_AUDIO: [HelpCard; 6] = [
    card("Dual Output", "Play My Mix on your headset, your speakers or both. Ctrl+Shift+O switches between them."),
    card("Audiophile Mode", "Plays music channels without effects, at 48 or 96 kHz where your device allows it."),
    card("More mixes", "Add up to 8 mixes of your own, each with its own device, volume and mute."),
    card("Move from another app", "AudTato finds your Voicemeeter or Wave Link 3 setup and shows what comes over before anything changes. You can undo it. Start in Setup Wizard or Settings."),
    card("Soundboard", "Play clips from pads or global shortcuts, to My Mix, Stream or both."),
    card("Recorder", "Records any mix to a WAV file. Play it back or open its folder on the Recorder page."),
];

const FX_SPATIAL: [HelpCard; 7] = [
    card(
        "EQ",
        "Eight bands plus a low-cut filter. Drag the points on the curve.",
    ),
    card(
        "Spectrum",
        "Shows which frequencies the selected channel is playing.",
    ),
    card(
        "Noise removal",
        "Removes fans, keyboards and room hum from your mic.",
    ),
    card(
        "De-esser, gate, compressor and limiter",
        "The de-esser softens sharp S sounds. The other three keep your volume steady.",
    ),
    card(
        "Tone and pan pad",
        "Drag one point to make a channel warmer, brighter, or move it left or right.",
    ),
    card(
        "3D and 8D sound",
        "Places a channel around your head. The 8D presets move it in a circle.",
    ),
    card(
        "VST3, VST2 and CLAP plugins",
        "If a plugin crashes AudTato, the next start skips it.",
    ),
];

const VIRTUAL_SINKS: [HelpCard; 4] = [
    card("Capturing apps", "AudTato uses Windows' own app capture, so it doesn't need a driver."),
    card("Keep Wave Link, Voicemeeter or Sonar installed", "Close them and turn off their start with Windows. AudTato uses their virtual audio devices to keep apps apart."),
    card("Your mic in Discord and OBS", "The Setup Wizard makes a mix called MicFX with only your mic and its effects, and sends it to a virtual cable. Pick that cable as the microphone in Discord or OBS."),
    card("One VB-Cable is enough", "The free VB-Cable covers Discord and OBS together."),
];

const SHORTCUT_CARDS: [HelpCard; 2] = [
    card("Global shortcuts",
        "Mic mute, recording, Mini Mode, sound pads and more also work while you're in another app. Change them in Settings.",
    ),
    card("Faders and sliders",
        "Double-click to reset. Shift + scroll for small steps.",
    ),
];

/// `(key cap, gpui key name, shift, action)` rows; tests keep them in sync with the mapper.
pub const SHORTCUTS: [(&str, &str, bool, &str); 10] = [
    ("F1", "f1", false, "Open or close this Guide"),
    (
        "Space",
        "space",
        false,
        "Switch what you hear: My Mix, Stream or Both",
    ),
    ("M", "m", false, "Mute the selected channel in My Mix"),
    (
        "Shift + M",
        "m",
        true,
        "Mute the selected channel in Stream Mix",
    ),
    ("S", "s", false, "Solo the selected channel"),
    ("L", "l", false, "Link My Mix and Stream faders"),
    (
        "B",
        "b",
        false,
        "Turn the selected channel's effects on or off",
    ),
    ("↑ / ↓", "up", false, "My Mix volume up or down by 1.5 dB"),
    ("← / →", "left", false, "Select the previous / next channel"),
    ("Esc", "escape", false, "Close menus, panels and this Guide"),
];

impl HelpTab {
    pub const ALL: [Self; 5] = [
        Self::QuickStart,
        Self::MixerAudio,
        Self::FxSpatial,
        Self::VirtualSinks,
        Self::Shortcuts,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::QuickStart => "Quick Start",
            Self::MixerAudio => "Mixer",
            Self::FxSpatial => "Effects",
            Self::VirtualSinks => "Virtual devices",
            Self::Shortcuts => "Shortcuts",
        }
    }

    pub fn cards(self) -> &'static [HelpCard] {
        match self {
            Self::QuickStart => &QUICK_START,
            Self::MixerAudio => &MIXER_AUDIO,
            Self::FxSpatial => &FX_SPATIAL,
            Self::VirtualSinks => &VIRTUAL_SINKS,
            Self::Shortcuts => &SHORTCUT_CARDS,
        }
    }

    /// `?` / F1 toggle: closed opens on Quick Start, open closes.
    pub const fn toggle(open: Option<Self>) -> Option<Self> {
        match open {
            Some(_) => None,
            None => Some(Self::QuickStart),
        }
    }
}

impl MixerView {
    pub(crate) fn toggle_help(&mut self, cx: &mut Context<Self>) {
        if self.mini_mode || self.onboarding.is_some() {
            return;
        }
        self.help = HelpTab::toggle(self.help);
        if self.help.is_some() {
            self.popover = None;
            self.fx_sheet = None;
            self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
            self.help_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
        cx.notify();
    }

    pub(crate) fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help.take().is_some() {
            cx.notify();
        }
    }

    fn set_help_tab(&mut self, tab: HelpTab, cx: &mut Context<Self>) {
        if self.help.is_some() && self.help != Some(tab) {
            self.help = Some(tab);
            self.help_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    pub(crate) fn render_help_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tab = self.help?;
        let p = self.palette();
        let dark = p.is_dark;

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(brand_mark(48.0, &p))
            .child(
                div().flex().flex_col().gap(px(2.0)).child(
                    div()
                        .text_size(px(TEXT_PAGE_TITLE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Guide"),
                ),
            );

        let tabs = segmented(
            "help-tabs",
            HelpTab::ALL
                .into_iter()
                .map(|t| {
                    let act: ViewAction = Rc::new(move |v, cx| v.set_help_tab(t, cx));
                    (t.label().into(), t == tab, act)
                })
                .collect(),
            &p,
            cx,
        );

        let list = tab
            .cards()
            .iter()
            .fold(div().w_full().flex_none().flex().flex_col(), |list, c| {
                list.child(help_row(c, &p))
            });
        let body = div()
            .id("help-scroll")
            .w_full()
            .max_h(px(400.0))
            .overflow_y_scroll()
            .track_scroll(&self.help_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.help_scroll);
                cx.stop_propagation();
            }))
            .pr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .when(tab == HelpTab::Shortcuts, |d| d.child(shortcut_table(&p)))
            .child(list);

        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(12.0))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button("help-wizard", Some(WAVE), "Setup Wizard", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.open_onboarding(cx);
                            })),
                    )
                    .child(
                        button("help-routing", Some(ROUTING), "Open Routing", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.navigate(NavPage::Routing, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        button("help-settings", Some(GEAR), "Open Settings", &p)
                            .h(px(32.0))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.help = None;
                                v.navigate(NavPage::Settings, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                primary_button("help-done", "Done", &p)
                    .h(px(32.0))
                    .on_click(cx.listener(|v, _, _, cx| v.close_help(cx))),
            );

        Some(
            div()
                .id("help-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("help-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|v, _, _, cx| v.close_help(cx))),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("help-card")
                                .w(px(720.0))
                                .overflow_hidden()
                                .rounded(px(14.0))
                                .bg(opaque(p.bg_surface))
                                .border_1()
                                .border_color(p.border_subtle)
                                .shadow(modal_shadows(dark))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_none()
                                        .h(px(1.0))
                                        .w_full()
                                        .bg(specular_top_rim(dark)),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(28.0))
                                        .py(px(24.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .w_full()
                                                .flex_none()
                                                .flex()
                                                .justify_center()
                                                .child(tabs),
                                        )
                                        .child(body)
                                        .child(footer),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("help-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(190))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }
}

/// Title on the left, what it does on the right.
fn help_row(c: &HelpCard, p: &Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .gap(px(20.0))
        .border_b_1()
        .border_color(p.border_subtle)
        .text_size(px(TEXT_CONTROL))
        .child(
            div()
                .w(px(180.0))
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(c.title),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_color(p.text_secondary)
                .child(c.body),
        )
}

/// Key-cap table for the console's in-window shortcuts.
fn shortcut_table(p: &Palette) -> Div {
    SHORTCUTS.iter().fold(
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_inset)
            .px(px(14.0))
            .py(px(6.0)),
        |table, (cap, _, _, action)| {
            table.child(
                div()
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div().w(px(96.0)).flex_none().child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(RADIUS_CONTROL - 2.0))
                                .bg(p.bg_elevated)
                                .text_size(px(TEXT_CAPTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(*cap),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_secondary)
                            .child(*action),
                    ),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::model::map_keystroke_to_action;

    #[test]
    fn help_tabs_have_unique_labels_and_content() {
        let labels: std::collections::HashSet<&str> =
            HelpTab::ALL.into_iter().map(HelpTab::label).collect();
        assert_eq!(labels.len(), HelpTab::ALL.len());
        for tab in HelpTab::ALL {
            assert!(!tab.cards().is_empty(), "{tab:?}");
            assert!(tab
                .cards()
                .iter()
                .all(|c| !c.title.is_empty() && !c.body.is_empty()));
        }
        assert_eq!(HelpTab::default(), HelpTab::QuickStart);
    }

    #[test]
    fn help_toggle_opens_on_quick_start_and_closes_from_any_tab() {
        assert_eq!(HelpTab::toggle(None), Some(HelpTab::QuickStart));
        for tab in HelpTab::ALL {
            assert_eq!(HelpTab::toggle(Some(tab)), None);
        }
    }

    #[test]
    fn documented_shortcuts_match_the_live_key_mapper() {
        for (cap, key, shift, _) in SHORTCUTS {
            assert!(map_keystroke_to_action(key, shift).is_some(), "{cap}");
        }
    }
}
