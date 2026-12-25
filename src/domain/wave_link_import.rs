//! Reads a mixer from Elgato Wave Link 3's `Settings.json`.
//!
//! That file can also hold an OBS password and device serials, so only the mixer part is read and
//! nothing from the file is ever logged.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use uuid::Uuid;

use crate::audio::elgato::suggested_channel_kind;
use crate::domain::models::{
    db_to_linear, AudioDeviceInfo, AudioDirection, AudioSource, BananaBus, ChannelConfig,
    ChannelKind, ChannelMixSend, ChannelState, CustomMixState, DualOutputMode, MasterBusState,
    MixColumnId, MixKind, MAX_CHANNELS, MAX_CUSTOM_MIXES, MAX_GAIN_DB, MAX_NAME_LEN, MIN_GAIN_DB,
};
use crate::domain::setup_import::{hardware_first_mix_order, wire_mic_mix_to_cable, SetupImport};
use crate::domain::voicemeeter_import::{clip, fuzzy_match_device};
use crate::domain::vst_chain_import::ImportedPluginSpec;
use crate::error::{AudTatoError, Result};

const MIX_COLORS: [&str; MAX_CUSTOM_MIXES] = [
    "#38BDF8", "#A855F7", "#14B8A6", "#F97316", "#8B5CF6", "#EC4899", "#EAB308", "#22C55E",
];

/// Where a Wave Link mix lives in AudTato.
#[derive(Clone, Copy)]
enum Slot {
    Monitor,
    Stream,
    Custom(Uuid),
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().map(str::trim).unwrap_or("")
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

/// Ids of `map` in the order Wave Link shows them.
fn sorted_keys<'a>(map: &'a serde_json::Map<String, Value>, order: &Value) -> Vec<&'a str> {
    let rank: HashMap<&str, usize> = items(order)
        .iter()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    keys.sort_by_key(|k| rank.get(k).copied().unwrap_or(usize::MAX));
    keys
}

/// A channel's slider inside one mix: Wave Link spreads -60..0 dB evenly over it.
fn send_db(level: &Value) -> f32 {
    match level.as_f64().unwrap_or(1.0) as f32 {
        v if v <= 0.0 => MIN_GAIN_DB,
        v => (60.0 * v.min(1.0) - 60.0).max(MIN_GAIN_DB),
    }
}

/// Volume of a whole channel or mix: Windows' own curve for Elgato's -96..0 dB devices.
fn master_db(level: &Value) -> f32 {
    let v = (level.as_f64().unwrap_or(1.0) as f32).clamp(0.0, 1.0);
    if v == 0.0 {
        return MIN_GAIN_DB;
    }
    let floor = 10.0_f32.powf(-96.0 / 35.0);
    (35.0 * (floor + (1.0 - floor) * v).log10()).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
}

fn find_device<'a>(
    id: &str,
    name: &str,
    direction: AudioDirection,
    devices: &'a [AudioDeviceInfo],
) -> Option<&'a AudioDeviceInfo> {
    devices
        .iter()
        .find(|d| d.direction == direction && d.id.eq_ignore_ascii_case(id))
        .or_else(|| fuzzy_match_device(name, direction, devices))
}

fn invalid(msg: &str) -> AudTatoError {
    AudTatoError::validation("wave_link_settings", msg)
}

