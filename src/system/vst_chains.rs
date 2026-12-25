//! Lazy, zero-polling discovery of existing Wave Link, Cantabile, and Light Host plugin chain
//! files on Windows, plus plain-English location guides for the Setup Wizard and Settings.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::domain::vst_chain_import::{parse_vst_chain, MAX_VST_CHAIN_BYTES};

const MAX_DETECTED_CHAINS: usize = 6;

/// One auto-detected foreign plugin chain file containing at least one parseable plugin entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedVstChain {
    pub host: &'static str,
    pub file_name: String,
    pub path: PathBuf,
}

/// Human-readable instructions showing where each supported host stores its plugin chain file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VstHostGuide {
    pub host: &'static str,
    pub extensions: &'static str,
    pub location: &'static str,
    pub how_to_get: &'static str,
}

pub const VST_HOST_GUIDES: [VstHostGuide; 3] = [
    VstHostGuide {
        host: "Wave Link 2 or older",
        extensions: ".json",
        location: r"%APPDATA%\Elgato\WaveLink\",
        how_to_get:
            "Pick MixerConfiguration.json. Wave Link 3 comes over whole, so use its own import instead.",
    },
    VstHostGuide {
        host: "Cantabile",
        extensions: ".cantabileRack, .cantabileSong",
        location: r"Documents\Cantabile\",
        how_to_get: "In Cantabile, use File -> Save Rack or Save Song.",
    },
    VstHostGuide {
        host: "Light Host",
        extensions: ".settings, .xml",
        location: r"%APPDATA%\Light Host\",
        how_to_get: "Save your plugin graph inside Light Host, then pick the saved file.",
    },
];

/// Scans standard Wave Link, Cantabile, and Light Host directories once (never call from a timer
/// or render loop) and keeps only files that parse with at least one plugin entry.
pub fn detect_vst_chain_paths() -> Vec<DetectedVstChain> {
    let env_path = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let userprofile = env_path("USERPROFILE");
    let appdata = env_path("APPDATA");
    let localappdata = env_path("LOCALAPPDATA");
    detect_vst_chain_paths_in(
        userprofile.as_deref(),
        appdata.as_deref(),
        localappdata.as_deref(),
    )
}

