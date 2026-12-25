//! Moving in from Voicemeeter or Wave Link 3: shows what was found, what comes over and what
//! doesn't before anything changes, then what to do next and a way back.

use std::path::PathBuf;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, AnyElement, Context, Div,
    ElementId, FontWeight, IntoElement, MouseButton, SharedString,
};
use tracing::warn;

use crate::audio::app_discovery::display_name;
use crate::domain::models::{AudioDeviceInfo, AudioSource, MixColumnId, MixerSnapshot};
use crate::domain::setup_import::{SetupImport, SetupImportSummary};
use crate::plugins::scan_plugins;
use crate::system::settings::{MixerLayout, UserSettings};
use crate::system::setup_files::{
    read_setup_file, setup_file_label, setup_profile_name, voicemeeter_is_running,
};
use crate::system::state_store::{
    default_state_path, flush_mixer_state, load_workspace_snapshot, save_workspace_snapshot,
    workspace_state_path, MixerWorkspace,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{button, primary_button};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, CHECK, DOWNLOAD, FOLDER, SHIELD_CHECK, SLIDERS,
};
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_MODAL};
use crate::ui::design::typography::{TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::model::{device_display_name, UiMode};
use crate::ui::overlays::onboarding::OnboardingState;
use crate::ui::overlays::popovers::ToastKind;
use crate::ui::state::MixerView;

/// One setup on its way in.
pub(crate) struct MoveIn {
    step: Step,
    /// The setup wizard as it was, when the move started there.
    wizard: Option<OnboardingState>,
}

enum Step {
    Busy(&'static str),
    Failed(String),
    Review {
        setup: Box<SetupImport>,
        profile_name: String,
        /// The file, when Voicemeeter is open and may hold newer changes than it.
        outdated: Option<PathBuf>,
    },
    Done(Box<Done>),
}

struct Done {
    app: &'static str,
    profile_name: String,
    next_steps: Vec<(String, String)>,
    undo: Undo,
}

/// Everything the move replaced, exactly as it was.
struct Undo {
    mixer: MixerSnapshot,
    active_profile: Option<String>,
    settings: UserSettings,
    workspace: MixerWorkspace,
    replaced: Option<MixerSnapshot>,
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// What a channel plays, in the words people use for it.
fn source_words(source: &AudioSource, devices: &[AudioDeviceInfo]) -> String {
    match source {
        AudioSource::None => "Nothing yet".into(),
        AudioSource::DefaultInput => "Default microphone".into(),
        AudioSource::DefaultSystemLoopback => "Everything Windows plays".into(),
        AudioSource::InputDevice { device_id } | AudioSource::LoopbackDevice { device_id } => {
            device_display_name(Some(device_id), devices, "Audio device")
        }
        AudioSource::Application { process_name, .. } => display_name(process_name),
    }
}

/// What the user still has to do by hand after the move, as (title, details).
fn next_steps(setup: &SetupImport, missing_effects: &[String]) -> Vec<(String, String)> {
    let app = if setup.master.voicemeeter_mode {
        "Voicemeeter"
    } else {
        "Wave Link"
    };
    let mut steps = vec![(
        format!("Close {app}, but keep it installed"),
        format!(
            "Quit it from its icon next to the clock and turn off its start with Windows. If both apps run, you hear everything twice or a loud buzz. AudTato keeps using {app}'s audio devices."
        ),
    )];
    steps.push(match &setup.auto_wired_mic_output {
        Some(device) => (
            "Change the microphone in Discord and OBS".into(),
            format!("Pick \"{device}\". {app}'s own microphone goes quiet once {app} is closed."),
        ),
        None => (
            "Change the microphone in Discord and OBS".into(),
            format!(
                "Pick your real microphone. {app}'s own one goes quiet once {app} is closed. To send your AudTato mic there instead, install the free VB-Cable and pick it in Routing."
            ),
        ),
    });
    if !setup.unmatched_devices.is_empty() {
        steps.push((
            "Pick a device where one was missing".into(),
            format!(
                "Not found on this PC: {}.",
                setup.unmatched_devices.join(", ")
            ),
        ));
    }
    if !missing_effects.is_empty() {
        steps.push((
            "Add these effects yourself".into(),
            format!(
                "Not found among this PC's plugins: {}. AudTato has its own noise removal, EQ and compressor under Effects.",
                missing_effects.join(", ")
            ),
        ));
    }
    steps
}

impl MixerView {
    /// Reads `path` and shows what would come over. Nothing changes yet.
    pub(crate) fn review_setup_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.popover = None;
        self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
        self.move_in = Some(MoveIn {
            step: Step::Busy("Reading your setup…"),
            wizard: None,
        });
        cx.notify();
        let service = self.service.clone();
        let known = self.devices.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let devices = service.list_devices().unwrap_or(known);
                    let setup = read_setup_file(&path, &devices);
                    let profile_name = setup_profile_name(&path);
                    // A file they saved themselves is what they want, open or not.
                    let outdated = profile_name.is_empty()
                        && matches!(&setup, Ok(s) if s.master.voicemeeter_mode)
                        && voicemeeter_is_running();
                    (setup, profile_name, outdated.then_some(path), devices)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (setup, profile_name, outdated, devices) = result;
                view.devices = devices;
                view.set_move_in_step(
                    match setup {
                        Ok(setup) => Step::Review {
                            setup: Box::new(setup),
                            profile_name,
                            outdated,
                        },
                        Err(why) => Step::Failed(why),
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Lets the user find a Voicemeeter or Wave Link file themselves.
    pub(crate) fn pick_setup_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a Voicemeeter .xml or Wave Link 3 Settings.json".into()),
        });
        cx.spawn(async move |this, cx| match rx.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    let _ = this.update(cx, |view, cx| view.review_setup_file(path, cx));
                }
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |view, cx| {
                    view.push_toast(
                        format!("Could not open file picker: {err}"),
                        ToastKind::Error,
                        cx,
                    );
                });
            }
            _ => {}
        })
        .detach();
    }

    fn set_move_in_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(move_in) = &mut self.move_in {
            move_in.step = step;
            self.sheet_nonce = self.sheet_nonce.wrapping_add(1);
        }
        cx.notify();
    }

    /// Applies the reviewed setup. The mixer as it was goes into a profile first.
    fn bring_setup_over(&mut self, cx: &mut Context<Self>) {
        let Some(MoveIn {
            step:
                Step::Review {
                    setup,
                    profile_name,
                    ..
                },
            ..
        }) = self.move_in.take()
        else {
            return;
        };
        self.move_in = Some(MoveIn {
            step: Step::Busy("Bringing it over…"),
            wizard: self.onboarding.take(),
        });
        cx.notify();

        let state_path = default_state_path();
        let slot = |vm: bool| {
            if vm {
                MixerWorkspace::Voicemeeter
            } else {
                MixerWorkspace::WaveLink
            }
        };
        let live = self.service.state_snapshot();
        let (from_vm, to_vm) = (live.master.voicemeeter_mode, setup.master.voicemeeter_mode);
        if let Err(err) = save_workspace_snapshot(&state_path, slot(from_vm), &live.to_snapshot()) {
            warn!("could not save the current workspace before the import: {err}");
        }
        let replaced = if from_vm == to_vm {
            None
        } else {
            load_workspace_snapshot(&state_path, slot(to_vm)).unwrap_or_default()
        };
        let undo = Undo {
            mixer: live.to_snapshot(),
            active_profile: live.active_profile.clone(),
            settings: self.settings.clone(),
            workspace: slot(to_vm),
            replaced: replaced.clone(),
        };

        let service = self.service.clone();
        let catalog = self.plugin_catalog.clone().filter(|c| !c.is_empty());
        let scan_dirs = self.settings.vst_scan_paths.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let catalog = if setup.effects.is_empty() {
                        catalog
                    } else {
                        Some(catalog.unwrap_or_else(|| {
                            service.set_plugin_scan_dirs(scan_dirs.clone());
                            let scanned = scan_plugins(&scan_dirs);
                            service.set_plugin_catalog(scanned.clone());
                            scanned
                        }))
                    };
                    let summary = service.apply_setup_import(
                        (*setup).clone(),
                        &profile_name,
                        catalog.as_deref().unwrap_or_default(),
                        replaced,
                    );
                    (setup, summary, catalog)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let (setup, summary, catalog) = result;
                if catalog.is_some() {
                    view.plugin_catalog = catalog;
                }
                match summary {
                    Ok(summary) => view.finish_move_in(&setup, summary, undo, cx),
                    Err(err) => {
                        view.onboarding = view.move_in.as_mut().and_then(|m| m.wizard.take());
                        view.set_move_in_step(
                            Step::Failed(format!("Your mixer is unchanged. {err}")),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn finish_move_in(
        &mut self,
        setup: &SetupImport,
        summary: SetupImportSummary,
        undo: Undo,
        cx: &mut Context<Self>,
    ) {
        let state_path = default_state_path();
        let vm = setup.master.voicemeeter_mode;
        if vm {
            if !undo.mixer.master.voicemeeter_mode {
                self.settings.wavelink_pro_mode = Some(self.settings.pro_mode);
            }
            self.settings.voicemeeter_pro_mode = Some(true);
        } else {
            self.settings.secondary_speakers_device_id = setup.master.a2.output_device_id.clone();
            self.settings.dual_output_mode = setup.master.dual_output_mode;
        }
        self.settings.onboarding_completed = true;
        self.settings.voicemeeter_mode = vm;
        self.settings.set_mixer_layout(if vm {
            MixerLayout::Vertical
        } else {
            MixerLayout::Matrix
        });
        self.settings.pro_mode = self.settings.effective_pro_mode(vm);
        self.show_swapped_mixer(cx);
        let live = self.service.state_snapshot().to_snapshot();
        if let Err(err) = save_workspace_snapshot(&state_path, undo.workspace, &live) {
            warn!("could not save the imported workspace: {err}");
        }
        self.set_move_in_step(
            Step::Done(Box::new(Done {
                app: setup.app,
                profile_name: summary.profile_name,
                next_steps: next_steps(setup, &summary.missing_effects),
                undo,
            })),
            cx,
        );
    }

    /// Shows and saves a mixer that was just swapped in along with its settings.
    fn show_swapped_mixer(&mut self, cx: &mut Context<Self>) {
        self.prefs.ui_mode = if self.settings.pro_mode {
            UiMode::Pro
        } else {
            UiMode::Simple
        };
        self.apps_modal_channel = None;
        self.page_nonce = self.page_nonce.wrapping_add(1);
        self.sync_dual_output_to_service();
        self.save_user_settings();
        flush_mixer_state(&self.service, &default_state_path());
        self.sync_from_service(cx);
        self.refresh_endpoint_sessions(cx);
        self.sync_sessions_poll_timer(cx);
    }

    /// Puts back the mixer, settings and wizard from before the move.
    fn undo_move_in(&mut self, cx: &mut Context<Self>) {
        let Some(MoveIn {
            step: Step::Done(done),
            wizard,
        }) = self.move_in.take()
        else {
            return;
        };
        let Undo {
            mixer,
            active_profile,
            settings,
            workspace,
            replaced,
        } = done.undo;
        let res = self.service.replace_mixer_snapshot(mixer, active_profile);
        if self.commit(res, cx).is_none() {
            return;
        }
        let state_path = default_state_path();
        let restored = match &replaced {
            Some(snapshot) => save_workspace_snapshot(&state_path, workspace, snapshot).is_ok(),
            None => std::fs::remove_file(workspace_state_path(&state_path, workspace)).is_ok(),
        };
        if !restored {
            warn!("could not restore the other layout after undoing the import");
        }
        self.settings = settings;
        self.show_swapped_mixer(cx);
        self.onboarding = wizard;
        self.sync_meter_visibility_flag();
        self.push_toast("Your mixer is back as it was", ToastKind::Success, cx);
    }

    /// Closes the panel. Work in progress can't be closed away.
    pub(crate) fn close_move_in(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.move_in,
            None | Some(MoveIn {
                step: Step::Busy(_),
                ..
            })
        ) {
            self.move_in = None;
            self.sync_meter_visibility_flag();
            cx.notify();
        }
    }

    /// Setups found on this PC, each with a button that shows what would come over.
    pub(crate) fn render_found_setups(
        &self,
        with_paths: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let row = |title: String, detail: Option<String>, action: gpui::Stateful<Div>| {
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(if with_paths {
                    p.bg_inset
                } else {
                    alpha(p.accent, 0.10)
                })
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon(SLIDERS, 15.0, p.accent))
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
                        .when_some(detail, |d, detail| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(detail),
                            )
                        }),
                )
                .child(action)
        };
        let mut rows: Vec<Div> = Vec::new();
        for (idx, path) in self.detected_setups.iter().enumerate() {
            let path = path.clone();
            rows.push(row(
                if setup_profile_name(&path).is_empty() {
                    format!("Your {} setup is on this PC", setup_file_label(&path))
                } else {
                    format!("{} is a Voicemeeter setup", setup_file_label(&path))
                },
                with_paths.then(|| path.display().to_string()),
                button(
                    ElementId::Name(format!("found-setup-{with_paths}-{idx}").into()),
                    None,
                    "See what comes over",
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.review_setup_file(path.clone(), cx);
                })),
            ));
        }
        if self.voicemeeter_unsaved {
            rows.push(row(
                "Voicemeeter is on this PC, but hasn't saved a setup yet".into(),
                Some("It saves when it closes. Quit it from its Menu, then look again.".into()),
                button("found-setup-again", None, "Look again", p).on_click(cx.listener(
                    |view, _, _, cx| {
                        view.refresh_detected_migration_files();
                        cx.notify();
                    },
                )),
            ));
        }
        (!rows.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(rows)
        })
    }

    pub(crate) fn render_move_in(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let move_in = self.move_in.as_ref()?;
        let p = self.palette();
        let dark = self.is_dark();
        let (glyph, title, subtitle, body, footer): (_, String, SharedString, AnyElement, _) =
            match &move_in.step {
                Step::Busy(what) => (
                    DOWNLOAD,
                    (*what).to_owned(),
                    "This takes a moment.".into(),
                    div().into_any_element(),
                    None,
                ),
                Step::Failed(why) => (
                    ALERT_TRIANGLE,
                    "This setup can't come over".into(),
                    "Nothing in AudTato has changed.".into(),
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(p.text_secondary)
                        .child(why.clone())
                        .into_any_element(),
                    Some(
                        footer_row(&p)
                            .child(close_button("Close", &p, cx))
                            .child(other_file_button(&p, cx)),
                    ),
                ),
                Step::Review {
                    setup, outdated, ..
                } => {
                    (
                        DOWNLOAD,
                        format!("Your {} setup", setup.app),
                        "Nothing changes until you press Bring it over.".into(),
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .children(outdated.clone().map(|path| outdated_note(path, &p, cx)))
                            .child(self.review_body(setup, &p))
                            .into_any_element(),
                        Some(
                            footer_row(&p)
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(8.0))
                                        .child(close_button("Cancel", &p, cx))
                                        .child(other_file_button(&p, cx)),
                                )
                                .child(primary_button("move-in-go", "Bring it over", &p).on_click(
                                    cx.listener(|view, _, _, cx| view.bring_setup_over(cx)),
                                )),
                        ),
                    )
                }
                Step::Done(done) => (
                    CHECK,
                    format!("Your {} setup is in", done.app),
                    "Do this next, so everything sounds right.".into(),
                    done_body(done, &p).into_any_element(),
                    Some(
                        footer_row(&p)
                            .child(
                                button("move-in-undo", None, "Undo, bring my old mixer back", &p)
                                    .h(px(30.0))
                                    .on_click(cx.listener(|view, _, _, cx| view.undo_move_in(cx))),
                            )
                            .child(
                                primary_button("move-in-done", "Start mixing", &p)
                                    .on_click(cx.listener(|view, _, _, cx| view.close_move_in(cx))),
                            ),
                    ),
                ),
            };

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .size(px(40.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.0))
                    .bg(alpha(p.accent, 0.16))
                    .child(icon(glyph, 20.0, p.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(p.text_secondary)
                            .child(subtitle),
                    ),
            );

        Some(
            div()
                .id("move-in-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("move-in-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation()),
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
                                .id("move-in-card")
                                .w(px(640.0))
                                .max_h(px(660.0))
                                .overflow_hidden()
                                .rounded(px(RADIUS_MODAL))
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
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .p(px(22.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .id("move-in-body")
                                                .flex_1()
                                                .min_h(px(0.0))
                                                .overflow_y_scroll()
                                                .child(body),
                                        )
                                        .children(footer),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("move-in-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(180))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }

    /// What comes over, what doesn't, and what happens to the mixer they have now.
    fn review_body(&self, setup: &SetupImport, p: &Palette) -> Div {
        let mix_name = |col: MixColumnId| match col {
            MixColumnId::Monitor => setup.master.monitor_display_name().to_owned(),
            MixColumnId::Stream => setup.master.stream_display_name().to_owned(),
            MixColumnId::Custom { id } => setup
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.name.clone())
                .unwrap_or_default(),
        };
        let mixes: Vec<MixColumnId> = setup
            .mix_order
            .iter()
            .copied()
            .filter(|col| *col != MixColumnId::Stream || !setup.master.hide_stream_mix)
            .collect();

        let mut channels = div()
            .flex()
            .flex_col()
            .child(column_names(["Channel", "Plays", "In these mixes"], p));
        for ch in &setup.channels {
            let on: Vec<String> = mixes
                .iter()
                .filter(|col| ch.is_routed_to_mix(**col))
                .map(|col| mix_name(*col))
                .collect();
            channels = channels.child(review_row(
                channel_avatar(ch, 22.0, p).into_any_element(),
                ch.name.clone(),
                source_words(&ch.source, &self.devices),
                if on.is_empty() {
                    "In no mix".into()
                } else {
                    on.join(", ")
                },
                p,
            ));
        }
        let mut outputs = div()
            .flex()
            .flex_col()
            .child(column_names(["Mix", "Plays on", ""], p));
        for col in &mixes {
            let device = match col {
                MixColumnId::Monitor => &setup.master.monitor.output_device_id,
                MixColumnId::Stream => &setup.master.stream.output_device_id,
                MixColumnId::Custom { id } => {
                    match setup.custom_mixes.iter().find(|m| m.id == *id) {
                        Some(mix) => &mix.output_device_id,
                        None => &None,
                    }
                }
            };
            outputs = outputs.child(review_row(
                icon(SLIDERS, 14.0, p.text_secondary).into_any_element(),
                mix_name(*col),
                match device {
                    Some(id) => device_display_name(Some(id), &self.devices, "Audio device"),
                    None => "No device".into(),
                },
                String::new(),
                p,
            ));
        }

        let mut extras = vec!["volumes and mutes in every mix".to_owned()];
        if !setup.mic_dsp_imported.is_empty() {
            let stages = setup.mic_dsp_imported.join(", ").to_lowercase();
            extras.push(format!(
                "{} on your mic",
                match stages.rsplit_once(", ") {
                    Some((first, last)) => format!("{first} and {last}"),
                    None => stages,
                }
            ));
        }
        let effects: usize = setup.effects.iter().map(|(_, fx)| fx.len()).sum();
        if effects > 0 {
            extras.push(format!(
                "{}, if they are installed",
                plural(effects, "effect")
            ));
        }

        let mut left_behind: Vec<String> = Vec::new();
        if !setup.unmatched_devices.is_empty() {
            left_behind.push(format!(
                "Devices this PC can't find right now: {}. Plug them in first, or pick others later.",
                setup.unmatched_devices.join(", ")
            ));
        }
        left_behind.extend(setup.not_carried.iter().cloned());

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(section(
                CHECK,
                p.success,
                format!(
                    "Comes over: {} and {}",
                    plural(setup.channels.len(), "channel"),
                    plural(mixes.len(), "mix").replace("mixs", "mixes")
                ),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(channels)
                    .child(outputs)
                    .child(small(format!("Also {}.", extras.join("; ")), p)),
                p,
            ))
            .child(if left_behind.is_empty() {
                section(
                    CHECK,
                    p.success,
                    "Nothing stays behind".into(),
                    small("Everything in this setup has a place in AudTato.", p),
                    p,
                )
            } else {
                section(
                    ALERT_TRIANGLE,
                    p.warn,
                    "Doesn't come over".into(),
                    left_behind.into_iter().fold(
                        div().flex().flex_col().gap(px(5.0)),
                        |list, line| {
                            list.child(
                                div()
                                    .flex()
                                    .gap(px(8.0))
                                    .child(small("•", p))
                                    .child(small(line, p).flex_1().min_w(px(0.0))),
                            )
                        },
                    ),
                    p,
                )
            })
            .child(section(
                SHIELD_CHECK,
                p.accent,
                "You can go back".into(),
                small(
                    "AudTato saves the mixer you have now as a profile first. One press on the next screen undoes all of this, and the profile stays in your list after that.",
                    p,
                ),
                p,
            ))
    }
}

fn footer_row(p: &Palette) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .pt(px(12.0))
        .border_t_1()
        .border_color(p.border_subtle)
}