/// Converts Wave Link 3's settings into channels, mixes and effects, matched against `devices`.
pub fn parse_wave_link_settings(json: &str, devices: &[AudioDeviceInfo]) -> Result<SetupImport> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))
        .map_err(|_| invalid("the file is damaged or only half saved"))?;
    let mixer = &root["MixerConfiguration"];
    let (Some(mixes), Some(inputs)) = (
        mixer["MixSettings"].as_object().filter(|m| !m.is_empty()),
        mixer["InputSettings"].as_object().filter(|m| !m.is_empty()),
    ) else {
        let old = root.get("configuration").is_some() || root.get("inputs").is_some();
        return Err(invalid(if old {
            "this file is from an older Wave Link. Open Wave Link 3 once so it saves your setup, then try again"
        } else {
            "there is no Wave Link 3 mixer in this file"
        }));
    };

    let mut not_carried = Vec::new();
    let mut unmatched_devices = Vec::new();
    let mut matched = HashSet::new();

    // --- Mixes ---
    let mix_keys = sorted_keys(mixes, &root["General"]["SortedMixList"]);
    let outputs = |key: &str| items(&mixes[key]["OutputDevices"]);
    let main_output = text(&mixer["MainOutputDeviceSettings"], "Id");
    let monitor_key = mix_keys
        .iter()
        .find(|k| {
            !main_output.is_empty() && outputs(k).iter().any(|o| text(o, "Id") == main_output)
        })
        .or_else(|| mix_keys.iter().find(|k| !outputs(k).is_empty()))
        .unwrap_or(&mix_keys[0]);
    let stream_key = mix_keys
        .iter()
        .filter(|k| *k != monitor_key)
        .min_by_key(|k| !text(&mixes[**k], "Name").to_lowercase().contains("stream"));

    let mut master = MasterBusState {
        hide_stream_mix: stream_key.is_none(),
        ..Default::default()
    };
    let mut custom_mixes: Vec<CustomMixState> = Vec::new();
    let mut slots: HashMap<&str, Slot> = HashMap::new();
    for key in &mix_keys {
        let mix = &mixes[*key];
        let name = clip(text(mix, "Name"), MAX_NAME_LEN);
        let name = if name.is_empty() {
            "Mix".to_owned()
        } else {
            name
        };
        let mut found = Vec::new();
        for out in outputs(key) {
            let label = match text(out, "FriendlyName") {
                "" => text(out, "Name"),
                friendly => friendly,
            };
            match find_device(text(out, "Id"), label, AudioDirection::Output, devices) {
                Some(dev) if matched.insert(dev.id.clone()) => found.push(dev),
                Some(_) => {}
                None => unmatched_devices.push(label.to_owned()),
            }
        }
        let mut extra = found.iter().skip(1);
        let output_device_id = found.first().map(|d| d.id.clone());
        let (gain_db, muted) = (master_db(&mix["Volume"]), flag(&mix["IsMuted"]));

        let slot = if key == monitor_key || Some(key) == stream_key {
            let (bus, label, slot) = if key == monitor_key {
                // My Mix can play on two devices at once.
                if let Some(second) = extra.next() {
                    master.a2.output_device_id = Some(second.id.clone());
                    master.dual_output_mode = DualOutputMode::Both;
                }
                (
                    &mut master.monitor,
                    &mut master.monitor_label,
                    Slot::Monitor,
                )
            } else {
                (&mut master.stream, &mut master.stream_label, Slot::Stream)
            };
            bus.output_device_id = output_device_id;
            bus.gain_db = gain_db;
            bus.gain_linear = db_to_linear(gain_db);
            bus.muted = muted;
            *label = Some(clip(&name, 40));
            slot
        } else if custom_mixes.len() < MAX_CUSTOM_MIXES {
            let id = Uuid::new_v4();
            custom_mixes.push(CustomMixState {
                id,
                kind: if outputs(key).is_empty() {
                    MixKind::Virtual
                } else {
                    MixKind::Hardware
                },
                color_accent: MIX_COLORS[custom_mixes.len()].to_owned(),
                name: name.clone(),
                output_device_id,
                gain_db,
                muted,
            });
            Slot::Custom(id)
        } else {
            not_carried.push(format!(
                "The mix {name}. AudTato has no room for more mixes."
            ));
            continue;
        };
        slots.insert(key, slot);
        let extra: Vec<&str> = extra.map(|d| d.name.as_str()).collect();
        if !extra.is_empty() {
            not_carried.push(format!(
                "{name} playing on {} as well.",
                extra.join(" and ")
            ));
        }
    }
    let mix_order = hardware_first_mix_order(&custom_mixes);

    // --- Channels ---
    let mut channels: Vec<ChannelState> = Vec::new();
    let mut effects = Vec::new();
    let mut hidden = Vec::new();
    let mut heard_from_windows: Vec<String> = Vec::new();
    for key in sorted_keys(inputs, &root["General"]["SortedInputList"]) {
        let input = &inputs[key];
        let device = &input["DeviceSettings"];
        let mut name = clip(text(input, "InputName"), MAX_NAME_LEN);
        if name.is_empty() {
            name = match clip(text(device, "DeviceName"), MAX_NAME_LEN) {
                n if n.is_empty() => format!("Channel {}", channels.len() + 1),
                n => n,
            };
        }
        if flag(&input["IsHiddenFromMixes"]) {
            hidden.push(name);
            continue;
        }
        if channels.len() == MAX_CHANNELS {
            not_carried.push(format!("The channel {name}. AudTato is full."));
            continue;
        }

        let hardware = text(device, "DeviceType") == "HardwareInputDevice";
        let kind = if hardware {
            ChannelKind::Mic
        } else {
            suggested_channel_kind(&format!("wave link {name}")).unwrap_or(ChannelKind::Custom)
        };
        let apps: Vec<(String, String)> = items(&input["AudioAppConfigurations"])
            .iter()
            .filter_map(app_name)
            .collect();
        let app_names: Vec<&str> = apps.iter().map(|(_, label)| label.as_str()).collect();
        let (dev_id, dev_name) = (text(device, "DeviceId"), text(device, "DeviceName"));
        let mut hears_itself = false;
        let source = if hardware {
            match find_device(dev_id, &name, AudioDirection::Input, devices) {
                Some(dev) => {
                    matched.insert(dev.id.clone());
                    AudioSource::InputDevice {
                        device_id: dev.id.clone(),
                    }
                }
                None => {
                    unmatched_devices.push(name.clone());
                    AudioSource::None
                }
            }
        } else {
            let dev = devices
                .iter()
                .find(|d| {
                    d.direction == AudioDirection::Output && d.id.eq_ignore_ascii_case(dev_id)
                })
                .or_else(|| {
                    // Reinstalling Wave Link gives its devices new ids but keeps the names.
                    let elgato = format!("{dev_name} (elgato virtual audio)");
                    devices.iter().find(|d| {
                        d.direction == AudioDirection::Output
                            && d.name.to_lowercase() == elgato.to_lowercase()
                    })
                });
            match (dev, apps.as_slice()) {
                (Some(dev), [(process, _)]) if kind != ChannelKind::System => {
                    AudioSource::Application {
                        process_name: process.clone(),
                        pid: None,
                        isolated_device_id: Some(dev.id.clone()),
                        isolated_device_name: Some(dev.name.clone()),
                    }
                }
                (Some(dev), _) => {
                    if apps.len() > 1 {
                        not_carried.push(format!(
                            "The list of apps on {name} ({}). They keep playing there as long as Windows sends them to {}.",
                            app_names.join(", "),
                            dev.name
                        ));
                    }
                    AudioSource::LoopbackDevice {
                        device_id: dev.id.clone(),
                    }
                }
                // Wave Link's devices are gone, so the app already plays on the speakers by itself.
                (None, [(process, label)]) if kind != ChannelKind::System => {
                    hears_itself = true;
                    heard_from_windows.push(label.clone());
                    AudioSource::Application {
                        process_name: process.clone(),
                        pid: None,
                        isolated_device_id: None,
                        isolated_device_name: None,
                    }
                }
                (None, _) if kind == ChannelKind::System => {
                    hears_itself = true;
                    heard_from_windows.push("other Windows sounds".into());
                    AudioSource::DefaultSystemLoopback
                }
                (None, _) => {
                    if !apps.is_empty() {
                        not_carried.push(format!(
                            "The apps on {name} ({}). Pick them on the channel.",
                            app_names.join(", ")
                        ));
                    }
                    AudioSource::None
                }
            }
        };
        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name: name.clone(),
                kind,
                input_device_id: None,
                color_accent: None,
                source: Some(source),
            },
            channels.len(),
        );
        // A mic's own volume is Windows' mic level, which stays as it is.
        let own_db = if hardware {
            0.0
        } else {
            master_db(&input["MasterVolume"])
        };
        let on: HashSet<&str> = items(&input["MixerIds"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        ch.set_route(BananaBus::A1, false);
        ch.set_route(BananaBus::B1, false);
        for (mix_key, slot) in &slots {
            let routed = on.contains(mix_key);
            let gain = &input["VolumeForMix"][*mix_key];
            let gain_db = (send_db(gain) + own_db).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            let muted = flag(&input["MuteForMix"][*mix_key]) || flag(&input["MasterMute"]);
            match slot {
                Slot::Monitor => {
                    ch.set_route(BananaBus::A1, routed && !hears_itself);
                    ch.monitor_gain_db = gain_db;
                    ch.monitor_gain_linear = db_to_linear(gain_db);
                    ch.monitor_muted = muted;
                }
                Slot::Stream => {
                    ch.set_route(BananaBus::B1, routed);
                    ch.stream_gain_db = gain_db;
                    ch.stream_gain_linear = db_to_linear(gain_db);
                    ch.stream_muted = muted;
                }
                Slot::Custom(id) => ch.custom_sends.push(ChannelMixSend {
                    mix_id: *id,
                    gain_db,
                    muted,
                    routed,
                }),
            }
        }

        let specs: Vec<ImportedPluginSpec> = items(&input["AudioPluginConfigurations"])
            .iter()
            .filter(|fx| !text(fx, "Name").is_empty())
            .map(|fx| ImportedPluginSpec {
                name: clip(text(fx, "Name"), MAX_NAME_LEN),
                path_hint: Some(text(fx, "FilePath").to_owned()).filter(|p| !p.is_empty()),
                enabled: !flag(&fx["BypassState"]),
            })
            .collect();
        if !specs.is_empty() {
            effects.push((ch.id, specs));
        }
        channels.push(ch);
    }
    if channels.is_empty() {
        return Err(invalid("every channel in this Wave Link setup is hidden"));
    }

    // --- What has no home here ---
    if !heard_from_windows.is_empty() {
        not_carried.push(format!(
            "Your volumes in {} for {}. Wave Link's audio devices aren't on this PC, so you hear these straight from Windows.",
            master.monitor_display_name(),
            heard_from_windows.join(", ")
        ));
        // Without those devices System hears every app, so a mix with both would double them.
        let apps: Vec<ChannelState> = channels
            .iter()
            .filter(|c| matches!(c.source, AudioSource::Application { .. }))
            .cloned()
            .collect();
        for ch in &mut channels {
            if ch.source != AudioSource::DefaultSystemLoopback {
                continue;
            }
            if ch.route_to_stream && apps.iter().any(|a| a.route_to_stream) {
                ch.set_route(BananaBus::B1, false);
                not_carried.push(format!(
                    "{} in {}, because it would play your apps there twice.",
                    ch.name,
                    master.stream_display_name()
                ));
            }
            for send in &mut ch.custom_sends {
                let col = MixColumnId::Custom { id: send.mix_id };
                send.routed &= !apps.iter().any(|a| a.is_routed_to_mix(col));
            }
        }
    }
    if !effects.is_empty() {
        not_carried.push(
            "The settings inside your effects. Each effect starts on its own defaults.".into(),
        );
    }
    if !hidden.is_empty() {
        not_carried.push(format!("Channels you had hidden: {}.", hidden.join(", ")));
    }
    if !items(&mixer["DuckingSettings"]["EnabledDuckingElements"]).is_empty() {
        not_carried.push("Ducking, which lowers one channel while another plays.".into());
    }
    if mixer["ChannelBoostSettings"]
        .as_object()
        .is_some_and(|m| !m.is_empty())
    {
        not_carried.push("Channel boost.".into());
    }

    let mut taken = matched.clone();
    taken.extend(channels.iter().filter_map(|c| match &c.source {
        AudioSource::LoopbackDevice { device_id } => Some(device_id.clone()),
        AudioSource::Application {
            isolated_device_id, ..
        } => isolated_device_id.clone(),
        _ => None,
    }));
    let auto_wired_mic_output =
        wire_mic_mix_to_cable(&channels, &mut master, &mut custom_mixes, devices, &taken);

    unmatched_devices.sort();
    unmatched_devices.dedup();
    Ok(SetupImport {
        app: "Wave Link 3",
        strips_imported: channels.len(),
        buses_imported: slots.len(),
        matched_devices: matched.len(),
        channels,
        master,
        custom_mixes,
        mix_order,
        unmatched_devices,
        mic_dsp_imported: Vec::new(),
        auto_wired_mic_output,
        effects,
        not_carried,
    })
}