pub(crate) fn detect_vst_chain_paths_in(
    userprofile: Option<&Path>,
    appdata: Option<&Path>,
    localappdata: Option<&Path>,
) -> Vec<DetectedVstChain> {
    let mut found: Vec<(DetectedVstChain, bool, SystemTime, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut scan_dir = |dir: &Path, host: &'static str, exts: &[&str], prefer: &[&str]| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_VST_CHAIN_BYTES as u64 {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let lower = file_name.to_ascii_lowercase();
            if !exts.iter().any(|ext| lower.ends_with(ext)) {
                continue;
            }
            let dedup_key = path.to_string_lossy().to_ascii_lowercase();
            if seen.contains(&dedup_key) {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            if parse_vst_chain(&content, Some(file_name)).is_err() {
                continue;
            }
            seen.insert(dedup_key);
            let is_preferred = prefer.iter().any(|p| lower == *p);
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((
                DetectedVstChain {
                    host,
                    file_name: file_name.to_owned(),
                    path,
                },
                is_preferred,
                modified,
                lower,
            ));
        }
    };

    if let Some(roaming) = appdata {
        scan_dir(
            &roaming.join("Elgato").join("WaveLink"),
            "Elgato Wave Link",
            &[".json"],
            &["mixerconfiguration.json"],
        );
        scan_dir(
            &roaming.join("Light Host"),
            "Light Host",
            &[".settings", ".xml", ".filtergraph"],
            &[],
        );
    }
    if let Some(local) = localappdata {
        scan_dir(
            &local.join("Elgato").join("WaveLink"),
            "Elgato Wave Link",
            &[".json"],
            &["mixerconfiguration.json"],
        );
        let topten = local.join("Topten Software");
        scan_dir(
            &topten.join("Cantabile 4.0 (x64)"),
            "Cantabile",
            &[".cantabilerack", ".cantabilesong"],
            &[],
        );
        scan_dir(
            &topten.join("Cantabile 3.0 (x64)"),
            "Cantabile",
            &[".cantabilerack", ".cantabilesong"],
            &[],
        );
    }
    if let Some(home) = userprofile {
        let docs = home.join("Documents");
        scan_dir(
            &docs.join("Cantabile"),
            "Cantabile",
            &[".cantabilerack", ".cantabilesong"],
            &[],
        );
        scan_dir(
            &docs.join("Light Host"),
            "Light Host",
            &[".settings", ".xml", ".filtergraph"],
            &[],
        );
    }

    found.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    found
        .into_iter()
        .take(MAX_DETECTED_CHAINS)
        .map(|(item, _, _, _)| item)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_valid_host_chains_ignores_pluginless_and_oversized_and_caps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let appdata = tmp.path().join("appdata");
        let local = tmp.path().join("local");

        let wl_dir = appdata.join("Elgato").join("WaveLink");
        let cant_dir = home.join("Documents").join("Cantabile");
        let lh_dir = appdata.join("Light Host");
        fs::create_dir_all(&wl_dir).unwrap();
        fs::create_dir_all(&cant_dir).unwrap();
        fs::create_dir_all(&lh_dir).unwrap();

        let valid_wl = r#"{"inputs":[{"name":"Mic","effects":[{"name":"ReaEQ","pluginPath":"C:\\VST3\\ReaEQ.vst3"}]}]}"#;
        let valid_cant =
            r#"{"rackSlots":[{"plugin":{"name":"Pro-Q 3","fileName":"C:\\VST3\\ProQ3.vst3"}}]}"#;
        let valid_lh =
            r#"<KNOWNPLUGINS><PLUGIN name="RNNoise" file="C:\VST3\rnnoise.vst3"/></KNOWNPLUGINS>"#;

        // Valid preferred Wave Link config + plugin-less telemetry JSON (must be skipped).
        fs::write(wl_dir.join("MixerConfiguration.json"), valid_wl).unwrap();
        fs::write(wl_dir.join("telemetry.json"), r#"{"version": 1}"#).unwrap();

        // Oversized Cantabile file (must be skipped).
        let huge = " ".repeat(MAX_VST_CHAIN_BYTES + 16);
        fs::write(cant_dir.join("TooBig.cantabileRack"), huge).unwrap();
        fs::write(cant_dir.join("Vocal.cantabileRack"), valid_cant).unwrap();
        fs::write(lh_dir.join("Light Host.settings"), valid_lh).unwrap();

        let core = detect_vst_chain_paths_in(Some(&home), Some(&appdata), Some(&local));
        assert_eq!(core.len(), 3);
        assert_eq!(core[0].host, "Elgato Wave Link");
        assert_eq!(core[0].file_name, "MixerConfiguration.json");
        assert!(core
            .iter()
            .any(|d| d.host == "Cantabile" && d.file_name == "Vocal.cantabileRack"));
        assert!(core
            .iter()
            .any(|d| d.host == "Light Host" && d.file_name == "Light Host.settings"));
        assert!(!core.iter().any(|d| d.file_name == "telemetry.json"));
        assert!(!core.iter().any(|d| d.file_name == "TooBig.cantabileRack"));

        // Add extra valid racks to verify MAX_DETECTED_CHAINS cap keeps MixerConfiguration.json #1.
        for i in 0..5 {
            fs::write(cant_dir.join(format!("Extra{i}.cantabileSong")), valid_cant).unwrap();
        }
        let capped = detect_vst_chain_paths_in(Some(&home), Some(&appdata), Some(&local));
        assert_eq!(capped.len(), MAX_DETECTED_CHAINS);
        assert_eq!(capped[0].file_name, "MixerConfiguration.json");
        assert!(!capped.iter().any(|d| d.file_name == "telemetry.json"));
        assert!(!capped.iter().any(|d| d.file_name == "TooBig.cantabileRack"));
    }
}
