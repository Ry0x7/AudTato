//! Plain-text diagnostic report a user can read, copy and send. Nothing is uploaded from here.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io;

use parking_lot::Mutex;

use crate::audio::app_discovery::{process_stem, snapshot_processes};
use crate::audio::classify_virtual_sink;
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AudioSource, BananaBus, ChannelState, InputChannelMode,
    SpatialMode,
};
use crate::domain::service::MixerService;
use crate::system::settings::{default_settings_path, load_settings, UserSettings};

/// shortcut: kept in memory only, write to a file when a crash needs diagnosing.
const MAX_LOG_LINES: usize = 200;
static LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Other mixers that share or re-play the same audio devices.
const OTHER_MIXERS: [&str; 5] = [
    "voicemeeter",
    "wavelink",
    "elgatowavelink",
    "steelseries",
    "nahimic",
];

/// `tracing` writer: stdout as before, plus the recent lines the report includes.
/// Release builds have no console, so without this every warning is lost.
pub struct LogWriter;

impl io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        {
            let mut log = LOG.lock();
            for line in String::from_utf8_lossy(buf).lines() {
                if log.len() == MAX_LOG_LINES {
                    log.pop_front();
                }
                log.push_back(line.to_owned());
            }
        }
        let _ = io::stdout().write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

/// Builds the report. Runs device, process, and settings queries, so call it off the UI thread.
pub fn build_report(service: &MixerService) -> String {
    let settings = load_settings(&default_settings_path()).ok();
    build_report_with_settings(service, settings.as_ref())
}

/// Builds the report with an explicit optional `UserSettings` snapshot (used by tests).
pub fn build_report_with_settings(
    service: &MixerService,
    settings: Option<&UserSettings>,
) -> String {
    let state = service.state_snapshot();
    let status = service.engine_status();
    let devices = service.list_devices().unwrap_or_default();
    let mut out = String::new();
    let o = &mut out;

    let _ = writeln!(o, "AudTato {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(o, "Windows: {}", windows_version());

    let _ = writeln!(o, "\nEngine");
    let _ = writeln!(
        o,
        "  {} {}, {}, {} Hz, {} frames",
        status.backend_name,
        if status.running { "running" } else { "stopped" },
        status.output_format,
        status.sample_rate,
        status.buffer_frames
    );
    let _ = writeln!(
        o,
        "  output stalls: {}, output reopened: {}, input gaps: {}",
        status.xrun_count,
        status.reconnect_count,
        status.capture_gaps.iter().sum::<u64>()
    );
    let _ = writeln!(
        o,
        "  anti-stutter: {}, exclusive: {} (active: {}), discord safe: {}, voicemeeter mode: {}",
        state.engine.safe_buffer_mode,
        state.engine.exclusive_mode,
        status.exclusive_active,
        state.master.discord_stream_safe,
        state.master.voicemeeter_mode
    );
    if let Some(s) = settings {
        let _ = writeln!(
            o,
            "  low resource: {}, mini mode: {}",
            s.low_resource_mode, s.mini_mode
        );
    }

    if let Ok(d) = service.routing_diagnostics() {
        let _ = writeln!(o, "\nRouting");
        let _ = writeln!(
            o,
            "  system audio is captured from: {}",
            if service.meter_snapshot().system_paused {
                "nothing, paused because Voicemeeter plays AudTato back"
            } else if d.system_isolated {
                "the Windows default output only"
            } else {
                "every app except AudTato"
            }
        );
        let _ = writeln!(
            o,
            "  overlap: {}, output captured again: {}, feedback risk: {}",
            d.system_overlap_warning,
            d.output_loopback_conflicts.len(),
            d.discord_feedback_risk
        );
    }

    let mut mixers: Vec<String> = snapshot_processes()
        .into_iter()
        .map(|p| process_stem(&p.exe_name))
        .filter(|stem| OTHER_MIXERS.iter().any(|m| stem.starts_with(m)))
        .collect();
    mixers.sort();
    mixers.dedup();
    let _ = writeln!(
        o,
        "  other mixers running: {}",
        if mixers.is_empty() {
            "none".to_owned()
        } else {
            mixers.join(", ")
        }
    );

    let _ = writeln!(o, "\nOutputs");
    let mut used: Vec<(String, Option<&str>)> = BananaBus::ALL
        .into_iter()
        .map(|b| {
            (
                format!("{b:?}"),
                state.master.bus(b).output_device_id.as_deref(),
            )
        })
        .collect();
    used.extend(state.custom_mixes.iter().enumerate().map(|(i, m)| {
        (
            format!("custom mix {}", i + 1),
            m.output_device_id.as_deref(),
        )
    }));
    for (label, id) in &used {
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            let _ = writeln!(o, "  {label}: {}", device_name(&devices, id));
        } else if label == "A1" {
            let _ = writeln!(o, "  {label}: the Windows default output");
        }
    }

    let _ = writeln!(o, "\nChannels");
    for (i, ch) in state.channels.iter().enumerate() {
        let source = match &ch.source {
            AudioSource::None => continue,
            AudioSource::DefaultInput => "default microphone".to_owned(),
            AudioSource::DefaultSystemLoopback => "system audio".to_owned(),
            AudioSource::InputDevice { device_id } => device_name(&devices, device_id),
            AudioSource::LoopbackDevice { device_id } => {
                format!("playback of {}", device_name(&devices, device_id))
            }
            AudioSource::Application {
                process_name,
                isolated_device_id,
                ..
            } => match isolated_device_id {
                Some(id) => format!("app {process_name} via {}", device_name(&devices, id)),
                None => format!("app {process_name}"),
            },
        };
        let buses: Vec<String> = BananaBus::ALL
            .into_iter()
            .filter(|b| ch.bus_routes.get(*b))
            .map(|b| format!("{b:?}"))
            .collect();
        let mut line = format!(
            "  {}. {:?}: {source}, to {}, gaps {}",
            i + 1,
            ch.kind,
            if buses.is_empty() {
                "nothing".to_owned()
            } else {
                buses.join("+")
            },
            status.capture_gaps.get(i).copied().unwrap_or(0)
        );
        if ch.kind == crate::domain::models::ChannelKind::Mic
            || ch.input_mode != InputChannelMode::Stereo
        {
            let _ = write!(line, ", input: {:?}", ch.input_mode);
        }
        if let Some(dsp_summary) = format_channel_dsp(ch) {
            let _ = write!(line, ", dsp: {dsp_summary}");
        }
        if !ch.plugins.is_empty() {
            let on = ch.plugins.iter().filter(|p| p.enabled).count();
            let off = ch.plugins.len() - on;
            let _ = write!(line, ", plugins: {on} on / {off} off");
        }
        let _ = writeln!(o, "{line}");
    }

    let _ = writeln!(o, "\nAudio devices");
    for d in &devices {
        let _ = writeln!(
            o,
            "  [{}{}{}] {} ({} Hz, {} ch)",
            if d.direction == AudioDirection::Output {
                "out"
            } else {
                "in"
            },
            if d.is_default { ", default" } else { "" },
            if classify_virtual_sink(d).is_some() {
                ", virtual"
            } else {
                ""
            },
            d.name,
            d.sample_rate,
            d.channels
        );
    }

    let _ = writeln!(o, "\nRecent log");
    for line in LOG.lock().iter() {
        let _ = writeln!(o, "  {line}");
    }

    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME"));
    hide_home(&out, &home.unwrap_or_default())
}

