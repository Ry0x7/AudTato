//! A mixer setup read from another app (Voicemeeter, Wave Link 3), ready to review and apply.

use std::collections::HashSet;

use crate::audio::app_routing::detect_virtual_sink_summary;
use crate::domain::models::{
    AudioDeviceInfo, ChannelId, ChannelKind, ChannelState, CustomMixState, MasterBusState,
    MixColumnId, MixKind,
};
use crate::domain::vst_chain_import::ImportedPluginSpec;

/// Parsed channels, mixes and effects plus everything that could not carry over, in plain words.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupImport {
    /// `"Voicemeeter Banana"`, `"Wave Link 3"`...
    pub app: &'static str,
    pub channels: Vec<ChannelState>,
    pub master: MasterBusState,
    pub custom_mixes: Vec<CustomMixState>,
    pub mix_order: Vec<MixColumnId>,
    pub strips_imported: usize,
    pub buses_imported: usize,
    pub matched_devices: usize,
    pub unmatched_devices: Vec<String>,
    /// Deduplicated Mic DSP stages carried over (`"Noise removal"`, `"EQ"`, `"Compressor"`...).
    pub mic_dsp_imported: Vec<String>,
    /// Device to pick as the microphone in Discord / OBS after the move.
    pub auto_wired_mic_output: Option<String>,
    /// Plugin effects to look up among the installed ones when the setup is applied.
    pub effects: Vec<(ChannelId, Vec<ImportedPluginSpec>)>,
    /// Settings of the old app that have no home in AudTato.
    pub not_carried: Vec<String>,
}

/// Result of applying a [`SetupImport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupImportSummary {
    pub profile_name: String,
    /// Profile holding the mixer as it was before the import.
    pub backup_name: String,
    /// Profile holding what was saved for the layout the import moved into.
    pub replaced_backup: Option<String>,
    /// Effects that aren't installed as plugins AudTato can load.
    pub missing_effects: Vec<String>,
}

/// My Mix and hardware mixes first, then Stream and virtual mixes.
pub(crate) fn hardware_first_mix_order(custom_mixes: &[CustomMixState]) -> Vec<MixColumnId> {
    let of_kind = |kind: MixKind| {
        custom_mixes
            .iter()
            .filter(move |m| m.kind == kind)
            .map(|m| MixColumnId::Custom { id: m.id })
    };
    std::iter::once(MixColumnId::Monitor)
        .chain(of_kind(MixKind::Hardware))
        .chain(std::iter::once(MixColumnId::Stream))
        .chain(of_kind(MixKind::Virtual))
        .collect()
}

/// Plays the mix that carries the mic into a two-way virtual cable for Discord / OBS, unless
/// `taken` already uses that device. Returns the device to pick there. Unrouted mics stay untouched.
pub(crate) fn wire_mic_mix_to_cable(
    channels: &[ChannelState],
    master: &mut MasterBusState,
    custom_mixes: &mut [CustomMixState],
    devices: &[AudioDeviceInfo],
    taken: &HashSet<String>,
) -> Option<String> {
    // Voicemeeter's own devices only pass sound on while Voicemeeter runs, so they don't count.
    let cables: Vec<AudioDeviceInfo> = devices
        .iter()
        .filter(|d| !d.name.to_lowercase().contains("voicemeeter"))
        .cloned()
        .collect();
    let sinks = detect_virtual_sink_summary(&cables);
    let (sink, _) = sinks.recommended_discord_output.as_ref()?;
    let mic = channels.iter().find(|c| c.kind == ChannelKind::Mic)?;
    if taken.contains(&sink.id) {
        return None;
    }
    let output = if mic.route_to_stream {
        &mut master.stream.output_device_id
    } else {
        let mix = custom_mixes.iter_mut().find(|m| {
            m.kind == MixKind::Virtual && mic.is_routed_to_mix(MixColumnId::Custom { id: m.id })
        })?;
        &mut mix.output_device_id
    };
    if output.is_some() {
        return None;
    }
    *output = Some(sink.id.clone());
    Some(
        sinks
            .discord_capture_hint()
            .unwrap_or_else(|| sink.name.clone()),
    )
}