fn close_button(
    label: &'static str,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> gpui::Stateful<Div> {
    button("move-in-close", None, label, p)
        .h(px(30.0))
        .on_click(cx.listener(|view, _, _, cx| view.close_move_in(cx)))
}

fn other_file_button(p: &Palette, cx: &mut Context<MixerView>) -> gpui::Stateful<Div> {
    button("move-in-other", Some(FOLDER), "Choose another file…", p)
        .h(px(30.0))
        .on_click(cx.listener(|view, _, _, cx| view.pick_setup_file(cx)))
}

/// Voicemeeter writes its settings only when it closes.
fn outdated_note(path: PathBuf, p: &Palette, cx: &mut Context<MixerView>) -> Div {
    section(
        ALERT_TRIANGLE,
        p.warn,
        "Voicemeeter is open, so this can be an older setup".into(),
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                small(
                    "It saves only when it closes. To bring your latest changes, quit it from its Menu and read the setup again.",
                    p,
                )
                .flex_1()
                .min_w(px(0.0)),
            )
            .child(
                button("move-in-reread", None, "Read it again", p).on_click(
                    cx.listener(move |view, _, _, cx| view.review_setup_file(path.clone(), cx)),
                ),
            ),
        p,
    )
}

fn small(text: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .text_size(px(TEXT_CAPTION))
        .line_height(px(16.5))
        .text_color(p.text_secondary)
        .child(text.into())
}