fn format_channel_dsp(ch: &ChannelState) -> Option<String> {
    let d = &ch.dsp_chain;
    if d.dsp_bypass {
        return Some("bypassed".to_owned());
    }
    let mut stages = Vec::new();
    if d.noise_suppression.enabled {
        stages.push(format!(
            "RNNoise({:.0}%)",
            d.noise_suppression.strength * 100.0
        ));
    }
    if d.noise_gate.enabled {
        stages.push(format!("Gate({:.0}dB)", d.noise_gate.threshold_db));
    }
    if d.auto_gain.enabled {
        stages.push(format!("AGC({:.0}LUFS)", d.auto_gain.target_lufs));
    }
    if d.voice_enhancer.enabled {
        stages.push("VoiceEnhancer".to_owned());
    }
    if d.audio_enhancer.enabled {
        stages.push(format!("AudioEnhancer({:?})", d.audio_enhancer.preset));
    }
    if d.eq.enabled {
        stages.push(if d.eq.high_pass.enabled {
            "EQ+HPF".to_owned()
        } else {
            "EQ".to_owned()
        });
    } else if d.eq.high_pass.enabled {
        stages.push("HPF".to_owned());
    }
    if d.de_esser.enabled {
        stages.push("DeEsser".to_owned());
    }
    if d.anti_feedback.enabled {
        stages.push(if d.anti_feedback.echo_cancel {
            "Anti-Feedback+AEC".to_owned()
        } else {
            "Anti-Feedback".to_owned()
        });
    }
    if d.compressor.enabled {
        stages.push(format!(
            "Comp({:.0}dB/{:.1}:1)",
            d.compressor.threshold_db, d.compressor.ratio
        ));
    }
    if d.sidechain_duck.enabled {
        stages.push(format!("Duck(-{:.0}dB)", d.sidechain_duck.depth_db));
    }
    if d.limiter.enabled {
        stages.push(format!("Limiter({:.1}dB)", d.limiter.ceiling_db));
    }
    if d.spatial.mode != SpatialMode::Off {
        stages.push(format!("Spatial({:?})", d.spatial.mode));
    }
    if ch.intellipan.enabled {
        stages.push(format!("Intellipan({:?})", ch.intellipan.mode));
    }
    if stages.is_empty() {
        None
    } else {
        Some(stages.join(", "))
    }
}

