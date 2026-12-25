//! Pure, zero-dependency Voicemeeter / Voicemeeter Banana / Potato (`.xml`) importer.
//!
//! Voicemeeter repeats `<Strip index=N>` and `<Bus index=N>` once per group of settings, keeps names
//! in `<LabelStrip1>` text and opens `<VoiceMeeterParameters>` twice in newer versions.
//!
//! Converts `<VBAudioVoicemeeterSettings>` exports into AudTato [`ChannelState`] strips and
//! [`MasterBusState`] buses, fuzzy-matching hardware endpoints against enumerated WASAPI devices.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use uuid::Uuid;

use crate::audio::app_routing::classify_virtual_sink_name;
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AudioSource, BananaBus, BusRoutingMatrix, ChannelConfig,
    ChannelKind, ChannelMixSend, ChannelState, CustomMixState, EqBandKind, HighPassFilterConfig,
    InputChannelMode, IntellipanMode, MasterBusState, MixKind, ParametricEqBand, SimpleFxConfig,
    VoicePreset, MAX_CHANNELS, MAX_COMP_ATTACK_MS, MAX_COMP_MAKEUP_DB, MAX_COMP_RATIO,
    MAX_COMP_RELEASE_MS, MAX_COMP_THRESHOLD_DB, MAX_EQ_FREQ_HZ, MAX_EQ_GAIN_DB, MAX_EQ_Q,
    MAX_GAIN_DB, MAX_GATE_ATTACK_MS, MAX_GATE_HOLD_MS, MAX_GATE_RELEASE_MS, MAX_GATE_THRESHOLD_DB,
    MAX_LIMITER_CEILING_DB, MAX_NAME_LEN, MIN_COMP_ATTACK_MS, MIN_COMP_MAKEUP_DB, MIN_COMP_RATIO,
    MIN_COMP_RELEASE_MS, MIN_COMP_THRESHOLD_DB, MIN_EQ_FREQ_HZ, MIN_EQ_GAIN_DB, MIN_EQ_Q,
    MIN_GAIN_DB, MIN_GATE_ATTACK_MS, MIN_GATE_HOLD_MS, MIN_GATE_RELEASE_MS, MIN_GATE_THRESHOLD_DB,
    MIN_LIMITER_CEILING_DB,
};
use crate::domain::presets::apply_simple_comp_gate;
use crate::domain::setup_import::{hardware_first_mix_order, wire_mic_mix_to_cable, SetupImport};
use crate::error::{AudTatoError, Result};

/// Guard against accidentally loading huge non-settings files.
pub const MAX_VOICEMEETER_XML_BYTES: usize = 2 * 1024 * 1024;

/// Potato parametric strip EQ cells (mapped onto AudTato bands 1..=6).
const VM_EQ_CELLS: usize = 6;

/// 2-channel USB/XLR interfaces whose unused Ch 2 jack hums when a mono mic strip sums both.
const XLR_INTERFACE_KEYWORDS: [&str; 16] = [
    "focusrite",
    "scarlett",
    "analogue 1 + 2",
    "analog 1 + 2",
    "umc",
    "behringer",
    "motu",
    "audient",
    "steinberg",
    "volt",
    "ssl",
    "presonus",
    "komplete audio",
    "goxlr",
    "line 1/2",
    "line 1 / 2",
];

/// Matches Voicemeeter virtual playback endpoints (`1` = VAIO, `2` = VAIO Aux, `3` = VAIO 3)
/// excluding any endpoint id already assigned to an output bus or another strip.
pub(crate) fn match_voicemeeter_vaio_output<'a>(
    slot: usize,
    devices: &'a [AudioDeviceInfo],
    excluded_ids: &HashSet<String>,
) -> Option<&'a AudioDeviceInfo> {
    let find = |slot1_name: &str| {
        devices.iter().find(|d| {
            if d.direction != AudioDirection::Output || excluded_ids.contains(&d.id) {
                return false;
            }
            let lower = d.name.to_ascii_lowercase();
            match slot {
                1 => {
                    lower.contains(slot1_name)
                        && !lower.contains("aux")
                        && !lower.contains("vaio3")
                        && !lower.contains("vaio 3")
                        && !lower.starts_with("voicemeeter in ")
                }
                2 => {
                    (lower.contains("voicemeeter aux input")
                        || (lower.contains("voicemeeter") && lower.contains("aux")))
                        && !lower.contains("vaio3")
                        && !lower.contains("vaio 3")
                }
                3 => lower.contains("vaio3") || lower.contains("vaio 3"),
                _ => false,
            }
        })
    };
    // Every device of the driver ends in "(VB-Audio Voicemeeter VAIO)", also the separate
    // "Voicemeeter In 1" to "In 5" of newer versions, so the exact name goes first.
    find("voicemeeter input").or_else(|| find("voicemeeter vaio"))
}

#[derive(Debug, Clone)]
struct RawTag {
    name: String,
    attrs: HashMap<String, String>,
}

