//! Room presets change only the two cleanup stages. Selection follows the actual DSP settings.

use super::{fx_card, fx_focus, fx_switch, next_linear, param_slider_row};
use crate::domain::models::{
    ChannelState, DspChainConfig, NoiseGateConfig, NoiseSuppressionConfig, MAX_GATE_ATTACK_MS,
    MAX_GATE_HOLD_MS, MAX_GATE_HYSTERESIS_DB, MAX_GATE_RANGE_DB, MAX_GATE_RELEASE_MS,
    MAX_GATE_THRESHOLD_DB, MIN_GATE_ATTACK_MS, MIN_GATE_HOLD_MS, MIN_GATE_HYSTERESIS_DB,
    MIN_GATE_RANGE_DB, MIN_GATE_RELEASE_MS, MIN_GATE_THRESHOLD_DB,
};
use crate::ui::components::controls::toggle_pill;
use crate::ui::components::live_meters::{MeterKey, MeterSource};
use crate::ui::design::icons::{icon, CHECK};
use crate::ui::design::theme::{ink_on, Palette};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION};
use crate::ui::model::range_to_ratio;
use crate::ui::state::MixerView;
use gpui::{div, prelude::*, px, Context, Div, FontWeight};

#[derive(Clone, Copy)]
enum CleanupPreset {
    Gentle,
    Balanced,
    NoisyRoom,
}

impl CleanupPreset {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Gentle, "Gentle"),
        (Self::Balanced, "Balanced"),
        (Self::NoisyRoom, "Noisy room"),
    ];

    fn settings(self) -> (NoiseSuppressionConfig, NoiseGateConfig) {
        let (strength, threshold_db, range_db, hold_ms, release_ms) = match self {
            Self::Gentle => (0.35, -55.0, -12.0, 180.0, 260.0),
            Self::Balanced => (0.65, -48.0, -24.0, 140.0, 200.0),
            Self::NoisyRoom => (0.90, -40.0, -48.0, 120.0, 160.0),
        };
        (
            NoiseSuppressionConfig {
                enabled: true,
                strength,
            },
            NoiseGateConfig {
                enabled: true,
                threshold_db,
                range_db,
                hold_ms,
                release_ms,
                ..NoiseGateConfig::default()
            },
        )
    }

    fn apply(self, dsp: &mut DspChainConfig) {
        (dsp.noise_suppression, dsp.noise_gate) = self.settings();
    }

    fn matches(self, dsp: &DspChainConfig) -> bool {
        self.settings() == (dsp.noise_suppression, dsp.noise_gate)
    }
}

fn close_threshold(gate: NoiseGateConfig) -> f32 {
    gate.threshold_db - gate.hysteresis_db
}