fn section(
    glyph: IconName,
    tint: gpui::Hsla,
    title: String,
    content: impl IntoElement,
    p: &Palette,
) -> Div {
    div()
        .flex_none()
        .p(px(12.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(glyph, 15.0, tint))
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(title),
                ),
        )
        .child(content)
}

/// One channel or mix: picture, name, what it plays, where it goes.
fn review_row(lead: AnyElement, name: String, detail: String, trail: String, p: &Palette) -> Div {
    let cell = |text: String, color| {
        div()
            .flex_1()
            .min_w(px(0.0))
            .truncate()
            .text_size(px(TEXT_CAPTION))
            .text_color(color)
            .child(text)
    };
    div()
        .h(px(28.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(22.0))
                .flex_none()
                .flex()
                .justify_center()
                .child(lead),
        )
        .child(cell(name, p.text_primary).font_weight(FontWeight::MEDIUM))
        .child(cell(detail, p.text_secondary))
        .child(cell(trail, p.text_muted))
}

fn column_names(names: [&'static str; 3], p: &Palette) -> Div {
    names.into_iter().fold(
        div()
            .pl(px(32.0))
            .pb(px(2.0))
            .flex()
            .gap(px(10.0))
            .text_size(px(10.5))
            .text_color(p.text_muted),
        |row, name| row.child(div().flex_1().min_w(px(0.0)).child(name)),
    )
}

fn done_body(done: &Done, p: &Palette) -> Div {
    let mut body = div().flex().flex_col().gap(px(10.0));
    for (idx, (title, details)) in done.next_steps.iter().enumerate() {
        body = body.child(
            div()
                .flex_none()
                .p(px(12.0))
                .rounded(px(RADIUS_CARD))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .gap(px(12.0))
                .child(
                    div()
                        .size(px(24.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(alpha(p.accent, 0.16))
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_accent)
                        .child(format!("{}", idx + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(TEXT_BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title.clone()),
                        )
                        .child(small(details.clone(), p)),
                ),
        );
    }
    body.child(small(
        format!("Saved in your profiles as \"{}\".", done.profile_name),
        p,
    ))
}