/// Parses a Voicemeeter / Banana / Potato `.xml` file and matches its devices against `devices`.
pub fn parse_voicemeeter_xml(xml: &str, devices: &[AudioDeviceInfo]) -> Result<SetupImport> {
    if xml.len() > MAX_VOICEMEETER_XML_BYTES {
        return Err(AudTatoError::validation(
            "xml",
            "Voicemeeter XML exceeds the 2 MiB size limit",
        ));
    }
    let trimmed = xml.trim_start_matches('\u{FEFF}').trim();
    if trimmed.is_empty() {
        return Err(AudTatoError::validation("xml", "Voicemeeter XML is empty"));
    }

    let mut doc = parse_xml_document(trimmed)?;
    if !doc.has_vm_root {
        return Err(AudTatoError::validation(
            "xml",
            "this isn't a Voicemeeter settings file",
        ));
    }
    if doc.strips.is_empty() && doc.buses.is_empty() {
        return Err(AudTatoError::validation(
            "xml",
            "this Voicemeeter file has no channels in it",
        ));
    }

    let is_potato = doc.strips.keys().any(|&k| k > 5)
        || doc.buses.keys().any(|&k| k > 5)
        || doc.output_devs.keys().any(|&k| k > 3)
        || doc
            .strips
            .values()
            .any(|a| a.contains_key("busa4") || a.contains_key("busa5") || a.contains_key("busb3"));
    let is_standard = doc.strips.len() == 3
        && doc.buses.len() == 2
        && !doc.strips.values().any(|a| a.contains_key("busa2"));
    // Hardware strips come first: 2 in Voicemeeter, 3 in Banana, 5 in Potato.
    let (app, hw_strips) = if is_potato {
        ("Voicemeeter Potato", 5)
    } else if is_standard {
        ("Voicemeeter", 2)
    } else {
        ("Voicemeeter Banana", 3)
    };
    if is_standard {
        // Its second hardware output repeats A, and its second bus is B.
        let a_level = doc.buses.get(&1).cloned();
        if let Some(b) = doc.buses.remove(&2) {
            doc.buses.insert(4, b);
        }
        if doc.output_devs.contains_key(&2) {
            doc.buses.extend(a_level.map(|a| (2, a)));
            for attrs in doc.strips.values_mut() {
                if let Some(a) = attrs.get("busa").cloned() {
                    attrs.insert("busa2".to_owned(), a);
                }
            }
        }
    }

    let all_extra_specs: &[ExtraBusSpec] = if is_potato {
        POTATO_EXTRA_BUSES
    } else {
        BANANA_EXTRA_BUSES
    };
    let bus_label = |id: &str| {
        let name = doc.labels.get(&format!("bus{}", id.to_ascii_lowercase()));
        name.map_or_else(|| id.to_owned(), |name| clip(&format!("{id} {name}"), 40))
    };
    let mut active_extra_specs: Vec<ExtraBusSpec> = Vec::new();
    let mut custom_mixes: Vec<CustomMixState> = Vec::new();
    for &spec in all_extra_specs {
        let strip_routed = doc
            .strips
            .values()
            .any(|attrs| parse_bool_attr(attrs, spec.attr) == Some(true));
        let has_output_dev = spec
            .output_dev_idx
            .is_some_and(|idx| doc.output_devs.contains_key(&idx));
        let has_non_default_bus = doc.buses.get(&spec.bus_idx).is_some_and(|attrs| {
            parse_f32_attr(attrs, &["dblevel", "gain"]).is_some_and(|db| db.abs() > 0.01)
                || parse_bool_attr(attrs, "mute") == Some(true)
        });
        if strip_routed || has_output_dev || has_non_default_bus {
            active_extra_specs.push(spec);
            custom_mixes.push(CustomMixState {
                id: Uuid::new_v4(),
                name: bus_label(spec.name),
                kind: spec.kind,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: spec.color_accent.to_owned(),
            });
        }
    }

    let mut matched_devices = 0usize;
    let mut unmatched_devices = Vec::new();
    let mut unmatched_seen = HashSet::new();

    // Build MasterBusState (A1 = monitor, B1 = stream) and map active A2/A3/B2 (+ Potato A4/A5/B3)
    // directly into Custom Mixes first so virtual VAIO strip binding never collides with output buses.
    let mut master = MasterBusState {
        voicemeeter_mode: true,
        dual_output_mirror_audition: false,
        monitor_label: Some(bus_label("A1")),
        stream_label: Some(bus_label("B1")),
        ..MasterBusState::default()
    };

    let mut unmatched_outputs = Vec::new();
    for (out_idx, raw_name) in &doc.output_devs {
        let target = if *out_idx == 1 {
            Some(BusTarget::Builtin(BananaBus::A1))
        } else {
            active_extra_specs
                .iter()
                .position(|s| s.output_dev_idx == Some(*out_idx))
                .map(BusTarget::Custom)
        };
        let Some(target) = target else {
            continue;
        };
        if let Some(dev) = fuzzy_match_device(raw_name, AudioDirection::Output, devices) {
            match target {
                BusTarget::Builtin(bus) => {
                    master.bus_mut(bus).output_device_id = Some(dev.id.clone())
                }
                BusTarget::Custom(idx) => custom_mixes[idx].output_device_id = Some(dev.id.clone()),
            }
            matched_devices += 1;
        } else {
            unmatched_outputs.push(raw_name.clone());
        }
    }

    let mut buses_imported = 0usize;
    let b1_bus_idx = if is_potato { 6 } else { 4 };
    let max_bus_idx = if is_potato { 8 } else { 5 };
    for (bus_idx, attrs) in &doc.buses {
        let bus_idx = *bus_idx;
        if !(1..=max_bus_idx).contains(&bus_idx) {
            continue;
        }
        buses_imported += 1;
        let db =
            parse_f32_attr(attrs, &["dblevel", "gain"]).map(|v| v.clamp(MIN_GAIN_DB, MAX_GAIN_DB));
        let muted = parse_bool_attr(attrs, "mute");
        let target = if bus_idx == 1 {
            Some(BusTarget::Builtin(BananaBus::A1))
        } else if bus_idx == b1_bus_idx {
            Some(BusTarget::Builtin(BananaBus::B1))
        } else {
            active_extra_specs
                .iter()
                .position(|s| s.bus_idx == bus_idx)
                .map(BusTarget::Custom)
        };
        match target {
            Some(BusTarget::Builtin(bus)) => {
                let slot = master.bus_mut(bus);
                if let Some(db) = db {
                    slot.gain_db = db;
                }
                if let Some(muted) = muted {
                    slot.muted = muted;
                }
                slot.sync_linear_gain();
            }
            Some(BusTarget::Custom(idx)) => {
                let mix = &mut custom_mixes[idx];
                if let Some(db) = db {
                    mix.gain_db = db;
                }
                if let Some(muted) = muted {
                    mix.muted = muted;
                }
            }
            None => {}
        }
    }

    let mut used_output_ids: HashSet<String> = BananaBus::ALL
        .into_iter()
        .filter_map(|b| master.bus(b).output_device_id.clone())
        .chain(
            custom_mixes
                .iter()
                .filter_map(|m| m.output_device_id.clone()),
        )
        .collect();
    let default_output_id = devices
        .iter()
        .find(|d| d.direction == AudioDirection::Output && d.is_default)
        .map(|d| d.id.as_str());
    let effective_a1 = master
        .monitor
        .output_device_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(default_output_id);
    let system_isolated = default_output_id
        .is_some_and(|def_id| effective_a1 != Some(def_id) && !used_output_ids.contains(def_id));

    let mut record_unmatched = |raw_name: &str| {
        let cleaned = strip_vm_driver_prefix(raw_name).trim();
        let display = if cleaned.is_empty() {
            raw_name.trim()
        } else {
            cleaned
        };
        if !display.is_empty() && unmatched_seen.insert(display.to_ascii_lowercase()) {
            unmatched_devices.push(display.to_owned());
        }
    };

    // Match <Strip> elements (sorted by 1-based index, capped at MAX_CHANNELS).
    let mut channels = Vec::with_capacity(doc.strips.len().min(MAX_CHANNELS));
    let mut mic_dsp_imported: Vec<String> = Vec::new();
    let mut not_carried = Vec::new();
    let mut claimed_input_ids: HashSet<String> = HashSet::new();
    let mut excluded_loopback_ids = used_output_ids.clone();
    let mut claimed_loopback_ids: HashSet<String> = HashSet::new();
    let mut claimed_default_system = false;
    for (order, (strip_idx, mut attrs)) in doc.strips.into_iter().take(MAX_CHANNELS).enumerate() {
        let raw_input_dev = doc.input_devs.get(&strip_idx).map(String::as_str);
        let matched_in = raw_input_dev.and_then(|name| {
            let found = fuzzy_match_device(name, AudioDirection::Input, devices);
            if let Some(dev) = found {
                if claimed_input_ids.insert(dev.id.clone()) {
                    matched_devices += 1;
                    Some(dev)
                } else {
                    None
                }
            } else {
                record_unmatched(name);
                None
            }
        });

        let raw_name = attrs
            .get("name")
            .or_else(|| attrs.get("label"))
            .or_else(|| {
                doc.labels.get(&if strip_idx > hw_strips {
                    format!("virtualstrip{}", strip_idx - hw_strips)
                } else {
                    format!("strip{strip_idx}")
                })
            })
            .map(String::as_str)
            .unwrap_or("");
        let name = sanitize_strip_name(raw_name, strip_idx, hw_strips);
        let kind = infer_strip_kind(strip_idx, &name, raw_input_dev, hw_strips);

        let vaio_slot = strip_idx.checked_sub(hw_strips).filter(|&slot| slot > 0);
        if vaio_slot.is_some() {
            // Virtual strips have no gate or compressor; the file holds unused defaults for them.
            attrs.retain(|k, _| !k.starts_with("comp") && !k.starts_with("gate"));
        }
        let mut unisolated_system_fallback = false;
        let source = if let Some(dev) = matched_in {
            AudioSource::InputDevice {
                device_id: dev.id.clone(),
            }
        } else if let Some(slot) = vaio_slot {
            if let Some(dev) = match_voicemeeter_vaio_output(slot, devices, &excluded_loopback_ids)
            {
                excluded_loopback_ids.insert(dev.id.clone());
                claimed_loopback_ids.insert(dev.id.clone());
                matched_devices += 1;
                AudioSource::LoopbackDevice {
                    device_id: dev.id.clone(),
                }
            } else if slot == 1 && !claimed_default_system {
                claimed_default_system = true;
                unisolated_system_fallback = !system_isolated;
                AudioSource::DefaultSystemLoopback
            } else {
                not_carried.push(format!(
                    "Sound for {name}: it came in through a Voicemeeter device this PC doesn't have. Pick its apps on the channel."
                ));
                AudioSource::None
            }
        } else {
            AudioSource::None
        };

        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name,
                kind,
                input_device_id: None,
                color_accent: None,
                source: Some(source),
            },
            order,
        );

        let gain_db = parse_f32_attr(&attrs, &["dblevel", "gain"])
            .unwrap_or(0.0)
            .clamp(MIN_GAIN_DB, MAX_GAIN_DB);
        let muted = parse_bool_attr(&attrs, "mute").unwrap_or(false);
        // Potato stores one level per bus (`layer1..5` = A1..A5, `layer6..8` = B1..B3).
        let layer_db = |bus_idx: usize| {
            parse_f32_attr(&attrs, &[format!("layer{bus_idx}").as_str()])
                .map_or(gain_db, |v| v.clamp(MIN_GAIN_DB, MAX_GAIN_DB))
        };
        ch.monitor_gain_db = layer_db(1);
        ch.stream_gain_db = layer_db(b1_bus_idx);
        ch.monitor_muted = muted;
        ch.stream_muted = muted;
        ch.solo = parse_bool_attr(&attrs, "solo").unwrap_or(false);
        ch.mono = parse_bool_attr(&attrs, "mono").unwrap_or(false);

        let routes = parse_strip_routes(&attrs);
        ch.set_bus_routes(routes);
        if unisolated_system_fallback && ch.route_to_monitor {
            ch.set_route(BananaBus::A1, false);
            not_carried.push(format!(
                "{} in {}. Voicemeeter's audio devices aren't on this PC, so you hear it straight from Windows instead.",
                ch.name,
                bus_label("A1")
            ));
        }
        ch.custom_sends = active_extra_specs
            .iter()
            .zip(&custom_mixes)
            .map(|(spec, mix)| ChannelMixSend {
                mix_id: mix.id,
                gain_db: layer_db(spec.bus_idx),
                muted,
                routed: parse_bool_attr(&attrs, spec.attr).unwrap_or(false),
            })
            .collect();
        ch.sync_linear_gains();
        apply_strip_dsp(&attrs, &mut ch);

        // Optional 2D Intellipan hints (Color Panel / Stereo Pan); Voice Modulation `fx_x/fx_y`
        // stands in for the color panel when no `color_*` attribute exists.
        let pan_x = parse_f32_attr(&attrs, &["pan_x", "panx"])
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let pan_y = parse_f32_attr(&attrs, &["pan_y", "pany"])
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let has_color_attr = ["color_x", "colorx", "color_y", "colory"]
            .iter()
            .any(|k| attrs.contains_key(*k));
        let (color_x_keys, color_y_keys): (&[&str], &[&str]) = if has_color_attr {
            (&["color_x", "colorx"], &["color_y", "colory"])
        } else {
            (&["fx_x", "fxx"], &["fx_y", "fxy"])
        };
        let color_x = parse_f32_attr(&attrs, color_x_keys)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let color_y = parse_f32_attr(&attrs, color_y_keys)
            .unwrap_or(0.0)
            .clamp(-1.0, 1.0);
        let has_color = color_x.abs() > 0.001 || color_y.abs() > 0.001;
        let has_pan = pan_x.abs() > 0.001 || pan_y.abs() > 0.001;
        if has_color || has_pan {
            ch.intellipan.enabled = true;
            ch.intellipan.mode = if has_color {
                IntellipanMode::ColorPanel
            } else {
                IntellipanMode::StereoPan
            };
            ch.intellipan.set_color(color_x, color_y);
            ch.intellipan.set_pan(pan_x, pan_y);
            ch.intellipan.sync_active_xy();
        }

        // Mono XLR mic on a 2-ch interface: pull only the plugged jack (no Ch 2 hum).
        let xlr_mode = (ch.kind == ChannelKind::Mic && ch.mono && {
            let dev = format!(
                "{} {}",
                raw_input_dev.unwrap_or(""),
                matched_in.map_or("", |d| d.name.as_str())
            )
            .to_ascii_lowercase();
            XLR_INTERFACE_KEYWORDS.iter().any(|k| dev.contains(k))
        })
        .then(|| {
            // `in1`/`in2` = interface channels feeding L/R; both on the same even jack = right.
            match (
                parse_usize_attr(&attrs, "in1"),
                parse_usize_attr(&attrs, "in2"),
            ) {
                (Some(l), Some(r)) if l == r && l % 2 == 0 => InputChannelMode::MonoRight,
                _ => InputChannelMode::MonoLeft,
            }
        });
        if let Some(mode) = xlr_mode {
            ch.input_mode = mode;
        }

        let insert_on_strip = attrs.iter().any(|(k, v)| {
            (k == "insert" || k.starts_with("patch_insert") || k.starts_with("patchinsert"))
                && parse_bool_value(v) == Some(true)
        });
        if insert_on_strip
            || doc
                .insert_channels
                .iter()
                .any(|&n| insert_channel_strip(n, hw_strips) == strip_idx)
        {
            not_carried.push(format!(
                "Effects inserted on {} from another program. Add those plugins to the channel in AudTato.",
                ch.name
            ));
        }
        for (label, used) in [
            (
                "Reverb and delay",
                ["sendr", "sendd", "sendfx1", "sendfx2"].as_slice(),
            ),
            ("Modulation pad", &["modpanelx", "modpanely"]),
            ("Karaoke and center mute", &["karaoke", "muc"]),
        ] {
            if used
                .iter()
                .any(|k| parse_f32_attr(&attrs, &[k]).is_some_and(|v| v != 0.0))
            {
                not_carried.push(format!("{label} on {}.", ch.name));
            }
        }

        if ch.kind == ChannelKind::Mic {
            let dsp = &ch.dsp_chain;
            for (on, label) in [
                (dsp.noise_suppression.enabled, "Noise removal"),
                (dsp.eq.enabled || dsp.eq.high_pass.enabled, "EQ"),
                (dsp.compressor.enabled, "Compressor"),
                (dsp.noise_gate.enabled, "Gate"),
                (dsp.limiter.enabled, "Limiter"),
                (ch.intellipan.enabled, "Tone and pan"),
                (
                    xlr_mode == Some(InputChannelMode::MonoLeft),
                    "Left input only",
                ),
                (
                    xlr_mode == Some(InputChannelMode::MonoRight),
                    "Right input only",
                ),
            ] {
                if on && !mic_dsp_imported.iter().any(|l| l == label) {
                    mic_dsp_imported.push(label.to_owned());
                }
            }
        }

        channels.push(ch);
    }

    for raw_name in unmatched_outputs {
        record_unmatched(&raw_name);
    }

    for (id, bus_idx) in [("A1", 1), ("B1", b1_bus_idx)]
        .into_iter()
        .chain(all_extra_specs.iter().map(|spec| (spec.name, spec.bus_idx)))
    {
        if doc.bus_eq.contains(&bus_idx)
            && doc
                .buses
                .get(&bus_idx)
                .is_some_and(|a| parse_bool_attr(a, "eqon") == Some(true))
        {
            not_carried.push(format!("Equalizer on {}.", bus_label(id)));
        }
        if doc.buses.get(&bus_idx).is_some_and(|a| {
            ["mono", "busmode"]
                .iter()
                .any(|k| parse_bool_attr(a, k) == Some(true))
        }) {
            not_carried.push(format!("Mono or surround mode on {}.", bus_label(id)));
        }
    }
    not_carried.extend(doc.other_features.iter().map(|f| (*f).to_owned()));

    used_output_ids.extend(claimed_loopback_ids);
    let auto_wired_mic_output = wire_mic_mix_to_cable(
        &channels,
        &mut master,
        &mut custom_mixes,
        devices,
        &used_output_ids,
    );
    matched_devices += usize::from(auto_wired_mic_output.is_some());
    let mix_order = hardware_first_mix_order(&custom_mixes);

    let strips_imported = channels.len();
    Ok(SetupImport {
        app,
        channels,
        master,
        custom_mixes,
        mix_order,
        strips_imported,
        buses_imported,
        matched_devices,
        unmatched_devices,
        mic_dsp_imported,
        auto_wired_mic_output,
        effects: Vec::new(),
        not_carried,
    })
}