fn device_name(devices: &[AudioDeviceInfo], id: &str) -> String {
    devices.iter().find(|d| d.id == id).map_or_else(
        || "a device that is not connected".to_owned(),
        |d| d.name.clone(),
    )
}

/// Replaces the user's home folder, which holds their Windows account name, in any slash style.
fn hide_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches(['\\', '/']);
    if home.len() < 4 {
        return text.to_owned();
    }
    let norm = |s: &str| s.to_ascii_lowercase().replace('/', "\\");
    // `\\` is how Debug output prints one backslash.
    let mut out = text.to_owned();
    for needle in [norm(home), norm(home).replace('\\', "\\\\")] {
        // ASCII-only changes keep byte offsets equal to `out`'s.
        while let Some(at) = norm(&out).find(&needle) {
            out.replace_range(at..at + needle.len(), "<home>");
        }
    }
    out
}

#[cfg(windows)]
fn windows_version() -> String {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let read = |name: PCWSTR| {
        let mut buf = [0u16; 64];
        let mut size = std::mem::size_of_val(&buf) as u32;
        // SAFETY: `buf` and `size` outlive the call and `size` is the buffer's byte length.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                name,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status.is_err() {
            return "?".to_owned();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    };
    format!(
        "{} build {}",
        read(w!("DisplayVersion")),
        read(w!("CurrentBuildNumber"))
    )
}