/// `("Discord.exe", "Discord")`; store apps without a process name are skipped.
fn app_name(app: &Value) -> Option<(String, String)> {
    let process = text(app, "ProcessName");
    if process.is_empty() {
        return None;
    }
    let exe = if process.to_ascii_lowercase().ends_with(".exe") {
        process.to_owned()
    } else {
        format!("{process}.exe")
    };
    let label = match text(app, "DisplayName") {
        "" => process,
        label => label,
    };
    Some((clip(&exe, 128), clip(label, MAX_NAME_LEN)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{AudioEngineConfig, MixerSnapshot};
    use crate::domain::validation::validate_mixer_snapshot;

    /// Invented setup in the real file's shape, with things around it that must be left alone.
    fn sample() -> Value {
        let out = |id: &str, name: &str| serde_json::json!({"Id": id, "Name": name, "FriendlyName": name, "Volume": 0.5});
        let app = |exe: &str| serde_json::json!({"ProcessName": exe, "DisplayName": exe});
        serde_json::json!({
            "ObsSettings": {"Password": "never-read-me"},
            "General": {
                "SortedInputList": ["IN_MIC", "IN_SYSTEM", "IN_CHAT", "IN_GAME", "IN_HIDDEN"],
                "SortedMixList": ["MIX_ME", "MIX_LIVE", "MIX_CHAT"]
            },
            "MixerConfiguration": {
                "MixSettings": {
                    "MIX_CHAT": {"Name": "Chat Mix", "Volume": 1, "OutputDevices": []},
                    "MIX_LIVE": {"Name": "Stream Mix", "Volume": 1, "IsMuted": true, "OutputDevices": []},
                    "MIX_ME": {"Name": "Personal Mix", "Volume": 1, "OutputDevices": [
                        out("hp", "Kopfhörer (Größe DAC)"), out("tv", "TV"), out("gone", "Old Speakers")
                    ]}
                },
                "InputSettings": {
                    "IN_SYSTEM": {
                        "InputName": "System", "MixerIds": ["MIX_ME"],
                        "VolumeForMix": {"MIX_ME": 0.5}, "MuteForMix": {"MIX_ME": false},
                        "DeviceSettings": {"DeviceId": "wl-system", "DeviceName": "System", "DeviceType": "WaveSoftwareInputDevice"},
                        "AudioAppConfigurations": [], "MasterVolume": 1
                    },
                    "IN_CHAT": {
                        "InputName": "Голос", "MixerIds": ["MIX_ME", "MIX_LIVE"],
                        "VolumeForMix": {"MIX_ME": 1, "MIX_LIVE": 0}, "MuteForMix": {"MIX_LIVE": true},
                        "DeviceSettings": {"DeviceId": "old-id", "DeviceName": "Voice Chat", "DeviceType": "WaveSoftwareInputDevice"},
                        "AudioAppConfigurations": [app("Discord")], "MasterVolume": 1
                    },
                    "IN_GAME": {
                        "InputName": "Game", "MixerIds": ["MIX_ME", "MIX_LIVE"],
                        "VolumeForMix": {"MIX_ME": 1, "MIX_LIVE": 1}, "MuteForMix": {},
                        "DeviceSettings": {"DeviceId": "wl-game", "DeviceName": "Game", "DeviceType": "WaveSoftwareInputDevice"},
                        "AudioAppConfigurations": [app("one.exe"), app("two.exe")], "MasterVolume": 0.5, "MasterMute": true
                    },
                    "IN_MIC": {
                        "InputName": "Studio Mic", "MixerIds": ["MIX_LIVE", "MIX_CHAT"],
                        "VolumeForMix": {"MIX_LIVE": 1, "MIX_CHAT": 1}, "MuteForMix": {},
                        "DeviceSettings": {"DeviceId": "mic", "DeviceName": "Mic", "DeviceType": "HardwareInputDevice"},
                        "AudioPluginConfigurations": [
                            {"Name": "Elgato EQ", "FilePath": "C:\\VST3\\ElgatoEq.vst3", "BypassState": true},
                            {"Name": "Built in", "FilePath": ""}
                        ],
                        "MasterVolume": 0.1
                    },
                    "IN_HIDDEN": {"InputName": "Aux", "IsHiddenFromMixes": true, "DeviceSettings": {}}
                },
                "MainOutputDeviceSettings": {"Id": "hp"},
                "DuckingSettings": {"EnabledDuckingElements": ["IN_GAME"]}
            }
        })
    }

    fn device(id: &str, name: &str, direction: AudioDirection) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            direction,
            is_default: false,
            is_elgato_virtual: name.contains("Elgato"),
            sample_rate: 48_000,
            channels: 2,
        }
    }

    fn devices() -> Vec<AudioDeviceInfo> {
        use AudioDirection::{Input, Output};
        vec![
            device("hp", "Kopfhörer (Größe DAC)", Output),
            device("tv", "TV", Output),
            device("mic", "Studio Mic", Input),
            device("wl-system", "System (Elgato Virtual Audio)", Output),
            device("wl-game", "Game (Elgato Virtual Audio)", Output),
            device("new-id", "Voice Chat (Elgato Virtual Audio)", Output),
            device("cable", "CABLE Input (VB-Audio Virtual Cable)", Output),
            device("cable-out", "CABLE Output (VB-Audio Virtual Cable)", Input),
        ]
    }

    fn parse(settings: &Value, devices: &[AudioDeviceInfo]) -> SetupImport {
        let res = parse_wave_link_settings(&settings.to_string(), devices).expect("parse ok");
        validate_mixer_snapshot(&MixerSnapshot {
            channels: res.channels.clone(),
            master: res.master.clone(),
            engine: AudioEngineConfig::default(),
            custom_mixes: res.custom_mixes.clone(),
            mix_order: res.mix_order.clone(),
        })
        .expect("imported mixer must validate");
        res
    }

    #[test]
    fn brings_channels_mixes_levels_apps_and_effects_over() {
        let res = parse(&sample(), &devices());
        let names: Vec<&str> = res.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Studio Mic", "System", "Голос", "Game"]);
        assert_eq!(res.master.monitor_label.as_deref(), Some("Personal Mix"));
        assert_eq!(res.master.monitor.output_device_id.as_deref(), Some("hp"));
        assert_eq!(res.master.a2.output_device_id.as_deref(), Some("tv"));
        assert_eq!(res.master.dual_output_mode, DualOutputMode::Both);
        assert!(res.master.stream.muted && !res.master.voicemeeter_mode);
        assert_eq!(res.custom_mixes[0].name, "Chat Mix");
        let chat_mix = MixColumnId::Custom {
            id: res.custom_mixes[0].id,
        };

        let [mic, system, chat, game] = &res.channels[..] else {
            panic!("four channels")
        };
        assert_eq!(mic.kind, ChannelKind::Mic);
        assert_eq!(mic.source.device_id(), Some("mic"));
        assert!(mic.is_routed_to_mix(chat_mix) && !mic.route_to_monitor);
        assert_eq!(mic.stream_gain_db, 0.0, "Windows keeps the mic's own level");
        assert_eq!(system.monitor_gain_db, -30.0);
        assert_eq!(system.source.device_id(), Some("wl-system"));
        assert!(!system.route_to_stream);

        // Reinstalled Wave Link: the device is found by name, and Discord moves with it.
        assert!(matches!(&chat.source, AudioSource::Application {
            process_name, isolated_device_id: Some(id), ..
        } if process_name == "Discord.exe" && id == "new-id"));
        assert_eq!(chat.stream_gain_db, MIN_GAIN_DB);
        assert!(chat.stream_muted && !chat.monitor_muted);

        assert_eq!(game.source.device_id(), Some("wl-game"));
        assert!(game.monitor_muted && game.stream_muted);
        assert!(
            (game.monitor_gain_db - -10.5).abs() < 0.5,
            "{}",
            game.monitor_gain_db
        );

        assert_eq!(res.effects.len(), 1);
        assert_eq!(res.effects[0].1[0].name, "Elgato EQ");
        assert!(!res.effects[0].1[0].enabled && res.effects[0].1[1].enabled);
        assert_eq!(res.effects[0].1[1].path_hint, None);

        assert_eq!(res.unmatched_devices, ["Old Speakers"]);
        assert_eq!(res.master.stream.output_device_id.as_deref(), Some("cable"));
        assert!(res.auto_wired_mic_output.unwrap().contains("CABLE Output"));
        for part in ["one.exe, two.exe", "effects", "Aux", "Ducking"] {
            assert!(
                res.not_carried.iter().any(|n| n.contains(part)),
                "{part}: {:?}",
                res.not_carried
            );
        }
    }

    #[test]
    fn works_without_wave_links_devices_and_without_doubling_sound() {
        let mut settings = sample();
        let mixes = settings["MixerConfiguration"]["MixSettings"]
            .as_object_mut()
            .unwrap();
        mixes.remove("MIX_LIVE");
        mixes.remove("MIX_CHAT");
        let res = parse(&settings, &[]);
        assert!(res.master.hide_stream_mix && res.custom_mixes.is_empty());
        let [mic, system, chat, game] = &res.channels[..] else {
            panic!("four channels")
        };
        assert_eq!(mic.source, AudioSource::None);
        assert_eq!(system.source, AudioSource::DefaultSystemLoopback);
        assert!(!system.route_to_monitor && !chat.route_to_monitor);
        let mut streamed = sample();
        streamed["MixerConfiguration"]["InputSettings"]["IN_SYSTEM"]["MixerIds"] =
            serde_json::json!(["MIX_ME", "MIX_LIVE"]);
        assert!(parse(&streamed, &devices()).channels[1].route_to_stream);
        let gone = parse(&streamed, &[]);
        assert!(gone.channels[2].route_to_stream && !gone.channels[1].route_to_stream);
        assert!(!chat.source.is_isolated());
        assert_eq!(game.source, AudioSource::None);
        assert!(res.unmatched_devices.iter().any(|d| d == "Studio Mic"));
    }

    #[test]
    fn explains_files_it_cannot_use_without_quoting_them() {
        let old = r#"{"configuration": {"inputs": []}, "Password": "never-read-me"}"#;
        let mut hidden = sample();
        for input in hidden["MixerConfiguration"]["InputSettings"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            input["IsHiddenFromMixes"] = true.into();
        }
        let half = &sample().to_string()[..200];
        for (json, why) in [
            (old, "older Wave Link"),
            ("{}", "no Wave Link 3 mixer"),
            (half, "damaged"),
            (hidden.to_string().as_str(), "hidden"),
        ] {
            let err = parse_wave_link_settings(json, &[]).unwrap_err().to_string();
            assert!(err.contains(why), "{err}");
            assert!(!err.contains("never-read-me"));
        }
        // Wrong types fall back to defaults instead of crashing.
        let odd = r#"{"MixerConfiguration":{"MixSettings":{"m":{"Name":5,"Volume":"x"}},"InputSettings":{"i":{"MixerIds":"m","VolumeForMix":[]}}}}"#;
        let res = parse_wave_link_settings(odd, &[]).unwrap();
        assert_eq!(res.channels[0].name, "Channel 1");
    }
}