/// Maps Voicemeeter strip DSP (Denoiser, Limit, Comp / Gate / Audibility, 3-band and Potato
/// parametric EQ) onto `ch`, clamping every value to AudTato's canonical ranges.
fn apply_strip_dsp(attrs: &HashMap<String, String>, ch: &mut ChannelState) {
    let f = |keys: &[&str]| parse_f32_attr(attrs, keys);
    let has_any = |keys: &[&str]| keys.iter().any(|k| attrs.contains_key(*k));
    // Voicemeeter macro knobs span 0.0..=10.0.
    let knob = |raw: f32| {
        if raw > 0.05 {
            (raw / 10.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };

    if let Some(d) = f(&["denoiser"]).filter(|&d| d > 0.05) {
        ch.dsp_chain.noise_suppression.enabled = true;
        ch.dsp_chain.noise_suppression.strength = (d / 10.0).clamp(0.25, 1.0);
    }
    // `limit` defaults to +12 dB (off); anything dragged below is a real ceiling.
    if let Some(limit) = f(&["limit"]).filter(|&l| l < 11.9) {
        ch.dsp_chain.limiter.enabled = true;
        ch.dsp_chain.limiter.ceiling_db =
            limit.clamp(MIN_LIMITER_CEILING_DB, MAX_LIMITER_CEILING_DB);
    }

    let comp_raw = f(&["comp"]).unwrap_or(0.0);
    let comp_ratio = f(&["compratio", "comp_ratio"]);
    let comp_thr = f(&["compthreshold", "comp_threshold"]);
    let comp_detailed = has_any(&[
        "compgainin",
        "comp_gainin",
        "compgainout",
        "comp_gainout",
        "compratio",
        "comp_ratio",
        "compattack",
        "comp_attack",
        "comprelease",
        "comp_release",
        "compthreshold",
        "comp_threshold",
        "compautogain",
        "comp_autogain",
    ]);
    let comp_on = comp_detailed
        && match comp_ratio {
            // 1:1 is off, whatever the threshold says.
            Some(ratio) => ratio > 1.05,
            None => comp_raw > 0.05 || comp_thr.is_some_and(|t| t < -0.5),
        };

    let gate_raw = f(&["gate"]).unwrap_or(0.0);
    let gate_thr = f(&["gatethreshold", "gate_threshold", "gatedb", "gate_db"]);
    let gate_detailed = has_any(&[
        "gatethreshold",
        "gate_threshold",
        "gatedb",
        "gate_db",
        "gatehold",
        "gate_hold",
        "gateattack",
        "gate_attack",
        "gaterelease",
        "gate_release",
        "gatedamping",
        "gate_damping",
    ]);
    let gate_on =
        gate_detailed && (gate_raw > 0.05 || gate_thr.is_some_and(|t| t > -59.5 && t < -0.5));

    // 1-knob comp/gate fallback; detailed parameters refine it below.
    let (comp_norm, gate_norm) = (knob(comp_raw), knob(gate_raw));
    if comp_norm > 0.0 || gate_norm > 0.0 {
        apply_simple_comp_gate(comp_norm, gate_norm, &mut ch.dsp_chain);
        ch.simple_fx = SimpleFxConfig {
            preset: VoicePreset::Custom,
            comp_amount: comp_norm,
            gate_amount: gate_norm,
        };
    }
    if comp_on {
        let c = &mut ch.dsp_chain.compressor;
        c.enabled = true;
        c.threshold_db = comp_thr
            .unwrap_or(c.threshold_db)
            .clamp(MIN_COMP_THRESHOLD_DB, MAX_COMP_THRESHOLD_DB);
        c.ratio = comp_ratio
            .unwrap_or(c.ratio)
            .clamp(MIN_COMP_RATIO, MAX_COMP_RATIO);
        c.attack_ms = f(&["compattack", "comp_attack"])
            .unwrap_or(c.attack_ms)
            .clamp(MIN_COMP_ATTACK_MS, MAX_COMP_ATTACK_MS);
        c.release_ms = f(&["comprelease", "comp_release"])
            .unwrap_or(c.release_ms)
            .clamp(MIN_COMP_RELEASE_MS, MAX_COMP_RELEASE_MS);
        let auto_gain = parse_bool_attr(attrs, "compautogain")
            .or_else(|| parse_bool_attr(attrs, "comp_autogain"))
            == Some(true);
        let mild_auto = 0.5 * (-10.0 - c.threshold_db) * (1.0 - 1.0 / c.ratio);
        // Gain into the compressor equals a lower threshold plus the same gain after it.
        let gain_in = f(&["compgainin", "comp_gainin"]).unwrap_or(0.0);
        let gain_out = f(&["compgainout", "comp_gainout"]);
        c.makeup_gain_db = match (gain_out, auto_gain) {
            (None, false) => c.makeup_gain_db + gain_in,
            (out, auto) => out.unwrap_or(0.0) + gain_in + if auto { mild_auto } else { 0.0 },
        }
        .clamp(MIN_COMP_MAKEUP_DB, MAX_COMP_MAKEUP_DB);
        c.threshold_db =
            (c.threshold_db - gain_in).clamp(MIN_COMP_THRESHOLD_DB, MAX_COMP_THRESHOLD_DB);
        ch.simple_fx.preset = VoicePreset::Custom;
        // Inverse of `apply_simple_comp_gate`'s `threshold = -10 - 20 * amount`.
        ch.simple_fx.comp_amount = if comp_norm > 0.0 {
            comp_norm
        } else {
            ((-10.0 - c.threshold_db) / 20.0).clamp(0.0, 1.0)
        };
    }
    if gate_on {
        let g = &mut ch.dsp_chain.noise_gate;
        g.enabled = true;
        g.threshold_db = gate_thr
            .unwrap_or(g.threshold_db)
            .clamp(MIN_GATE_THRESHOLD_DB, MAX_GATE_THRESHOLD_DB);
        g.attack_ms = f(&["gateattack", "gate_attack"])
            .unwrap_or(g.attack_ms)
            .clamp(MIN_GATE_ATTACK_MS, MAX_GATE_ATTACK_MS);
        g.hold_ms = f(&["gatehold", "gate_hold"])
            .unwrap_or(g.hold_ms)
            .clamp(MIN_GATE_HOLD_MS, MAX_GATE_HOLD_MS);
        g.release_ms = f(&["gaterelease", "gate_release"])
            .unwrap_or(g.release_ms)
            .clamp(MIN_GATE_RELEASE_MS, MAX_GATE_RELEASE_MS);
        ch.simple_fx.preset = VoicePreset::Custom;
        // Inverse of `apply_simple_comp_gate`'s `threshold = -70 + 40 * amount`.
        ch.simple_fx.gate_amount = if gate_norm > 0.0 {
            gate_norm
        } else {
            ((g.threshold_db + 70.0) / 40.0).clamp(0.0, 1.0)
        };
    }

    // Voicemeeter Standard/Banana 1-knob voice "Audibility" (comp + gate) when nothing else did.
    let audibility = f(&["audibility"]).unwrap_or(0.0);
    if audibility > 0.05 && !ch.dsp_chain.compressor.enabled && !ch.dsp_chain.noise_gate.enabled {
        let norm = (audibility / 10.0).clamp(0.0, 1.0);
        apply_simple_comp_gate(norm * 0.75, norm * 0.65, &mut ch.dsp_chain);
        ch.simple_fx = SimpleFxConfig {
            preset: VoicePreset::Custom,
            comp_amount: norm * 0.75,
            gate_amount: norm * 0.65,
        };
    }

    // Banana 3-band EQ (Bass / Mid / Treble).
    let eq = &mut ch.dsp_chain.eq;
    for (key, slot, kind, freq_hz, q) in [
        ("eqgain1", 0, EqBandKind::LowShelf, 80.0, 0.707),
        ("eqgain2", 3, EqBandKind::Peak, 1_000.0, 0.9),
        ("eqgain3", 7, EqBandKind::HighShelf, 10_000.0, 0.707),
    ] {
        if let Some(gain) = f(&[key]).filter(|g| g.abs() > 0.05) {
            eq.enabled = true;
            eq.bands[slot] = ParametricEqBand {
                kind,
                enabled: true,
                freq_hz,
                gain_db: gain.clamp(MIN_EQ_GAIN_DB, MAX_EQ_GAIN_DB),
                q,
            };
        }
    }

    // Potato parametric strip EQ cells (`eqcell{n}{on,type,f,gain,q}`, nested tags flattened).
    let eq_on = parse_bool_attr(attrs, "eqon")
        .or_else(|| parse_bool_attr(attrs, "eq"))
        .unwrap_or(true);
    for cell in 1..=VM_EQ_CELLS {
        let key = |field: &str| format!("eqcell{cell}{field}");
        let get = |field: &str| parse_f32_attr(attrs, &[key(field).as_str()]);
        let (kind_raw, freq, gain, q) = (get("type"), get("f"), get("gain"), get("q"));
        if !eq_on
            || (kind_raw.is_none() && freq.is_none() && gain.is_none())
            || parse_bool_attr(attrs, &key("on")) == Some(false)
        {
            continue;
        }
        let freq_hz = freq
            .unwrap_or(1_000.0)
            .clamp(MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ);
        let q = q.unwrap_or(1.0).clamp(MIN_EQ_Q, MAX_EQ_Q);
        let gain = gain.unwrap_or(0.0).clamp(MIN_EQ_GAIN_DB, MAX_EQ_GAIN_DB);
        // 0 Peak, 1 Notch, 2 BandPass, 3 LowPass, 4 HighPass, 5 LowShelf, 6 HighShelf.
        let (kind, gain_db, q) = match kind_raw.map_or(0, |t| t.round() as i32) {
            1 => (EqBandKind::Peak, MIN_EQ_GAIN_DB, q.max(8.0)),
            3 => (EqBandKind::HighShelf, MIN_EQ_GAIN_DB, q),
            4 => {
                eq.high_pass = HighPassFilterConfig {
                    enabled: true,
                    freq_hz,
                    q,
                };
                eq.enabled = true;
                continue;
            }
            5 => (EqBandKind::LowShelf, gain, q),
            6 => (EqBandKind::HighShelf, gain, q),
            _ => (EqBandKind::Peak, gain, q),
        };
        eq.bands[cell] = ParametricEqBand {
            kind,
            enabled: true,
            freq_hz,
            gain_db,
            q,
        };
        eq.enabled = true;
    }
}

/// Maps a 1-based Voicemeeter Patch Insert channel to its strip (HW strips are stereo pairs,
/// virtual strips carry 8 channels).
fn insert_channel_strip(channel: usize, hw_strips: usize) -> usize {
    let ch0 = channel.saturating_sub(1);
    if ch0 < hw_strips * 2 {
        ch0 / 2 + 1
    } else {
        hw_strips + 1 + (ch0 - hw_strips * 2) / 8
    }
}

#[derive(Debug, Clone, Copy)]
struct ExtraBusSpec {
    name: &'static str,
    attr: &'static str,
    kind: MixKind,
    color_accent: &'static str,
    output_dev_idx: Option<usize>,
    bus_idx: usize,
}

const BANANA_EXTRA_BUSES: &[ExtraBusSpec] = &[
    ExtraBusSpec {
        name: "A2",
        attr: "busa2",
        kind: MixKind::Hardware,
        color_accent: "#38BDF8",
        output_dev_idx: Some(2),
        bus_idx: 2,
    },
    ExtraBusSpec {
        name: "A3",
        attr: "busa3",
        kind: MixKind::Hardware,
        color_accent: "#A855F7",
        output_dev_idx: Some(3),
        bus_idx: 3,
    },
    ExtraBusSpec {
        name: "B2",
        attr: "busb2",
        kind: MixKind::Virtual,
        color_accent: "#14B8A6",
        output_dev_idx: None,
        bus_idx: 5,
    },
];

const POTATO_EXTRA_BUSES: &[ExtraBusSpec] = &[
    ExtraBusSpec {
        name: "A2",
        attr: "busa2",
        kind: MixKind::Hardware,
        color_accent: "#38BDF8",
        output_dev_idx: Some(2),
        bus_idx: 2,
    },
    ExtraBusSpec {
        name: "A3",
        attr: "busa3",
        kind: MixKind::Hardware,
        color_accent: "#A855F7",
        output_dev_idx: Some(3),
        bus_idx: 3,
    },
    ExtraBusSpec {
        name: "A4",
        attr: "busa4",
        kind: MixKind::Hardware,
        color_accent: "#F97316",
        output_dev_idx: Some(4),
        bus_idx: 4,
    },
    ExtraBusSpec {
        name: "A5",
        attr: "busa5",
        kind: MixKind::Hardware,
        color_accent: "#8B5CF6",
        output_dev_idx: Some(5),
        bus_idx: 5,
    },
    ExtraBusSpec {
        name: "B2",
        attr: "busb2",
        kind: MixKind::Virtual,
        color_accent: "#14B8A6",
        output_dev_idx: None,
        bus_idx: 7,
    },
    ExtraBusSpec {
        name: "B3",
        attr: "busb3",
        kind: MixKind::Virtual,
        color_accent: "#10B981",
        output_dev_idx: None,
        bus_idx: 8,
    },
];

enum BusTarget {
    Builtin(BananaBus),
    Custom(usize),
}

fn default_strip_name(index: usize, hw_strips: usize) -> String {
    match index.saturating_sub(hw_strips) {
        0 => format!("HW Input {index}"),
        1 => "VAIO".to_owned(),
        2 => "VAIO Aux".to_owned(),
        3 => "VAIO 3".to_owned(),
        _ => format!("Input {index}"),
    }
}

/// First `max` characters of `text`, without control characters or outer spaces.
pub(crate) fn clip(text: &str, max: usize) -> String {
    let clean: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    clean.trim().to_owned()
}

fn sanitize_strip_name(raw: &str, index: usize, hw_strips: usize) -> String {
    let name = clip(raw, MAX_NAME_LEN);
    if name.is_empty() {
        default_strip_name(index, hw_strips)
    } else {
        name
    }
}

fn infer_strip_kind(
    index: usize,
    name: &str,
    input_dev: Option<&str>,
    hw_strips: usize,
) -> ChannelKind {
    let lower = name.to_ascii_lowercase();
    let dev_lower = input_dev.unwrap_or("").to_ascii_lowercase();
    let combined = format!("{lower} {dev_lower}");

    if ["mic", "xlr", "shure", "yeti", "rode", "sm7", "wave:"]
        .iter()
        .any(|k| combined.contains(k))
    {
        ChannelKind::Mic
    } else if [
        "discord",
        "chat",
        "comms",
        "communic",
        "teamspeak",
        "zoom",
        "slack",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        ChannelKind::VoiceChat
    } else if [
        "music",
        "media",
        "spotify",
        "tidal",
        "apple music",
        "foobar",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        ChannelKind::Music
    } else if ["game", "gaming"].iter().any(|k| lower.contains(k)) {
        ChannelKind::Game
    } else if ["browser", "chrome", "firefox", "edge", "brave", "youtube"]
        .iter()
        .any(|k| lower.contains(k))
    {
        ChannelKind::Browser
    } else if ["system", "desktop", "vaio"]
        .iter()
        .any(|k| lower.contains(k))
        || index == hw_strips + 1
    {
        ChannelKind::System
    } else if index <= hw_strips
        && input_dev.is_some_and(|d| classify_virtual_sink_name(d).is_none())
    {
        // A real input whose name isn't in English ("Mikrofon", "Headset").
        ChannelKind::Mic
    } else {
        ChannelKind::Aux
    }
}

fn parse_strip_routes(attrs: &HashMap<String, String>) -> BusRoutingMatrix {
    let a1 = parse_bool_attr(attrs, "busa1").or_else(|| parse_bool_attr(attrs, "busa"));
    let b1 = parse_bool_attr(attrs, "busb1").or_else(|| parse_bool_attr(attrs, "busb"));
    let has_extra_route = ["busa2", "busa3", "busa4", "busa5", "busb2", "busb3"]
        .iter()
        .any(|k| attrs.contains_key(*k));

    if a1.is_none() && b1.is_none() && !has_extra_route {
        return BusRoutingMatrix::default();
    }
    // A2/A3/B2 (and Potato A4/A5/B3) live in `custom_sends` so Dual Physical Output stays
    // conflict-free and every imported bus gets independent per-channel faders, mutes & meters.
    BusRoutingMatrix {
        a1: a1.unwrap_or(false),
        a2: false,
        a3: false,
        b1: b1.unwrap_or(false),
        b2: false,
    }
}

fn parse_bool_attr(attrs: &HashMap<String, String>, key: &str) -> Option<bool> {
    parse_bool_value(attrs.get(key)?)
}

pub(crate) fn parse_bool_value(raw: &str) -> Option<bool> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("true") || raw == "1" {
        return Some(true);
    }
    if raw.eq_ignore_ascii_case("false") || raw == "0" {
        return Some(false);
    }
    raw.parse::<f32>().ok().map(|v| v.is_finite() && v != 0.0)
}

fn parse_f32_attr(attrs: &HashMap<String, String>, keys: &[&str]) -> Option<f32> {
    for key in keys {
        if let Some(raw) = attrs.get(*key) {
            if let Ok(v) = raw.trim().parse::<f32>() {
                if v.is_finite() {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn parse_usize_attr(attrs: &HashMap<String, String>, key: &str) -> Option<usize> {
    attrs.get(key)?.trim().parse::<usize>().ok()
}

/// Strips Voicemeeter driver prefixes (`WDM: `, `MME: `, `KS: `, `ASIO: `) case-insensitively.
pub(crate) fn strip_vm_driver_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    for prefix in ["wdm:", "mme:", "ks:", "asio:"] {
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            return trimmed[prefix.len()..].trim();
        }
    }
    trimmed
}

fn device_tokens(s: &str) -> Vec<String> {
    let all: Vec<String> = s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let substantial: Vec<String> = all.iter().filter(|t| t.len() >= 2).cloned().collect();
    let mut out = if substantial.is_empty() {
        all
    } else {
        substantial
    };
    out.sort();
    out.dedup();
    out
}

/// Fuzzy-matches a Voicemeeter device name against enumerated devices of `direction`:
/// exact (case-insensitive) -> substring -> token overlap.
pub(crate) fn fuzzy_match_device<'a>(
    raw_name: &str,
    direction: AudioDirection,
    devices: &'a [AudioDeviceInfo],
) -> Option<&'a AudioDeviceInfo> {
    let needle = strip_vm_driver_prefix(raw_name).to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }

    let candidates: Vec<(&AudioDeviceInfo, String)> = devices
        .iter()
        .filter(|d| d.direction == direction)
        .map(|d| (d, strip_vm_driver_prefix(&d.name).to_ascii_lowercase()))
        .collect();

    // 1. Exact case-insensitive match.
    if let Some((dev, _)) = candidates.iter().find(|(_, name)| name == &needle) {
        return Some(*dev);
    }

    // 2. Substring match (closest length wins).
    if let Some((dev, _)) = candidates
        .iter()
        .filter(|(_, name)| !name.is_empty() && (name.contains(&needle) || needle.contains(name)))
        .min_by_key(|(_, name)| name.len().abs_diff(needle.len()))
    {
        return Some(*dev);
    }

    // 3. Token overlap (Dice score; avoids single-word generic collisions like "USB" or "Audio").
    let needle_tokens = device_tokens(&needle);
    if needle_tokens.is_empty() {
        return None;
    }
    let needle_set: HashSet<&str> = needle_tokens.iter().map(String::as_str).collect();
    let mut best: Option<(&AudioDeviceInfo, f32, usize)> = None;

    for (dev, cand_name) in &candidates {
        let cand_tokens = device_tokens(cand_name);
        if cand_tokens.is_empty() {
            continue;
        }
        let overlap = cand_tokens
            .iter()
            .filter(|t| needle_set.contains(t.as_str()))
            .count();
        let min_required = if needle_tokens.len() == 1 { 1 } else { 2 };
        if overlap < min_required {
            continue;
        }
        let dice = (2.0 * overlap as f32) / (needle_tokens.len() + cand_tokens.len()) as f32;
        if dice < 0.45 {
            continue;
        }
        if best.is_none_or(|(_, best_dice, best_ov)| {
            dice > best_dice || ((dice - best_dice).abs() < 1e-4 && overlap > best_ov)
        }) {
            best = Some((*dev, dice, overlap));
        }
    }

    best.map(|(dev, _, _)| dev)
}

// --- Minimal, strict XML parser (no external crate) ---

struct ParsedVmDoc {
    has_vm_root: bool,
    input_devs: BTreeMap<usize, String>,
    output_devs: BTreeMap<usize, String>,
    strips: BTreeMap<usize, HashMap<String, String>>,
    buses: BTreeMap<usize, HashMap<String, String>>,
    /// Global 1-based Patch Insert channels (`<PatchInsert cN>`, `<Patch>`/`<Option>` `patchinsertN`).
    insert_channels: Vec<usize>,
    /// User names by `strip1`, `virtualstrip1`, `busa1`, `busb1`...
    labels: HashMap<String, String>,
    /// Buses with at least one equalizer band that changes the sound.
    bus_eq: HashSet<usize>,
    /// Program-wide features in use that AudTato has no place for.
    other_features: BTreeSet<&'static str>,
}

fn parse_xml_document(input: &str) -> Result<ParsedVmDoc> {
    let mut doc = ParsedVmDoc {
        has_vm_root: false,
        input_devs: BTreeMap::new(),
        output_devs: BTreeMap::new(),
        strips: BTreeMap::new(),
        buses: BTreeMap::new(),
        insert_channels: Vec::new(),
        labels: HashMap::new(),
        bus_eq: HashSet::new(),
        other_features: BTreeSet::new(),
    };
    // Nested / indexed `<EQ>`, `<EQCell>` and `<Patch>` data, flattened into strip attributes.
    let mut strip_extra: BTreeMap<usize, HashMap<String, String>> = BTreeMap::new();
    let mut next_strip_idx = 1usize;
    let mut next_bus_idx = 1usize;
    let mut cur_strip: Option<usize> = None;
    let mut cur_eq: Option<usize> = None;
    let mut vban_on = false;

    walk_xml_tags(input, |tag| {
        let (name, mut attrs) = match tag {
            XmlTag::Close(name) => {
                match name.as_str() {
                    "strip" => cur_strip = None,
                    "eq" | "stripeq" => cur_eq = None,
                    _ => {}
                }
                return;
            }
            XmlTag::Open(name, attrs) => (name, attrs),
        };
        if name == "vbaudiovoicemeetersettings" {
            doc.has_vm_root = true;
        }
        if !doc.has_vm_root {
            return;
        }
        let index = parse_usize_attr(&attrs, "index").filter(|&n| n > 0);
        let dev_name = || {
            attrs
                .get("name")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "-")
                .map(str::to_owned)
        };
        // An ASIO output is stored as the driver's id, which means nothing to a reader.
        let is_asio = attrs.get("type").is_some_and(|t| t == "256");
        // One band of the 6-band strip or bus equalizer; both sides hold the same values.
        let eq_cell = parse_usize_attr(&attrs, "cell");
        let left_side = parse_usize_attr(&attrs, "channel") == Some(1);
        match name.as_str() {
            "inputdev" => {
                if let (Some(idx), Some(name)) = (index, dev_name()) {
                    doc.input_devs.insert(idx, name);
                }
            }
            "outputdev" => {
                if let (Some(idx), Some(name)) = (index, dev_name()) {
                    let name = if is_asio {
                        "ASIO device".to_owned()
                    } else {
                        name
                    };
                    doc.output_devs.insert(idx, name);
                }
            }
            "strip" if eq_cell.is_some() => {
                if let (Some(idx), Some(cell), true) = (index, eq_cell, left_side) {
                    if eq_cell_changes_sound(&attrs) {
                        let extra = strip_extra.entry(idx).or_default();
                        for (src, field) in [
                            ("eqon", "on"),
                            ("eqtype", "type"),
                            ("freq", "f"),
                            ("dblevel", "gain"),
                            ("q", "q"),
                        ] {
                            if let Some(v) = attrs.remove(src) {
                                extra.insert(format!("eqcell{cell}{field}"), v);
                            }
                        }
                    }
                }
            }
            "strip" => {
                let idx = index.unwrap_or(next_strip_idx);
                next_strip_idx = next_strip_idx.max(idx + 1);
                cur_strip = Some(idx);
                let strip = doc.strips.entry(idx).or_default();
                for (key, value) in attrs {
                    // The pads span half of AudTato's -1..1 range from left to right.
                    let (key, scale) = match key.as_str() {
                        "dblimit" => ("limit", 1.0),
                        "denoiser_g" => ("denoiser", 1.0),
                        "audibility_c" => ("comp", 1.0),
                        "audibility_g" => ("gate", 1.0),
                        "colorpanelx" => ("color_x", 2.0),
                        "colorpanely" => ("color_y", 1.0),
                        "panel3dx" | "3dpanelx" => ("pan_x", 2.0),
                        other => (other, 1.0),
                    };
                    let value = match value.trim().parse::<f32>() {
                        Ok(v) if scale != 1.0 => (v * scale).to_string(),
                        _ => value,
                    };
                    strip.insert(key.to_owned(), value);
                }
            }
            "stripcomp" | "stripgate" => {
                if let Some(idx) = index {
                    let prefix = &name["strip".len()..];
                    let extra = strip_extra.entry(idx).or_default();
                    for (key, value) in attrs {
                        let key = match key.as_str() {
                            "index" => continue,
                            "comprate" => "ratio",
                            "thresin" => "threshold",
                            "automakeup" => "autogain",
                            other => other,
                        };
                        extra.insert(format!("{prefix}{key}"), value);
                    }
                }
            }
            "bus" if eq_cell.is_some() => {
                if let (Some(idx), true) = (index, eq_cell_changes_sound(&attrs)) {
                    doc.bus_eq.insert(idx);
                }
            }
            "bus" => {
                let idx = index.unwrap_or(next_bus_idx);
                next_bus_idx = next_bus_idx.max(idx + 1);
                doc.buses.entry(idx).or_default().extend(attrs);
            }
            "patchinsert" => doc.insert_channels.extend(
                attrs
                    .iter()
                    .filter(|(_, v)| parse_bool_value(v) == Some(true))
                    .filter_map(|(k, _)| k.strip_prefix('c')?.parse::<usize>().ok()),
            ),
            "vban" => vban_on = parse_bool_attr(&attrs, "status") == Some(true),
            "vbanstreamin" | "vbanstreamout" => {
                if vban_on && parse_bool_attr(&attrs, "status") == Some(true) {
                    doc.other_features.insert("Network audio (VBAN).");
                }
            }
            "midimapitem" => {
                if attrs.get("b1").is_some_and(|b| b != "00") {
                    doc.other_features
                        .insert("MIDI controller buttons and faders.");
                }
            }
            "optiondev" => {
                if attrs.iter().any(|(k, v)| {
                    k.starts_with("msa") && v.trim().parse::<f32>().is_ok_and(|ms| ms > 0.0)
                }) {
                    doc.other_features.insert("Delay on the outputs.");
                }
            }
            label if label.starts_with("label") => {
                if let Some(text) = attrs.remove(XML_TEXT).filter(|t| !t.trim().is_empty()) {
                    let slot = &label["label".len()..];
                    let key = if let Some(n) = slot.strip_prefix("virtualbus") {
                        format!("busb{n}")
                    } else if let Some(n) = slot.strip_prefix("bus") {
                        format!("busa{n}")
                    } else {
                        slot.to_owned()
                    };
                    doc.labels.insert(key, text);
                }
            }
            "eq" | "stripeq" => {
                let Some(idx) = cur_strip.or(index) else {
                    return;
                };
                cur_eq = Some(idx);
                if let Some(on) = attrs.get("on").or_else(|| attrs.get("eqon")) {
                    strip_extra
                        .entry(idx)
                        .or_default()
                        .insert("eqon".to_owned(), on.clone());
                }
            }
            "eqcell" => {
                let strip = cur_eq
                    .or(cur_strip)
                    .or_else(|| parse_usize_attr(&attrs, "strip"));
                let cell = parse_usize_attr(&attrs, "cell")
                    .or(index)
                    .filter(|c| (1..=VM_EQ_CELLS).contains(c));
                if let (Some(strip), Some(cell)) = (strip, cell) {
                    let extra = strip_extra.entry(strip).or_default();
                    for (src, field) in [
                        ("on", "on"),
                        ("type", "type"),
                        ("f", "f"),
                        ("freq", "f"),
                        ("gain", "gain"),
                        ("q", "q"),
                    ] {
                        if let Some(v) = attrs.get(src) {
                            extra.insert(format!("eqcell{cell}{field}"), v.clone());
                        }
                    }
                }
            }
            "patch" | "option" => {
                let strip = if name == "patch" {
                    cur_strip.or(index)
                } else {
                    None
                };
                match strip {
                    Some(idx) => {
                        attrs.remove("index");
                        strip_extra.entry(idx).or_default().extend(attrs);
                    }
                    None => doc.insert_channels.extend(
                        attrs
                            .iter()
                            .filter(|(_, v)| parse_bool_value(v) == Some(true))
                            .filter_map(|(k, _)| {
                                k.strip_prefix("patchinsert")?.parse::<usize>().ok()
                            }),
                    ),
                }
            }
            _ => {}
        }
    })?;

    for (idx, extra) in strip_extra {
        if let Some(attrs) = doc.strips.get_mut(&idx) {
            attrs.extend(extra);
        }
    }
    Ok(doc)
}