impl MixerView {
    pub(crate) fn render_mic_cleanup(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let dsp = &ch.dsp_chain;
        let ns = dsp.noise_suppression;
        let gate = dsp.noise_gate;
        let mut presets = div().flex().flex_wrap().gap(px(6.0));
        for (i, (preset, label)) in CleanupPreset::ALL.into_iter().enumerate() {
            let selected = preset.matches(dsp);
            presets = presets.child(
                fx_focus(
                    toggle_pill(("cleanup-preset", i), label, selected, p.accent, p),
                    p,
                )
                .aria_label(label)
                .aria_toggled(selected.into())
                .h(px(30.0))
                .w(px(116.0))
                .px(px(8.0))
                .gap(px(5.0))
                .text_size(px(TEXT_CONTROL))
                .when(selected, |d| d.child(icon(CHECK, 14.0, ink_on(p.accent))))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.mutate_channel_dsp(id, |d| preset.apply(d), cx);
                })),
            );
        }

        let heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(TEXT_SECTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Mic cleanup"),
            )
            .child(presets);

        // Use a separate cache slot in the sheet, where the mixer is still mounted behind it.
        let meter_key = if self.fx_sheet.is_some() {
            MeterKey::ChannelMini(id)
        } else {
            MeterKey::ChannelHorizontal(id)
        };
        let meter = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .text_size(px(TEXT_CONTROL))
            .text_color(p.text_secondary)
            .child("Channel output · L/R")
            .child(
                div()
                    .flex_1()
                    .min_w(px(60.0))
                    .child(self.meter_cache.live_meter(
                        meter_key,
                        MeterSource::Channel(id),
                        false,
                        cx,
                    )),
            )
            .child("Gate")
            .map(|d| {
                if dsp.dsp_bypass {
                    d.child("Bypassed")
                } else if !gate.enabled {
                    d.child("Off")
                } else if !self.engine_status.running {
                    d.child("Offline")
                } else {
                    d.child(self.meter_cache.live_gate_badge(id, cx))
                }
            });

        let column = || {
            div()
                .flex_1()
                .min_w(px(262.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
        };
        let label = |title: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(TEXT_CONTROL))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        };
        let hint = || {
            div()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_secondary)
        };
        let suppression = column()
            .child(label("Noise suppression").child(fx_switch(
                "eff-rnnoise-sw",
                ns.enabled,
                "Noise suppression",
                p,
                cx,
                move |v, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| d.noise_suppression.enabled = !d.noise_suppression.enabled,
                        cx,
                    )
                },
            )))
            .child(hint().child(
                if matches!(self.engine_status.sample_rate, 48_000 | 96_000) {
                    "Reduce steady background noise while you speak."
                } else {
                    "Set the engine to 48 or 96 kHz to use noise suppression."
                },
            ))
            .child(param_slider_row(
                "eff-rnnoise-str",
                "Strength",
                format!("{:.0}%", ns.strength * 100.0),
                ns.strength,
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            let strength = &mut d.noise_suppression.strength;
                            *strength = next_linear(
                                input,
                                *strength,
                                0.0,
                                1.0,
                                0.01,
                                NoiseSuppressionConfig::default().strength,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(label("Noise gate").mt(px(6.0)).child(fx_switch(
                "eff-gate-sw",
                gate.enabled,
                "Noise gate",
                p,
                cx,
                move |v, cx| {
                    v.mutate_channel_dsp(id, |d| d.noise_gate.enabled = !d.noise_gate.enabled, cx)
                },
            )))
            .child(hint().child("Lower the threshold if quiet words cut out."))
            .child(param_slider_row(
                "eff-gate-th",
                "Threshold",
                format!("{:.1} dB", gate.threshold_db),
                range_to_ratio(
                    gate.threshold_db,
                    MIN_GATE_THRESHOLD_DB,
                    MAX_GATE_THRESHOLD_DB,
                ),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            let threshold = &mut d.noise_gate.threshold_db;
                            *threshold = next_linear(
                                input,
                                *threshold,
                                MIN_GATE_THRESHOLD_DB,
                                MAX_GATE_THRESHOLD_DB,
                                0.5,
                                NoiseGateConfig::default().threshold_db,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(hint().child(format!(
                "Opens at {:.1} dBFS · Closes below {:.1} dBFS",
                gate.threshold_db,
                close_threshold(gate)
            )));

        type GateField = fn(&mut NoiseGateConfig) -> &mut f32;
        let mut gate_slider = |name: &'static str, field: GateField, min, max, step, unit: &str| {
            let mut current = gate;
            let value = *field(&mut current);
            let reset = *field(&mut NoiseGateConfig::default());
            let readout = if step < 1.0 {
                format!("{value:.1} {unit}")
            } else {
                format!("{value:.0} {unit}")
            };
            param_slider_row(
                name,
                name,
                readout,
                range_to_ratio(value, min, max),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            let param = field(&mut d.noise_gate);
                            *param = next_linear(input, *param, min, max, step, reset);
                        },
                        cx,
                    );
                },
            )
        };
        let tuning = column()
            .child(label("Gate timing and depth"))
            .child(gate_slider(
                "Attack",
                |g| &mut g.attack_ms,
                MIN_GATE_ATTACK_MS,
                MAX_GATE_ATTACK_MS,
                0.1,
                "ms",
            ))
            .child(gate_slider(
                "Hold",
                |g| &mut g.hold_ms,
                MIN_GATE_HOLD_MS,
                MAX_GATE_HOLD_MS,
                5.0,
                "ms",
            ))
            .child(gate_slider(
                "Release",
                |g| &mut g.release_ms,
                MIN_GATE_RELEASE_MS,
                MAX_GATE_RELEASE_MS,
                5.0,
                "ms",
            ))
            .child(gate_slider(
                "Hysteresis",
                |g| &mut g.hysteresis_db,
                MIN_GATE_HYSTERESIS_DB,
                MAX_GATE_HYSTERESIS_DB,
                0.5,
                "dB",
            ))
            .child(gate_slider(
                "Range",
                |g| &mut g.range_db,
                MIN_GATE_RANGE_DB,
                MAX_GATE_RANGE_DB,
                1.0,
                "dB",
            ))
            .child(label("Ignore bass in detector").child(fx_switch(
                "eff-gate-hpf",
                gate.sidechain_hpf,
                "Ignore bass in detector",
                p,
                cx,
                move |v, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| d.noise_gate.sidechain_hpf = !d.noise_gate.sidechain_hpf,
                        cx,
                    )
                },
            )));

        fx_card(p)
            .gap(px(14.0))
            .child(heading)
            .when(dsp.dsp_bypass, |d| {
                d.child(
                    hint()
                        .child("Built-in effects are bypassed. Turn them on to hear your changes."),
                )
            })
            .child(meter)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(20.0))
                    .child(suppression)
                    .child(tuning),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::validation::validate_dsp_chain;

    #[test]
    fn cleanup_presets_are_valid_progressive_and_preserve_every_other_stage() {
        let mut original = DspChainConfig {
            dsp_bypass: true,
            ..Default::default()
        };
        original.compressor.enabled = true;
        original.eq.enabled = true;
        let mut dsp = original;
        let mut previous = (0.0, MIN_GATE_THRESHOLD_DB, 0.0);
        for (preset, _) in CleanupPreset::ALL {
            preset.apply(&mut dsp);
            validate_dsp_chain(&dsp).unwrap();
            assert!(preset.matches(&dsp));
            let gate = dsp.noise_gate;
            assert!(dsp.noise_suppression.enabled && gate.enabled);
            assert!(dsp.noise_suppression.strength > previous.0);
            assert!(gate.threshold_db > previous.1 && gate.range_db < previous.2);
            previous = (
                dsp.noise_suppression.strength,
                gate.threshold_db,
                gate.range_db,
            );
            assert_eq!(
                dsp,
                DspChainConfig {
                    noise_gate: gate,
                    noise_suppression: dsp.noise_suppression,
                    ..original
                }
            );
            dsp.noise_gate.hold_ms += 5.0;
            assert!(!preset.matches(&dsp));
        }
    }

    #[test]
    fn close_threshold_preserves_hysteresis_at_the_minimum_open_threshold() {
        let mut gate = NoiseGateConfig::default();
        assert_eq!(close_threshold(gate), -49.0);
        gate.threshold_db = MIN_GATE_THRESHOLD_DB;
        assert_eq!(close_threshold(gate), -100.0);
    }
}
