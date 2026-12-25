//! AudTato's own interface and mixer in a browser, for the demo on the website.
//! Windows audio is replaced by the app's mock backend, fed with sounds made here.
#![cfg(target_family = "wasm")]

use std::sync::Arc;

use audtato::audio::MockAudioBackend;
use audtato::config::AppConfig;
use audtato::domain::models::{AudioSource, BananaBus, ChannelKind, MixerState, VoicePreset};
use audtato::domain::ports::AudioBackend;
use audtato::domain::presets::apply_voice_preset;
use audtato::domain::service::MixerService;
use audtato::storage::InMemoryProfileRepository;
use audtato::system::settings::UserSettings;
use wasm_bindgen::prelude::*;

mod sounds;

#[wasm_bindgen]
pub struct Demo {
    audio: Arc<MockAudioBackend>,
}

#[wasm_bindgen]
impl Demo {
    /// Opens the app in the page. `mini` starts in Mini Mode, for screens as small as its window.
    #[wasm_bindgen(constructor)]
    pub fn new(mini: bool) -> Result<Demo, JsError> {
        gpui::platform::web_init();
        let audio = Arc::new(MockAudioBackend::new().with_sounds(sounds::sample));
        let service = Arc::new(MixerService::new(
            studio(),
            audio.clone(),
            Arc::new(InMemoryProfileRepository::with_default_profiles()),
        )?);
        let config = AppConfig::default();
        let engine = config.audio_engine_config();
        audio.start(&engine, &service.state_snapshot())?;
        let mut settings = UserSettings {
            onboarding_completed: true,
            quickstart_tips_dismissed: true,
            mini_mode: mini,
            ..UserSettings::default()
        };
        settings.support_prompt.dismissed_forever = true;
        audtato::ui::run_app(
            service,
            audio.clone(),
            config,
            settings,
            false,
            None,
            None,
            None,
            None,
            None,
        )?;
        Ok(Demo { audio })
    }

    /// Follows the app's own setting, which a visitor can change.
    #[wasm_bindgen(getter)]
    pub fn sample_rate(&self) -> f32 {
        self.audio.status().sample_rate as f32
    }

    /// The next `frames` of the mix being listened to: all of the left side, then the right.
    pub fn render(&self, frames: usize) -> Vec<f32> {
        let (mut out, right, _) = self.audio.render_block_deterministic(frames);
        out.extend(right);
        out
    }
}

/// The app's default channels with the apps a streamer would have in them.
fn studio() -> MixerState {
    let mut state = MixerState::default_studio();
    state.channels.retain(|c| c.kind != ChannelKind::System);
    for (order, ch) in state.channels.iter_mut().enumerate() {
        ch.order = order;
        let (app, monitor_db, stream_db) = match ch.kind {
            ChannelKind::Game => ("VALORANT-Win64-Shipping.exe", -3.0, -9.0),
            ChannelKind::Music => ("Spotify.exe", -6.0, -6.0),
            ChannelKind::VoiceChat => ("Discord.exe", -1.0, -6.0),
            ChannelKind::Browser => ("chrome.exe", -8.0, -18.0),
            _ => {
                (ch.simple_fx, ch.dsp_chain) =
                    apply_voice_preset(VoicePreset::Broadcast, &ch.dsp_chain);
                continue;
            }
        };
        ch.source = AudioSource::Application {
            process_name: app.to_owned(),
            pid: None,
            isolated_device_id: Some("mock-cable".to_owned()),
            isolated_device_name: Some("CABLE Input (VB-Audio Virtual Cable)".to_owned()),
        };
        ch.set_route(BananaBus::A1, true);
        ch.set_route(BananaBus::B1, true);
        ch.linked_faders = false;
        ch.monitor_gain_db = monitor_db;
        ch.monitor_gain_linear = 10f32.powf(monitor_db / 20.0);
        ch.stream_gain_db = stream_db;
        ch.stream_gain_linear = 10f32.powf(stream_db / 20.0);
        ch.stream_muted = ch.kind == ChannelKind::Music;
    }
    state
}