/// True unless an equalizer band is off or flat (peak and shelf bands at 0 dB do nothing).
fn eq_cell_changes_sound(attrs: &HashMap<String, String>) -> bool {
    let flat_type = matches!(parse_usize_attr(attrs, "eqtype"), None | Some(0 | 5 | 6));
    let flat = parse_f32_attr(attrs, &["dblevel"]).is_none_or(|db| db.abs() < 0.05);
    parse_bool_attr(attrs, "eqon") != Some(false) && !(flat_type && flat)
}

/// Attribute key under which [`walk_xml_tags`] passes the text directly inside an element.
const XML_TEXT: &str = "#text";

/// One start or end tag (lowercased name); self-closing tags yield `Open` then `Close`.
pub(crate) enum XmlTag {
    Open(String, HashMap<String, String>),
    Close(String),
}

/// Minimal XML tag walker: skips comments, PIs, CDATA and declarations, decodes entities, and
/// rejects malformed or cut-off markup. Forgives a tag that was opened twice and closed once, and
/// an attribute with a missing quote, because Voicemeeter writes both.
pub(crate) fn walk_xml_tags(input: &str, mut on_tag: impl FnMut(XmlTag)) -> Result<()> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut saw_any_tag = false;

    while i < bytes.len() {
        // Advance to next '<'.
        let Some(rel_lt) = input[i..].find('<') else {
            break;
        };
        i += rel_lt;

        if input[i..].starts_with("<!--") {
            let Some(end) = input[i + 4..].find("-->") else {
                return Err(AudTatoError::validation(
                    "xml",
                    "malformed XML: unclosed comment",
                ));
            };
            i += 4 + end + 3;
            continue;
        }
        if input[i..].starts_with("<?") {
            let Some(end) = input[i + 2..].find("?>") else {
                return Err(AudTatoError::validation(
                    "xml",
                    "malformed XML: unclosed XML declaration",
                ));
            };
            i += 2 + end + 2;
            continue;
        }
        if input[i..].starts_with("<![CDATA[") {
            let Some(end) = input[i + 9..].find("]]>") else {
                return Err(AudTatoError::validation(
                    "xml",
                    "malformed XML: unclosed CDATA section",
                ));
            };
            i += 9 + end + 3;
            continue;
        }
        if input[i..].starts_with("<!") {
            let Some(end) = input[i + 2..].find('>') else {
                return Err(AudTatoError::validation(
                    "xml",
                    "malformed XML: unclosed declaration",
                ));
            };
            i += 2 + end + 1;
            continue;
        }
        if input[i..].starts_with("</") {
            i += 2;
            skip_ws(bytes, &mut i);
            let close_name = read_name(input, &mut i)?;
            skip_ws(bytes, &mut i);
            if bytes.get(i) != Some(&b'>') {
                return Err(AudTatoError::validation(
                    "xml",
                    format!("malformed XML: expected '>' closing </{close_name}>"),
                ));
            }
            i += 1;
            let opened = stack
                .iter()
                .rposition(|open| open.eq_ignore_ascii_case(&close_name))
                .ok_or_else(|| {
                    AudTatoError::validation(
                        "xml",
                        format!("malformed XML: unexpected closing tag </{close_name}>"),
                    )
                })?;
            stack.truncate(opened);
            on_tag(XmlTag::Close(close_name.to_ascii_lowercase()));
            continue;
        }

        // Opening or self-closing tag.
        saw_any_tag = true;
        i += 1; // consume '<'
        let (mut tag, self_closing) = parse_open_tag(input, &mut i)?;
        let tag_lower = tag.name.to_ascii_lowercase();
        if self_closing {
            on_tag(XmlTag::Open(tag_lower.clone(), tag.attrs));
            on_tag(XmlTag::Close(tag_lower));
        } else if ["labelstrip", "labelbus", "labelvirtual"]
            .iter()
            .any(|label| tag_lower.starts_with(label))
        {
            // Voicemeeter writes names as typed, so "Capture <TV>" or "Chat <3" is not markup.
            let end = format!("</{}>", tag.name);
            let Some((text, _)) = input[i..].split_once(end.as_str()) else {
                return Err(AudTatoError::validation(
                    "xml",
                    format!("malformed XML: unclosed tag <{}>", tag.name),
                ));
            };
            i += text.len() + end.len();
            tag.attrs
                .insert(XML_TEXT.to_owned(), decode_xml_entities(text.trim()));
            on_tag(XmlTag::Open(tag_lower.clone(), tag.attrs));
            on_tag(XmlTag::Close(tag_lower));
        } else {
            let text = input[i..].split('<').next().unwrap_or_default().trim();
            if !text.is_empty() {
                tag.attrs
                    .insert(XML_TEXT.to_owned(), decode_xml_entities(text));
            }
            on_tag(XmlTag::Open(tag_lower, tag.attrs));
            stack.push(tag.name);
        }
    }

    if !saw_any_tag {
        return Err(AudTatoError::validation(
            "xml",
            "this isn't a Voicemeeter settings file",
        ));
    }
    if let Some(unclosed) = stack.last() {
        return Err(AudTatoError::validation(
            "xml",
            format!("malformed XML: unclosed tag <{unclosed}>"),
        ));
    }
    Ok(())
}