#[cfg(not(windows))]
fn windows_version() -> String {
    std::env::consts::OS.to_owned()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Arc;

    use super::*;
    use crate::audio::MockAudioBackend;
    use crate::domain::models::MixerState;
    use crate::storage::InMemoryProfileRepository;

    #[test]
    fn report_shows_audio_facts_and_leaves_out_names_the_user_typed() {
        let mut state = MixerState::default_studio();
        state.channels[0].name = "Secret Channel".into();
        state.channels[1].set_source(AudioSource::Application {
            process_name: "game.exe".into(),
            pid: None,
            isolated_device_id: Some("gone".into()),
            isolated_device_name: None,
        });
        let service = MixerService::new(
            state,
            Arc::new(MockAudioBackend::new()),
            Arc::new(InMemoryProfileRepository::with_default_profiles()),
        )
        .unwrap();
        LogWriter.write_all(b"stream interrupted\n").unwrap();

        let report = build_report(&service);
        for expected in [
            env!("CARGO_PKG_VERSION"),
            "input gaps: 0",
            "system audio, to B1",
            "app game.exe via a device that is not connected",
            "other mixers running:",
            "stream interrupted",
        ] {
            assert!(
                report.contains(expected),
                "missing {expected:?} in\n{report}"
            );
        }
        assert!(!report.contains("Secret Channel"));
    }

    #[test]
    fn home_folder_is_hidden_in_every_slash_style() {
        let home = r"C:\Users\Ana Cruz";
        let text = r#"a C:\Users\Ana Cruz\x b c:/users/ana cruz/y c "C:\\Users\\Ana Cruz\\z""#;
        let hidden = hide_home(text, home);
        assert_eq!(hidden, r#"a <home>\x b <home>/y c "<home>\\z""#);
        assert_eq!(hide_home("keep / this", "/"), "keep / this");
    }

    #[test]
    fn report_distinguishes_exclusive_active_when_discord_safe_forces_exclusive() {
        use tokio::sync::watch;

        use crate::domain::models::{AudioEngineConfig, AudioEngineStatus, MeterSnapshot};
        use crate::domain::ports::AudioBackend;
        use crate::error::Result;

        struct ForcedExclusiveBackend(MockAudioBackend);

        impl AudioBackend for ForcedExclusiveBackend {
            fn backend_name(&self) -> &'static str {
                self.0.backend_name()
            }
            fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
                self.0.list_devices()
            }
            fn start(&self, config: &AudioEngineConfig, initial_state: &MixerState) -> Result<()> {
                self.0.start(config, initial_state)
            }
            fn stop(&self) -> Result<()> {
                self.0.stop()
            }
            fn reconfigure(&self, config: &AudioEngineConfig, state: &MixerState) -> Result<()> {
                self.0.reconfigure(config, state)
            }
            fn apply_mixer_state(&self, state: &MixerState) -> Result<()> {
                self.0.apply_mixer_state(state)
            }
            fn meter_snapshot(&self) -> MeterSnapshot {
                self.0.meter_snapshot()
            }
            fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
                self.0.subscribe_meters()
            }
            fn status(&self) -> AudioEngineStatus {
                let mut st = self.0.status();
                st.exclusive_active = true;
                st.output_format = "32-bit Float Exclusive".to_owned();
                st
            }
        }

        let mut state = MixerState::default_studio();
        state.engine.exclusive_mode = false;
        state.master.discord_stream_safe = true;
        let service = MixerService::new(
            state,
            Arc::new(ForcedExclusiveBackend(MockAudioBackend::new())),
            Arc::new(InMemoryProfileRepository::with_default_profiles()),
        )
        .unwrap();

        let report = build_report(&service);
        assert!(
            report.contains("exclusive: false (active: true), discord safe: true"),
            "expected exclusive active mismatch in report:\n{report}"
        );
        assert!(report.contains("32-bit Float Exclusive"));
    }

    #[test]
    fn report_includes_dsp_input_mode_plugin_counts_and_power_settings_without_leaking_paths() {
        use tokio::sync::watch;
        use uuid::Uuid;

        use crate::domain::models::{
            AudioEngineConfig, AudioEngineStatus, ChannelKind, MeterSnapshot, PluginFormat,
            PluginSlotState,
        };
        use crate::domain::ports::AudioBackend;
        use crate::error::Result;

        struct NoPluginLoadBackend(MockAudioBackend);

        impl AudioBackend for NoPluginLoadBackend {
            fn backend_name(&self) -> &'static str {
                self.0.backend_name()
            }
            fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
                self.0.list_devices()
            }
            fn start(
                &self,
                _config: &AudioEngineConfig,
                _initial_state: &MixerState,
            ) -> Result<()> {
                Ok(())
            }
            fn stop(&self) -> Result<()> {
                self.0.stop()
            }
            fn reconfigure(&self, _config: &AudioEngineConfig, _state: &MixerState) -> Result<()> {
                Ok(())
            }
            fn apply_mixer_state(&self, _state: &MixerState) -> Result<()> {
                Ok(())
            }
            fn meter_snapshot(&self) -> MeterSnapshot {
                self.0.meter_snapshot()
            }
            fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
                self.0.subscribe_meters()
            }
            fn status(&self) -> AudioEngineStatus {
                self.0.status()
            }
        }

        let mut state = MixerState::default_studio();
        let mic = state
            .channels
            .iter_mut()
            .find(|c| c.kind == ChannelKind::Mic)
            .expect("default studio has Mic");
        mic.input_mode = InputChannelMode::MonoLeft;
        mic.dsp_chain.noise_suppression.enabled = true;
        mic.dsp_chain.noise_suppression.strength = 0.65;
        mic.dsp_chain.noise_gate.enabled = true;
        mic.dsp_chain.noise_gate.threshold_db = -48.0;
        mic.dsp_chain.eq.enabled = true;
        mic.dsp_chain.anti_feedback.enabled = true;
        mic.dsp_chain.anti_feedback.echo_cancel = false;
        mic.plugins.push(PluginSlotState {
            slot_id: Uuid::new_v4(),
            plugin_id: "vst3:secret".into(),
            name: "SecretPluginName".into(),
            format: PluginFormat::Vst3,
            path: r"C:\Users\Alice\Plugins\SecretPlugin.vst3".into(),
            enabled: true,
            parameters: Vec::new(),
        });
        mic.plugins.push(PluginSlotState {
            slot_id: Uuid::new_v4(),
            plugin_id: "vst3:off".into(),
            name: "OtherSecretPlugin".into(),
            format: PluginFormat::Vst3,
            path: r"C:\Users\Alice\Plugins\OtherSecret.vst3".into(),
            enabled: false,
            parameters: Vec::new(),
        });

        let bypassed = state
            .channels
            .iter_mut()
            .find(|c| c.kind == ChannelKind::System)
            .expect("default studio has System");
        bypassed.dsp_chain.dsp_bypass = true;

        let service = MixerService::new(
            state,
            Arc::new(NoPluginLoadBackend(MockAudioBackend::new())),
            Arc::new(InMemoryProfileRepository::with_default_profiles()),
        )
        .unwrap();
        let settings = UserSettings {
            low_resource_mode: true,
            mini_mode: true,
            ..UserSettings::default()
        };

        let report = build_report_with_settings(&service, Some(&settings));
        for expected in [
            "low resource: true, mini mode: true",
            "input: MonoLeft",
            "dsp: RNNoise(65%), Gate(-48dB), EQ, Anti-Feedback",
            "plugins: 1 on / 1 off",
            "dsp: bypassed",
        ] {
            assert!(
                report.contains(expected),
                "missing {expected:?} in\n{report}"
            );
        }
        for forbidden in [
            "SecretPluginName",
            "OtherSecretPlugin",
            "SecretPlugin.vst3",
            "OtherSecret.vst3",
            "Alice",
        ] {
            assert!(
                !report.contains(forbidden),
                "leaked {forbidden:?} in\n{report}"
            );
        }
    }
}