fn parse_open_tag(input: &str, i: &mut usize) -> Result<(RawTag, bool)> {
    let bytes = input.as_bytes();
    let name = read_name(input, i)?;
    let mut attrs = HashMap::new();

    loop {
        skip_ws(bytes, i);
        let Some(&b) = bytes.get(*i) else {
            return Err(AudTatoError::validation(
                "xml",
                format!("malformed XML: unclosed tag <{name}>"),
            ));
        };
        if b == b'>' {
            *i += 1;
            return Ok((RawTag { name, attrs }, false));
        }
        if b == b'/' {
            *i += 1;
            if bytes.get(*i) != Some(&b'>') {
                return Err(AudTatoError::validation(
                    "xml",
                    format!("malformed XML: expected '/>' in <{name}>"),
                ));
            }
            *i += 1;
            return Ok((RawTag { name, attrs }, true));
        }

        let attr_name = read_name(input, i)?;
        skip_ws(bytes, i);
        if bytes.get(*i) != Some(&b'=') {
            // `srasio='0 msA1='0'` from old Voicemeeter versions leaves a stray `0'` behind.
            while bytes
                .get(*i)
                .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'>' | b'/'))
            {
                *i += 1;
            }
            continue;
        }
        *i += 1;
        skip_ws(bytes, i);
        let quote = match bytes.get(*i).copied() {
            Some(q @ (b'\'' | b'"')) => q,
            _ => {
                return Err(AudTatoError::validation(
                    "xml",
                    format!("malformed XML: expected quoted value for `{attr_name}`"),
                ));
            }
        };
        *i += 1;
        let val_start = *i;
        let Some(rel_end) = input[*i..].find(quote as char) else {
            return Err(AudTatoError::validation(
                "xml",
                format!("malformed XML: unclosed quote for attribute `{attr_name}`"),
            ));
        };
        let raw_val = &input[val_start..val_start + rel_end];
        *i = val_start + rel_end + 1;
        attrs.insert(attr_name.to_ascii_lowercase(), decode_xml_entities(raw_val));
    }
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while matches!(bytes.get(*i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        *i += 1;
    }
}

fn read_name(input: &str, i: &mut usize) -> Result<String> {
    let bytes = input.as_bytes();
    let start = *i;
    while let Some(&b) = bytes.get(*i) {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.') {
            *i += 1;
        } else {
            break;
        }
    }
    if *i == start {
        return Err(AudTatoError::validation(
            "xml",
            "malformed XML: expected tag or attribute name",
        ));
    }
    Ok(input[start..*i].to_owned())
}

pub(crate) fn decode_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
                .ok()
                .and_then(char::from_u32),
            s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(ch) => out.push(ch),
            None => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::MixColumnId;
    use crate::domain::validation::{
        validate_channel_state, validate_custom_mix, validate_master_bus,
    };

    fn dev(id: &str, name: &str, direction: AudioDirection) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.into(),
            name: name.into(),
            direction,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }
    }

    const BANANA_SAMPLE_XML: &str = "\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<!-- Voicemeeter Banana export -->
<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration>
    <InputDev index='1' type='3' name=\"WDM: Microphone (Focusrite USB Audio)\" />
    <InputDev index='2' type='3' name=\"MME: CABLE Output (VB-Audio Virtual Cable)\" />
    <InputDev index='3' type='3' name=\"KS: Unplugged Synth Interface\" />
    <OutputDev index='1' type='3' name=\"WDM: Headphones (Realtek(R) Audio)\" />
    <OutputDev index='2' type='3' name=\"MME: Speakers (Edifier R1280T)\" />
    <OutputDev index='3' type='0' name=\"\" />
  </VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
    <Strip index='1' name=\"Mic &amp; Vocal &lt;XLR&gt;\" dblevel='-2.50' mute='0' solo='1' mono='1'
           busa1='0' busa2='0' busa3='0' busb1='1' busb2='1'
           gate='3.0' comp='4.5' color_x='0.35' color_y='-0.20' unknown_attr='ignored' />
    <Strip index='2' name=\"Discord &quot;Comms&quot;\" dblevel='1.5' mute='false' solo='false' mono='false'
           busa='1' busa2='1' busa3='0' busb='0' busb2='1' pan_x='-0.40' pan_y='0.25' />
    <Strip index='3' name=\"\" dblevel='-120.0' mute='1' busa1='1' busb1='0' />
    <Strip index='4' name=\"Desktop VAIO\" dblevel='18.0' mute='0' busa1='1' busa2='0' busb1='1' />
    <Strip index='5' dblevel='-6.0' mute='0' busa1='1' busb1='1' busb2='1' />
    <Bus index='1' dblevel='-1.5' mute='0' mono='0' />
    <Bus index='2' dblevel='-4.0' mute='1' mono='0' />
    <Bus index='3' dblevel='0.0' mute='0' mono='1' />
    <Bus index='4' dblevel='2.0' mute='0' mono='0' />
    <Bus index='5' dblevel='-12.0' mute='true' mono='0' />
  </VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>";

    #[test]
    fn parses_realistic_five_strip_five_bus_banana_xml_with_entities_and_dsp() {
        let devices = vec![
            dev(
                "in-focusrite",
                "Microphone (Focusrite USB Audio)",
                AudioDirection::Input,
            ),
            dev(
                "in-cable",
                "CABLE Output (VB-Audio Virtual Cable)",
                AudioDirection::Input,
            ),
            dev(
                "out-hp",
                "Headphones (Realtek High Definition Audio)",
                AudioDirection::Output,
            ),
            dev(
                "out-spk",
                "Speakers (Edifier R1280T)",
                AudioDirection::Output,
            ),
        ];

        let res = parse_voicemeeter_xml(BANANA_SAMPLE_XML, &devices).expect("parse ok");
        assert_eq!(res.strips_imported, 5);
        assert_eq!(res.buses_imported, 5);
        assert_eq!(res.matched_devices, 4);
        assert_eq!(res.unmatched_devices, vec!["Unplugged Synth Interface"]);
        // Active Banana extra buses (A2, B2) become Custom Mixes; unused A3 is omitted.
        let extra_names: Vec<&str> = res.custom_mixes.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(extra_names, vec!["A2", "B2"]);
        for mix in &res.custom_mixes {
            validate_custom_mix(mix).expect("imported custom mix must pass validation");
        }
        let (a2_mix, b2_mix) = (&res.custom_mixes[0], &res.custom_mixes[1]);

        for ch in &res.channels {
            validate_channel_state(ch).expect("imported channel must pass validation");
        }
        validate_master_bus(&res.master).expect("imported master must pass validation");

        // Strip 1: Mic with XML entities, routes, solo, mono, DSP gate/comp, and color Intellipan.
        let s1 = &res.channels[0];
        assert_eq!(s1.name, "Mic & Vocal <XLR>");
        assert_eq!(s1.kind, ChannelKind::Mic);
        assert_eq!(
            s1.source,
            AudioSource::InputDevice {
                device_id: "in-focusrite".into()
            }
        );
        assert_eq!(s1.monitor_gain_db, -2.5);
        assert_eq!(s1.stream_gain_db, -2.5);
        assert!(s1.solo && s1.mono && !s1.monitor_muted && !s1.stream_muted);
        assert!(!s1.bus_routes.a1 && !s1.route_to_monitor);
        assert!(s1.bus_routes.b1 && s1.route_to_stream);
        assert!(!s1.bus_routes.a2 && !s1.bus_routes.a3 && !s1.bus_routes.b2);
        assert_eq!(s1.custom_sends.len(), 2);
        assert!(!s1.custom_sends[0].routed);
        assert!(s1.custom_sends[1].routed && s1.custom_sends[1].mix_id == b2_mix.id);
        assert!(s1.dsp_chain.noise_gate.enabled);
        assert!(s1.dsp_chain.compressor.enabled);
        assert!(s1.intellipan.enabled);
        assert_eq!(s1.intellipan.mode, IntellipanMode::ColorPanel);
        assert!((s1.intellipan.color_x - 0.35).abs() < 1e-5);
        assert!((s1.intellipan.color_y - (-0.20)).abs() < 1e-5);

        // Strip 2: busa/busb aliases, quotes decoded, pan Intellipan, routed to A1 + A2 + B2.
        let s2 = &res.channels[1];
        assert_eq!(s2.name, "Discord \"Comms\"");
        assert_eq!(s2.kind, ChannelKind::VoiceChat);
        assert!(s2.bus_routes.a1 && !s2.bus_routes.b1);
        assert!(s2.custom_sends[0].routed && s2.custom_sends[0].mix_id == a2_mix.id);
        assert!(s2.custom_sends[1].routed && s2.custom_sends[1].mix_id == b2_mix.id);
        assert!(s2.intellipan.enabled);
        assert_eq!(s2.intellipan.mode, IntellipanMode::StereoPan);
        assert!((s2.intellipan.pan_x - (-0.40)).abs() < 1e-5);

        // Strip 3: empty name fallback, clamped floor gain, unmatched device falls back to None.
        let s3 = &res.channels[2];
        assert_eq!(s3.name, "HW Input 3");
        assert_eq!(s3.source, AudioSource::None);
        assert_eq!(s3.monitor_gain_db, MIN_GAIN_DB);
        assert!(s3.monitor_muted && s3.stream_muted);

        // Strip 4 & 5: clamped ceiling gain and VAIO Aux fallback name.
        assert_eq!(res.channels[3].monitor_gain_db, MAX_GAIN_DB);
        assert_eq!(res.channels[4].name, "VAIO Aux");

        // Master buses A1/B1 + A2/B2 Custom Mixes; Voicemeeter mode disables Dual Output mirroring.
        assert!(res.master.voicemeeter_mode);
        assert!(!res.master.dual_output_mirror_audition);
        assert_eq!(res.master.monitor_label.as_deref(), Some("A1"));
        assert_eq!(res.master.stream_label.as_deref(), Some("B1"));
        assert_eq!(
            res.mix_order,
            vec![
                MixColumnId::Monitor,
                MixColumnId::Custom { id: a2_mix.id },
                MixColumnId::Stream,
                MixColumnId::Custom { id: b2_mix.id },
            ]
        );
        assert_eq!(
            res.master.monitor.output_device_id.as_deref(),
            Some("out-hp")
        );
        assert_eq!(res.master.monitor.gain_db, -1.5);
        assert!(!res.master.monitor.muted);
        assert_eq!(res.master.stream.gain_db, 2.0);
        assert_eq!(res.master.a2.output_device_id, None);
        assert_eq!(a2_mix.kind, MixKind::Hardware);
        assert_eq!(a2_mix.output_device_id.as_deref(), Some("out-spk"));
        assert_eq!((a2_mix.gain_db, a2_mix.muted), (-4.0, true));
        assert_eq!(b2_mix.kind, MixKind::Virtual);
        assert_eq!((b2_mix.gain_db, b2_mix.muted), (-12.0, true));
    }

    #[test]
    fn fuzzy_device_matching_strips_driver_prefixes_and_avoids_false_positives() {
        let devices = vec![
            dev("mic-1", "Microphone (Shure MV7)", AudioDirection::Input),
            dev("out-1", "Headphones (USB Audio)", AudioDirection::Output),
        ];

        assert_eq!(
            fuzzy_match_device("WDM: Shure MV7", AudioDirection::Input, &devices)
                .map(|d| d.id.as_str()),
            Some("mic-1")
        );
        assert_eq!(
            fuzzy_match_device(
                "ASIO: Microphone (Shure MV7)",
                AudioDirection::Input,
                &devices
            )
            .map(|d| d.id.as_str()),
            Some("mic-1")
        );
        // Wrong direction never matches.
        assert_eq!(
            fuzzy_match_device("WDM: Shure MV7", AudioDirection::Output, &devices),
            None
        );
        // Unrelated hardware sharing only "USB" does not false-positive match.
        assert_eq!(
            fuzzy_match_device("WDM: Blue Yeti USB Pro", AudioDirection::Output, &devices),
            None
        );
    }

    #[test]
    fn rejects_empty_malformed_non_voicemeeter_and_empty_payload_xml() {
        for bad in [
            "",
            "   \n\t ",
            "<NotVoicemeeter><Strip index='1'/></NotVoicemeeter>",
            "<VBAudioVoicemeeterSettings></VBAudioVoicemeeterSettings>",
            "<VBAudioVoicemeeterSettings><Strip index='1' name=\"unterminated /></VBAudioVoicemeeterSettings>",
            "<VBAudioVoicemeeterSettings><!-- unclosed comment",
            "<VBAudioVoicemeeterSettings><Strip index='1'></Wrong></VBAudioVoicemeeterSettings>",
        ] {
            let err = parse_voicemeeter_xml(bad, &[]).expect_err(&format!("must reject: {bad}"));
            assert!(
                matches!(err, AudTatoError::Validation { .. }),
                "expected Validation error for `{bad}`, got {err:?}"
            );
        }
    }

    #[test]
    fn case_insensitive_tags_normal_elements_and_entity_decoding() {
        let xml = r#"
            <vbaudiovoicemeetersettings>
              <voicemeeterparameters>
                <strip INDEX="1" NAME="Rock &apos;n&apos; Roll &#38; Blues" DBLEVEL="-3.25" BUSA1="true"></strip>
              </voicemeeterparameters>
            </vbaudiovoicemeetersettings>
        "#;
        let res = parse_voicemeeter_xml(xml, &[]).expect("case-insensitive parse");
        assert_eq!(res.strips_imported, 1);
        assert_eq!(res.buses_imported, 0);
        assert_eq!(res.channels[0].name, "Rock 'n' Roll & Blues");
        assert_eq!(res.channels[0].monitor_gain_db, -3.25);
        assert!(res.channels[0].bus_routes.a1 && !res.channels[0].bus_routes.b1);
    }

    #[test]
    fn parses_eight_strip_eight_bus_potato_xml_with_custom_mixes_and_sends() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <InputDev index='1' name="WDM: Microphone (Focusrite USB Audio)" />
            <InputDev index='5' name="MME: Missing Capture Card" />
            <OutputDev index='1' name="WDM: Headphones (Realtek(R) Audio)" />
            <OutputDev index='2' name="MME: Speakers (Edifier R1280T)" />
            <OutputDev index='4' name="WDM: Monitor (LG UltraGear)" />
            <OutputDev index='5' name="KS: Offline Studio DAC" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='1' dblevel='-2.0' mute='0' busa1='0' busa2='0' busa3='0' busa4='1' busa5='0' busb1='1' busb2='0' busb3='1' />
            <Strip index='2' dblevel='-3.5' mute='1' busa1='1' busa4='0' busa5='1' busb1='0' busb3='0' />
            <Strip index='3' dblevel='0.0' mute='0' busa1='1' busb1='1' />
            <Strip index='4' dblevel='-1.0' mute='0' busa4='1' />
            <Strip index='5' dblevel='-4.0' mute='0' busa5='1' busb3='1' />
            <Strip index='6' dblevel='0.0' mute='0' busa1='1' busa4='1' busb1='1' busb3='0' />
            <Strip index='7' dblevel='-6.0' mute='0' busa1='1' busb2='1' busb3='1' />
            <Strip index='8' dblevel='-9.0' mute='1' busa2='1' busa5='1' busb3='1' />
            <Bus index='1' dblevel='-1.0' mute='0' />
            <Bus index='2' dblevel='-2.5' mute='1' />
            <Bus index='3' dblevel='-3.0' mute='0' />
            <Bus index='4' dblevel='-4.5' mute='0' mono='1' />
            <Bus index='5' dblevel='-5.5' mute='1' />
            <Bus index='6' dblevel='1.5' mute='0' />
            <Bus index='7' dblevel='-8.0' mute='1' />
            <Bus index='8' dblevel='-6.5' mute='0' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;

        let devices = vec![
            dev(
                "in-focusrite",
                "Microphone (Focusrite USB Audio)",
                AudioDirection::Input,
            ),
            dev(
                "out-hp",
                "Headphones (Realtek High Definition Audio)",
                AudioDirection::Output,
            ),
            dev(
                "out-spk",
                "Speakers (Edifier R1280T)",
                AudioDirection::Output,
            ),
            dev("out-lg", "Monitor (LG UltraGear)", AudioDirection::Output),
        ];

        let res = parse_voicemeeter_xml(xml, &devices).expect("potato parse ok");
        assert_eq!(res.strips_imported, 8);
        assert_eq!(res.buses_imported, 8);
        assert_eq!(res.matched_devices, 4);
        assert_eq!(
            res.unmatched_devices,
            vec!["Missing Capture Card", "Offline Studio DAC"]
        );

        for ch in &res.channels {
            validate_channel_state(ch).expect("potato channel valid");
        }
        validate_master_bus(&res.master).expect("potato master valid");
        assert_eq!(res.custom_mixes.len(), 6);
        for mix in &res.custom_mixes {
            validate_custom_mix(mix).expect("potato custom mix valid");
        }

        // Default Potato strip names (HW Input 1..5, VAIO, VAIO Aux, VAIO 3) & kinds.
        let names: Vec<&str> = res.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "HW Input 1",
                "HW Input 2",
                "HW Input 3",
                "HW Input 4",
                "HW Input 5",
                "VAIO",
                "VAIO Aux",
                "VAIO 3",
            ]
        );
        assert_eq!(res.channels[0].kind, ChannelKind::Mic);
        assert_eq!(res.channels[3].kind, ChannelKind::Aux);
        assert_eq!(res.channels[5].kind, ChannelKind::System);

        // Built-in buses: 1->A1 (Monitor), 6->B1 (Stream); extra buses A2..A5, B2, B3 -> Custom Mixes.
        assert!(res.master.voicemeeter_mode);
        assert!(!res.master.dual_output_mirror_audition);
        assert_eq!(res.master.monitor_label.as_deref(), Some("A1"));
        assert_eq!(res.master.stream_label.as_deref(), Some("B1"));
        assert_eq!(
            res.master.monitor.output_device_id.as_deref(),
            Some("out-hp")
        );
        assert_eq!(res.master.monitor.gain_db, -1.0);
        assert!(!res.master.monitor.muted);
        assert_eq!(res.master.stream.gain_db, 1.5);
        assert!(!res.master.stream.muted);

        let by_name = |name: &str| {
            res.custom_mixes
                .iter()
                .find(|m| m.name == name)
                .expect(name)
        };
        let (a2, a3, a4, a5, b2, b3) = (
            by_name("A2"),
            by_name("A3"),
            by_name("A4"),
            by_name("A5"),
            by_name("B2"),
            by_name("B3"),
        );
        assert_eq!(
            (a2.kind, a2.output_device_id.as_deref()),
            (MixKind::Hardware, Some("out-spk"))
        );
        assert_eq!((a2.gain_db, a2.muted), (-2.5, true));
        assert_eq!(
            (a3.kind, a3.gain_db, a3.muted),
            (MixKind::Hardware, -3.0, false)
        );
        assert_eq!(
            (a4.kind, a4.output_device_id.as_deref()),
            (MixKind::Hardware, Some("out-lg"))
        );
        assert_eq!((a4.gain_db, a4.muted), (-4.5, false));
        assert_eq!(
            (a5.kind, a5.output_device_id.as_deref()),
            (MixKind::Hardware, None)
        );
        assert_eq!((a5.gain_db, a5.muted), (-5.5, true));
        assert_eq!(
            (b2.kind, b2.gain_db, b2.muted),
            (MixKind::Virtual, -8.0, true)
        );
        assert_eq!(
            (b3.kind, b3.gain_db, b3.muted),
            (MixKind::Virtual, -6.5, false)
        );

        // Per-strip custom_sends carry strip gain/mute and A2/A3/A4/A5/B2/B3 routing.
        let send_for = |ch: &ChannelState, mix_id: Uuid| {
            ch.custom_sends
                .iter()
                .find(|s| s.mix_id == mix_id)
                .cloned()
                .expect("send present")
        };
        let s1 = &res.channels[0];
        assert_eq!(s1.custom_sends.len(), 6);
        assert_eq!(
            send_for(s1, a4.id),
            ChannelMixSend {
                mix_id: a4.id,
                gain_db: -2.0,
                muted: false,
                routed: true,
            }
        );
        assert_eq!(
            send_for(s1, a5.id),
            ChannelMixSend {
                mix_id: a5.id,
                gain_db: -2.0,
                muted: false,
                routed: false,
            }
        );
        assert_eq!(
            send_for(s1, b3.id),
            ChannelMixSend {
                mix_id: b3.id,
                gain_db: -2.0,
                muted: false,
                routed: true,
            }
        );

        let s2 = &res.channels[1];
        assert_eq!(
            (
                send_for(s2, a4.id).routed,
                send_for(s2, a5.id).routed,
                send_for(s2, b3.id).routed,
                send_for(s2, a5.id).gain_db,
                send_for(s2, a5.id).muted,
            ),
            (false, true, false, -3.5, true)
        );
        // Strip 4 routed only via busa4 stays off A1/B1.
        let s4 = &res.channels[3];
        assert!(!s4.bus_routes.a1 && !s4.bus_routes.b1 && send_for(s4, a4.id).routed);

        // Strip 6 renamed to a non-keyword label still infers ChannelKind::System in Potato,
        // and only active extra buses (A4) are created.
        let renamed_vaio = r#"<VBAudioVoicemeeterSettings>
            <VoiceMeeterParameters>
                <Strip index='6' name="Main" busa4='1' />
            </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;
        let p2 = parse_voicemeeter_xml(renamed_vaio, &[]).expect("minimal potato");
        assert_eq!(p2.channels[0].kind, ChannelKind::System);
        assert_eq!(p2.custom_mixes.len(), 1);
        assert_eq!(p2.custom_mixes[0].name, "A4");
    }

    fn assert_valid_snapshot(res: &SetupImport) {
        crate::domain::validation::validate_mixer_snapshot(&crate::domain::models::MixerSnapshot {
            channels: res.channels.clone(),
            master: res.master.clone(),
            engine: crate::domain::models::AudioEngineConfig::default(),
            custom_mixes: res.custom_mixes.clone(),
            mix_order: res.mix_order.clone(),
        })
        .expect("imported snapshot must validate");
    }

    #[test]
    fn imports_full_mic_dsp_xlr_mono_patch_insert_and_audibility() {
        let xml = "<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration>
    <InputDev index='1' name='WDM: Analogue 1 + 2 (Focusrite USB Audio)' />
    <OutputDev index='1' name='WDM: Headphones (Realtek(R) Audio)' />
  </VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
    <Strip index='1' name='Mic' mono='1' busa1='0' busb1='1'
           denoiser='6.0' limit='-40' compthreshold='-24' compratio='3.5' compattack='5'
           comprelease='120' compgainout='40' gatethreshold='-45' gatehold='150'
           gateattack='2' gaterelease='300' eqgain1='3' eqgain2='-2' eqgain3='4'
           fx_x='0.3' fx_y='-0.4' patch_insert='1' />
    <Strip index='2' name='Desktop' busa1='1' limit='12' audibility='5' />
    <Bus index='1' />
  </VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>";
        let devices = vec![
            dev(
                "in-scarlett",
                "Analogue 1 + 2 (Focusrite USB Audio)",
                AudioDirection::Input,
            ),
            dev(
                "out-hp",
                "Headphones (Realtek(R) Audio)",
                AudioDirection::Output,
            ),
        ];
        let res = parse_voicemeeter_xml(xml, &devices).expect("parse ok");
        assert_valid_snapshot(&res);

        let mic = &res.channels[0];
        let dsp = &mic.dsp_chain;
        assert!(dsp.noise_suppression.enabled);
        assert!((dsp.noise_suppression.strength - 0.6).abs() < 1e-6);
        assert!(dsp.limiter.enabled);
        assert_eq!(
            dsp.limiter.ceiling_db, MIN_LIMITER_CEILING_DB,
            "ceiling clamps"
        );
        let c = &dsp.compressor;
        assert!(c.enabled);
        assert_eq!(
            (c.threshold_db, c.ratio, c.attack_ms, c.release_ms),
            (-24.0, 3.5, 5.0, 120.0)
        );
        assert_eq!(c.makeup_gain_db, MAX_COMP_MAKEUP_DB, "makeup clamps");
        let g = &dsp.noise_gate;
        assert!(g.enabled);
        assert_eq!(
            (g.threshold_db, g.hold_ms, g.attack_ms, g.release_ms),
            (-45.0, 150.0, 2.0, 300.0)
        );
        assert_eq!(mic.simple_fx.preset, VoicePreset::Custom);
        assert!((mic.simple_fx.comp_amount - 0.7).abs() < 1e-6);
        assert!((mic.simple_fx.gate_amount - 0.625).abs() < 1e-6);
        assert!(dsp.eq.enabled);
        let b = &dsp.eq.bands;
        assert_eq!(
            (b[0].kind, b[0].freq_hz, b[0].gain_db),
            (EqBandKind::LowShelf, 80.0, 3.0)
        );
        assert_eq!((b[3].kind, b[3].gain_db), (EqBandKind::Peak, -2.0));
        assert_eq!((b[7].kind, b[7].gain_db), (EqBandKind::HighShelf, 4.0));
        assert!(mic.intellipan.enabled);
        assert_eq!(mic.intellipan.mode, IntellipanMode::ColorPanel);
        assert_eq!(
            (mic.intellipan.color_x, mic.intellipan.color_y),
            (0.3, -0.4)
        );
        assert_eq!(mic.input_mode, InputChannelMode::MonoLeft);
        assert_eq!(
            res.mic_dsp_imported,
            [
                "Noise removal",
                "EQ",
                "Compressor",
                "Gate",
                "Limiter",
                "Tone and pan",
                "Left input only"
            ]
        );
        assert!(
            res.not_carried
                .iter()
                .any(|n| n.starts_with("Effects inserted on Mic")),
            "{:?}",
            res.not_carried
        );

        // `limit='12'` is Voicemeeter's "off"; Audibility drives the 1-knob comp + gate.
        let desk = &res.channels[1];
        assert!(!desk.dsp_chain.limiter.enabled);
        assert!(desk.dsp_chain.compressor.enabled && desk.dsp_chain.noise_gate.enabled);
        assert!((desk.simple_fx.comp_amount - 0.375).abs() < 1e-6);
        assert!((desk.simple_fx.gate_amount - 0.325).abs() < 1e-6);
    }

    #[test]
    fn potato_eq_cells_map_types_high_pass_and_skip_disabled_cells() {
        let xml = "<VBAudioVoicemeeterSettings>
  <VoiceMeeterParameters>
    <Strip index='1' name='Mic'>
      <EQ on='1'>
        <EQCell index='1' type='4' f='90' q='0.7' gain='0' />
        <EQCell index='2' type='0' f='250' gain='-3' q='1.4' />
        <EQCell index='3' type='1' f='60' q='2' />
        <EQCell index='4' type='6' f='12000' gain='30' q='0.7' />
        <EQCell index='5' type='0' f='3000' gain='2' on='0' />
      </EQ>
    </Strip>
    <Strip index='6' name='VAIO' />
    <Strip index='7' name='Music' eqcell1type='2' eqcell1f='500' eqcell1gain='4' />
    <Strip index='8' name='Aux' eqon='0' eqcell1type='0' eqcell1gain='6' />
    <Bus index='1' />
  </VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>";
        let res = parse_voicemeeter_xml(xml, &[]).expect("parse ok");
        assert_valid_snapshot(&res);
        let defaults = crate::domain::models::EqConfig::default();

        let eq = &res.channels[0].dsp_chain.eq;
        assert!(eq.enabled);
        assert!(eq.high_pass.enabled);
        assert_eq!((eq.high_pass.freq_hz, eq.high_pass.q), (90.0, 0.7));
        assert_eq!(
            eq.bands[1], defaults.bands[1],
            "HighPass cell feeds the HPF"
        );
        let b = &eq.bands;
        assert_eq!(
            (b[2].kind, b[2].freq_hz, b[2].gain_db, b[2].q),
            (EqBandKind::Peak, 250.0, -3.0, 1.4)
        );
        assert_eq!(
            (b[3].kind, b[3].gain_db, b[3].q),
            (EqBandKind::Peak, MIN_EQ_GAIN_DB, 8.0)
        );
        assert_eq!(
            (b[4].kind, b[4].gain_db),
            (EqBandKind::HighShelf, MAX_EQ_GAIN_DB)
        );
        assert_eq!(b[5], defaults.bands[5], "cell with on='0' is skipped");

        let flat = &res.channels[2].dsp_chain.eq.bands[1];
        assert_eq!(
            (flat.kind, flat.freq_hz, flat.gain_db),
            (EqBandKind::Peak, 500.0, 4.0)
        );
        assert_eq!(
            res.channels[3].dsp_chain.eq, defaults,
            "eqon='0' strip keeps EQ off"
        );
    }

    /// The way Voicemeeter really writes its file: a tag opened twice, one `<Strip>` line per
    /// group of settings, names in label tags.
    const REAL_BANANA: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration>
    <InputDev index='1' type='3' name="Mikrofon (Größe USB)"/>
    <InputDev index='2' type='1' name="-"/>
    <OutputDev index='1' type='3' name="Наушники (Realtek(R) Audio)"/>
    <OutputDev index='2' type='256' name="{AAAAAAAA-0000-0000-0000-000000000000}"/>
  </VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
  <VoiceMeeterParameters>
    <LabelStrip1>Müller's Mic</LabelStrip1>
    <LabelVirtualStrip1>デスクトップ</LabelVirtualStrip1>
    <LabelBus1>Наушники</LabelBus1>
    <Strip index='1' mute='0' solo='0' mono='0' busa='0' busa2='0' busa3='0' busb='1' busb2='1' dblevel='-6.50' dblimit='12' />
    <Strip index='1' ColorPanelx='0.000' ColorPanely='0.000' Panel3Dx='0.250' audibility_c='0.0' audibility_g='0.0' />
    <Strip index='4' mute='1' solo='0' mono='0' busa='1' busa2='1' busa3='0' busb='0' busb2='0' dblevel='-12.00' dblimit='12' />
    <Strip index='4' EQGain1='3.00' EQGain2='0.00' EQGain3='0.00' />
    <Strip index='5' mute='0' solo='0' mono='0' busa='1' busa2='0' busa3='0' busb='0' busb2='0' dblevel='0.00' dblimit='12' />
    <StripComp index='1' gainin='0' attack='10' release='50' knee='0.5' comprate='3.0' threshold='-20' automakeup='0' gainout='2'/>
    <StripGate index='1' thresin='-45' damping='-60' attack='0' hold='500' release='1000'/>
    <StripComp index='4' gainin='0' attack='10' release='50' knee='0.5' comprate='3.0' threshold='-20' automakeup='0' gainout='0'/>
    <Bus index='1' mute='0' dblevel='-3.00' EQon='1' />
    <Bus index='1' channel='1' cell='1' dblevel='6.00' freq='100' Q='3' />
    <Bus index='4' mute='0' dblevel='0.00' />
  </VoiceMeeterParameters>
  <VBAN status='1'><VBANStreamIn index='1' status='1'/></VBAN>
</VBAudioVoicemeeterSettings>"#;

    #[test]
    fn reads_voicemeeters_real_file_shape() {
        let devices = [
            dev("mic", "Mikrofon (Größe USB)", AudioDirection::Input),
            dev("other", "Line-In (Some Other Card)", AudioDirection::Input),
            dev("hp", "Наушники (Realtek(R) Audio)", AudioDirection::Output),
            dev(
                "vaio",
                "Voicemeeter Input (VB-Audio Voicemeeter VAIO)",
                AudioDirection::Output,
            ),
        ];
        let res = parse_voicemeeter_xml(REAL_BANANA, &devices).expect("parse ok");
        assert_valid_snapshot(&res);
        assert_eq!(res.app, "Voicemeeter Banana");

        let mic = &res.channels[0];
        assert_eq!(mic.name, "Müller's Mic");
        assert_eq!(mic.kind, ChannelKind::Mic);
        assert_eq!(mic.source.device_id(), Some("mic"));
        assert_eq!((mic.monitor_gain_db, mic.stream_gain_db), (-6.5, -6.5));
        assert_eq!((mic.route_to_monitor, mic.route_to_stream), (false, true));
        assert_eq!(mic.intellipan.pan_x, 0.5);
        let comp = &mic.dsp_chain.compressor;
        assert_eq!(
            (
                comp.enabled,
                comp.ratio,
                comp.threshold_db,
                comp.makeup_gain_db
            ),
            (true, 3.0, -20.0, 2.0)
        );
        assert_eq!(mic.dsp_chain.noise_gate.threshold_db, -45.0);

        let desktop = &res.channels[1];
        assert_eq!(desktop.name, "デスクトップ");
        assert_eq!(desktop.source.device_id(), Some("vaio"));
        assert!(desktop.monitor_muted && desktop.route_to_monitor);
        assert!(desktop.dsp_chain.eq.enabled);
        assert!(!desktop.dsp_chain.compressor.enabled, "unused defaults");

        // Bus equalizer lines come after the bus itself and must not replace its level.
        assert_eq!(res.master.monitor.gain_db, -3.0);
        assert_eq!(res.master.monitor.output_device_id.as_deref(), Some("hp"));
        assert_eq!(res.master.monitor_label.as_deref(), Some("A1 Наушники"));
        // "-" means no device; a hyphen in some other device's name is no match.
        assert_eq!(res.unmatched_devices, ["ASIO device"]);
        for part in ["Equalizer on A1", "VBAN", "VAIO Aux"] {
            assert!(
                res.not_carried.iter().any(|n| n.contains(part)),
                "{part}: {:?}",
                res.not_carried
            );
        }
    }

    #[test]
    fn reads_names_the_way_voicemeeter_writes_them() {
        // Taken from Voicemeeter 1.1.3.4, which doesn't escape what people type.
        let xml = "<VBAudioVoicemeeterSettings>
<VoiceMeeterParameters>
	<LabelStrip1>Capture <TV></LabelStrip1>
	<LabelStrip2>Guitar & Amp</LabelStrip2>
	<LabelVirtualStrip1>Chat <3 > game</LabelVirtualStrip1>
	<Strip index='1' mute='0' vaio='0' busa='1' busb='1' dblevel='-3.50' />
	<Strip index='2' mute='0' vaio='0' busa='1' busb='1' dblevel='0.00' />
	<Strip index='3' mute='0' vaio='0' busa='1' busb='1' dblevel='0.00' />
	<Bus index='1' mute='0' dblevel='0.00' />
	<Bus index='2' mute='0' dblevel='0.00' />
	<LabelBus1></LabelBus1>
</VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>";
        let res = parse_voicemeeter_xml(xml, &[]).expect("parse ok");
        assert_valid_snapshot(&res);
        let names: Vec<&str> = res.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Capture <TV>", "Guitar & Amp", "Chat <3 > game"]);
        assert_eq!(res.channels[0].monitor_gain_db, -3.5);
    }

    #[test]
    fn reads_the_two_strip_edition_and_its_missing_quote() {
        let xml = "<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration>
    <OptionDev srasio='0 msA1='0' msA2='0'/>
    <OutputDev index='2' type='3' name=\"Speakers (Desk)\"/>
  </VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
    <Strip index='1' mute='0' busa='1' busb='1' dblevel='2.00' />
    <Strip index='2' mute='0' busa='1' busb='0' dblevel='0.00' />
    <Strip index='3' mute='0' busa='1' busb='1' dblevel='-9.00' />
    <Bus index='1' mute='0' dblevel='0.00' />
    <Bus index='2' mute='1' dblevel='-4.00' />
  </VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>"
            .replace("\\\"", "\"");
        let res = parse_voicemeeter_xml(&xml, &[]).expect("parse ok");
        assert_valid_snapshot(&res);
        assert_eq!(res.app, "Voicemeeter");
        assert_eq!(res.channels.len(), 3);
        assert_eq!(res.channels[2].kind, ChannelKind::System);
        assert_eq!(res.channels[2].stream_gain_db, -9.0);
        // Bus 2 is B in this edition, not A2.
        assert!(res.master.stream.muted);
        assert_eq!(res.master.stream.gain_db, -4.0);
    }

    fn wire_xml(a1_device: &str, mic_routes: &str) -> String {
        format!(
            "<VBAudioVoicemeeterSettings>
  <VoiceMeeterDeviceConfiguration><OutputDev index='1' name='{a1_device}' /></VoiceMeeterDeviceConfiguration>
  <VoiceMeeterParameters>
    <Strip index='1' name='Mic' busa2='0' busa3='0' {mic_routes} />
    <Bus index='1' />
  </VoiceMeeterParameters>
</VBAudioVoicemeeterSettings>"
        )
    }

    #[test]
    fn auto_wires_routed_mic_bus_to_vb_cable_with_echo_guard() {
        let devices = vec![
            dev(
                "out-hp",
                "Headphones (Realtek Audio)",
                AudioDirection::Output,
            ),
            dev(
                "out-cable",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
            ),
        ];
        let hp = "WDM: Headphones (Realtek Audio)";

        let b1 = parse_voicemeeter_xml(&wire_xml(hp, "busa1='1' busb1='1' busb2='1'"), &devices)
            .expect("b1");
        assert_eq!(
            b1.master.bus(BananaBus::B1).output_device_id.as_deref(),
            Some("out-cable")
        );
        assert!(b1.master.bus(BananaBus::B2).output_device_id.is_none());
        assert_eq!(b1.matched_devices, 2);
        assert_eq!(
            b1.auto_wired_mic_output.as_deref(),
            Some("CABLE Output (VB-Audio Virtual Cable)")
        );
        assert_valid_snapshot(&b1);

        let b2 = parse_voicemeeter_xml(&wire_xml(hp, "busa1='1' busb1='0' busb2='1'"), &devices)
            .expect("b2");
        let b2_mix = b2
            .custom_mixes
            .iter()
            .find(|m| m.name == "B2")
            .expect("B2 custom mix created");
        assert_eq!(b2_mix.output_device_id.as_deref(), Some("out-cable"));
        assert!(b2.master.bus(BananaBus::B2).output_device_id.is_none());
        assert!(b2.auto_wired_mic_output.is_some());

        // A1 already plays into the cable: wiring B1 there too would echo into Discord.
        let echo = parse_voicemeeter_xml(
            &wire_xml(
                "WDM: CABLE Input (VB-Audio Virtual Cable)",
                "busa1='1' busb1='1'",
            ),
            &devices,
        )
        .expect("echo");
        assert!(echo.auto_wired_mic_output.is_none());
        assert!(echo.master.bus(BananaBus::B1).output_device_id.is_none());

        let unrouted =
            parse_voicemeeter_xml(&wire_xml(hp, "busa1='1' busb1='0' busb2='0'"), &devices)
                .expect("unrouted");
        assert!(unrouted.auto_wired_mic_output.is_none());
        assert!(unrouted
            .master
            .bus(BananaBus::B1)
            .output_device_id
            .is_none());
        assert!(unrouted
            .master
            .bus(BananaBus::B2)
            .output_device_id
            .is_none());
        assert!(!unrouted.channels[0].bus_routes.b1);
    }

    #[test]
    fn virtual_strips_find_their_device_among_all_of_the_drivers() {
        // Names and order as Windows lists them with Voicemeeter Potato 3.1.3.4 installed.
        let devices: Vec<AudioDeviceInfo> = [
            "Voicemeeter In 3 (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter In 1 (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter AUX Input (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter Input (VB-Audio Voicemeeter VAIO)",
            "Voicemeeter VAIO3 Input (VB-Audio Voicemeeter VAIO)",
        ]
        .map(|name| AudioDeviceInfo {
            id: name.into(),
            name: name.into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        })
        .into();
        let found = [1, 2, 3].map(|slot| {
            let dev = match_voicemeeter_vaio_output(slot, &devices, &HashSet::new());
            dev.map(|d| d.name.split(" (").next().unwrap_or_default())
        });
        assert_eq!(
            found,
            [
                Some("Voicemeeter Input"),
                Some("Voicemeeter AUX Input"),
                Some("Voicemeeter VAIO3 Input")
            ]
        );
    }

    #[test]
    fn potato_xml_binds_vaio_endpoints_canonical_order_dedupes_and_falls_back() {
        let potato_xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <InputDev index='1' name="WDM: Microphone (Focusrite USB Audio)" />
            <InputDev index='2' name="WDM: Microphone (Focusrite USB Audio)" />
            <OutputDev index='1' name="WDM: Headphones (Realtek(R) Audio)" />
            <OutputDev index='2' name="WDM: Speakers (Edifier)" />
            <OutputDev index='3' name="WDM: Monitor Audio" />
            <OutputDev index='4' name="WDM: DAC Aux" />
            <OutputDev index='5' name="WDM: Studio Monitors" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='1' name="Mic 1" busa1='0' busb1='1' />
            <Strip index='2' name="Duplicate Mic" busa1='0' busb1='1' />
            <Strip index='3' name="HW Input 3" />
            <Strip index='4' name="HW Input 4" />
            <Strip index='5' name="HW Input 5" />
            <Strip index='6' name="VAIO" busa1='1' busb1='1' />
            <Strip index='7' name="VAIO Aux" busa1='1' busb2='1' />
            <Strip index='8' name="VAIO 3" busa1='1' busb3='1' />
            <Bus index='1' />
            <Bus index='2' />
            <Bus index='3' />
            <Bus index='4' />
            <Bus index='5' />
            <Bus index='6' />
            <Bus index='7' />
            <Bus index='8' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;

        let mut hp = dev(
            "out-hp",
            "Headphones (Realtek(R) Audio)",
            AudioDirection::Output,
        );
        hp.is_default = true;
        let devices = vec![
            dev(
                "in-focusrite",
                "Microphone (Focusrite USB Audio)",
                AudioDirection::Input,
            ),
            hp.clone(),
            dev("out-spk", "Speakers (Edifier)", AudioDirection::Output),
            dev("out-mon", "Monitor Audio", AudioDirection::Output),
            dev("out-dac", "DAC Aux", AudioDirection::Output),
            dev("out-studio", "Studio Monitors", AudioDirection::Output),
            dev(
                "vm-vaio",
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
            ),
            dev(
                "vm-aux",
                "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
                AudioDirection::Output,
            ),
            dev(
                "vm-vaio3",
                "VoiceMeeter VAIO3 Input (VB-Audio VoiceMeeter VAIO3)",
                AudioDirection::Output,
            ),
            dev(
                "vb-cable",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
            ),
        ];

        let res = parse_voicemeeter_xml(potato_xml, &devices).expect("potato parse");
        assert_valid_snapshot(&res);
        assert!(res.master.voicemeeter_mode);
        assert!(!res.master.dual_output_mirror_audition);
        assert_eq!(res.master.monitor_label.as_deref(), Some("A1"));
        assert_eq!(res.master.stream_label.as_deref(), Some("B1"));

        // Canonical mix order: A1, A2, A3, A4, A5, B1, B2, B3.
        let by_name = |name: &str| res.custom_mixes.iter().find(|m| m.name == name).unwrap().id;
        assert_eq!(
            res.mix_order,
            vec![
                MixColumnId::Monitor,
                MixColumnId::Custom { id: by_name("A2") },
                MixColumnId::Custom { id: by_name("A3") },
                MixColumnId::Custom { id: by_name("A4") },
                MixColumnId::Custom { id: by_name("A5") },
                MixColumnId::Stream,
                MixColumnId::Custom { id: by_name("B2") },
                MixColumnId::Custom { id: by_name("B3") },
            ]
        );

        // Strip 2 repeats Strip 1's hardware input and is deduplicated to None.
        assert_eq!(
            res.channels[0].source,
            AudioSource::InputDevice {
                device_id: "in-focusrite".into()
            }
        );
        assert_eq!(res.channels[1].source, AudioSource::None);

        // VAIO / VAIO Aux / VAIO 3 bind to distinct Voicemeeter output endpoints.
        assert_eq!(
            res.channels[5].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-vaio".into()
            }
        );
        assert_eq!(
            res.channels[6].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-aux".into()
            }
        );
        assert_eq!(
            res.channels[7].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-vaio3".into()
            }
        );
        // Mic B1 wires to VB-Cable without colliding with A1 or VAIO loopbacks.
        assert_eq!(
            res.master.stream.output_device_id.as_deref(),
            Some("vb-cable")
        );

        // If A1 already outputs to VoiceMeeter Input, Strip 6 must NOT loopback-capture A1.
        let collision_xml = r#"<VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <OutputDev index='1' name="WDM: VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='6' name="VAIO" busa1='1' busb1='1' />
            <Strip index='7' name="VAIO Aux" busa1='1' busb1='1' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;
        let collided = parse_voicemeeter_xml(collision_xml, &devices).expect("collision safe");
        assert_ne!(
            collided.channels[0].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-vaio".into()
            }
        );

        // Without Voicemeeter devices installed, VAIO falls back to DefaultSystemLoopback
        // with A1 off (echo-safe when A1 is Windows default), and VAIO Aux / VAIO 3 stay None.
        let no_vm_xml = r#"<VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <OutputDev index='1' name="WDM: Headphones (Realtek(R) Audio)" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='6' name="VAIO" busa1='1' busb1='1' />
            <Strip index='7' name="VAIO Aux" busa1='1' busb1='1' />
            <Strip index='8' name="VAIO 3" busa1='1' busb1='1' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;
        let fallback = parse_voicemeeter_xml(no_vm_xml, &[hp]).expect("fallback parse");
        assert_eq!(
            fallback.channels[0].source,
            AudioSource::DefaultSystemLoopback
        );
        assert!(!fallback.channels[0].route_to_monitor);
        assert!(fallback.channels[0].route_to_stream);
        assert_eq!(fallback.channels[1].source, AudioSource::None);
        assert_eq!(fallback.channels[2].source, AudioSource::None);
    }
}
