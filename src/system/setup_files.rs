//! Finds and reads the setups other mixers left on this PC: Voicemeeter `.xml` files and Wave
//! Link 3's `Settings.json`. Runs on demand, never from a timer or render loop.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::audio::app_discovery::{process_stem, snapshot_processes};
use crate::domain::models::AudioDeviceInfo;
use crate::domain::setup_import::SetupImport;
use crate::domain::voicemeeter_import::{parse_voicemeeter_xml, MAX_VOICEMEETER_XML_BYTES};
use crate::domain::wave_link_import::parse_wave_link_settings;
use crate::error::AudTatoError;

const MAX_DETECTED_XMLS: usize = 5;

/// The edition a file belongs to when Voicemeeter named it: what each edition loads at startup, and
/// the copies newer versions keep in Documents (`_LastSettings`, `_TodaySettings`).
fn voicemeeter_edition(file_name: &str) -> Option<&'static str> {
    let stem = file_name.to_ascii_lowercase();
    let stem = stem.strip_prefix("voicemeeter")?.strip_suffix(".xml")?;
    let edition = stem.strip_suffix("default").or_else(|| {
        stem.split_once('_')
            .filter(|s| s.1.ends_with("settings"))
            .map(|s| s.0)
    })?;
    match edition {
        "" | "standard" => Some("Voicemeeter"),
        "banana" => Some("Voicemeeter Banana"),
        "potato" => Some("Voicemeeter Potato"),
        _ => None,
    }
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `Documents` where Windows really keeps it, which OneDrive often moves.
fn documents_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
        };
        if let Ok(raw) = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
            if let Ok(path) = raw.to_string() {
                dirs.push(PathBuf::from(path));
            }
            CoTaskMemFree(Some(raw.0 as *const _));
        }
    }
    dirs.extend(env_dir("USERPROFILE").map(|home| home.join("Documents")));
    dirs.dedup();
    dirs
}

/// Voicemeeter `.xml` files in Documents, `Documents\Voicemeeter` and `%APPDATA%`: the settings
/// Voicemeeter itself loads first (one per edition), then newest first, capped at 5 files.
pub fn detect_voicemeeter_xml_paths() -> Vec<PathBuf> {
    detect_voicemeeter_xml_paths_in(&documents_dirs(), env_dir("APPDATA").as_deref())
}

/// Voicemeeter only writes its settings when it closes, so an edition that has been set up but
/// never closed is on the PC with nothing to read yet.
fn voicemeeter_is_installed() -> bool {
    ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(|key| env_dir(key))
        .any(|dir| dir.join(r"VB\Voicemeeter\voicemeeter.exe").is_file())
}

/// True while Voicemeeter, Banana or Potato is open (its MacroButtons helper doesn't count).
pub fn voicemeeter_is_running() -> bool {
    snapshot_processes().iter().any(|p| {
        let stem = process_stem(&p.exe_name);
        stem.strip_prefix("voicemeeter").is_some_and(|edition| {
            let edition = edition.trim_end_matches("x64").trim_end_matches('_');
            ["", "pro", "8"].contains(&edition)
        })
    })
}

/// Wave Link 3's settings (a Microsoft Store app, so its folder name carries a publisher id).
pub fn detect_wave_link_settings_path() -> Option<PathBuf> {
    detect_wave_link_settings_path_in(&env_dir("LOCALAPPDATA")?)
}

fn detect_wave_link_settings_path_in(localappdata: &Path) -> Option<PathBuf> {
    fs::read_dir(localappdata.join("Packages"))
        .ok()?
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("elgato.wavelink")
        })
        .map(|e| e.path().join("LocalState").join("Settings.json"))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// Every setup another mixer left on this PC, Wave Link 3 first.
pub fn detect_setup_files() -> Vec<PathBuf> {
    detect_wave_link_settings_path()
        .into_iter()
        .chain(detect_voicemeeter_xml_paths())
        .collect()
}

/// Voicemeeter is on this PC, but none of `found` is its setup.
pub fn voicemeeter_has_no_setup(found: &[PathBuf]) -> bool {
    voicemeeter_is_installed()
        && !found
            .iter()
            .any(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")))
}

/// True for a file Voicemeeter itself keeps up to date, not a backup or one the user saved.
pub fn is_live_voicemeeter_file(path: &Path) -> bool {
    let named_by_voicemeeter = path
        .file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| voicemeeter_edition(f).is_some());
    let documents = documents_dirs();
    named_by_voicemeeter
        && documents
            .iter()
            .map(|docs| docs.join("Voicemeeter"))
            .chain(documents.iter().cloned())
            .chain(env_dir("APPDATA"))
            .any(|dir| path.parent() == Some(&dir))
}

/// The newest copy of a live setup, which can have moved on since the files were listed.
pub fn newest_copy(path: PathBuf) -> PathBuf {
    if !is_live_voicemeeter_file(&path) {
        return path;
    }
    let label = setup_file_label(&path);
    let mut found = detect_voicemeeter_xml_paths().into_iter();
    found.find(|p| setup_file_label(p) == label).unwrap_or(path)
}

/// Name of a setup file as people know it.
pub fn setup_file_label(path: &Path) -> String {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    if file.to_ascii_lowercase().ends_with(".json") {
        return "Wave Link 3".into();
    }
    voicemeeter_edition(&file).map_or_else(|| file.to_string(), str::to_owned)
}

/// Profile name for an imported setup: the user's own file name, or empty for an app's default file.
pub fn setup_profile_name(path: &Path) -> String {
    let label = setup_file_label(path);
    match path.file_name().and_then(|f| f.to_str()) {
        Some(file) if file == label => path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        _ => String::new(),
    }
}

/// Reads a Voicemeeter or Wave Link 3 file. Errors are sentences meant for the user.
pub fn read_setup_file(path: &Path, devices: &[AudioDeviceInfo]) -> Result<SetupImport, String> {
    let too_big = "This file is far bigger than a mixer setup, so AudTato didn't open it.";
    let unreadable = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => "The file isn't there any more.".to_owned(),
        _ => format!("Windows didn't let AudTato read the file ({e})."),
    };
    let meta = fs::metadata(path).map_err(unreadable)?;
    if meta.len() > MAX_VOICEMEETER_XML_BYTES as u64 {
        return Err(too_big.into());
    }
    let bytes = fs::read(path).map_err(unreadable)?;
    // shortcut: Voicemeeter declares UTF-8; names in any other encoding are read as Latin-1.
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().iter().map(|b| char::from(*b)).collect());
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let parsed = if text.is_empty() {
        return Err("The file is empty.".into());
    } else if text.starts_with('{') {
        parse_wave_link_settings(text, devices)
    } else {
        parse_voicemeeter_xml(text, devices)
    };
    parsed.map_err(|err| match err {
        AudTatoError::Validation { message, .. } if message.starts_with("malformed") => {
            "The file is damaged or only half saved.".into()
        }
        AudTatoError::Validation { message, .. } => {
            let mut chars = message.chars();
            let first = chars.next().map(|c| c.to_uppercase().to_string());
            format!("{}{}.", first.unwrap_or_default(), chars.as_str())
        }
        other => other.to_string(),
    })
}

/// These folders also hold macro button maps, scenes and other apps' `.xml` files.
fn is_voicemeeter_xml(path: &Path) -> bool {
    let mut head = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(1024).read_to_end(&mut head))
        .is_ok()
        && String::from_utf8_lossy(&head)
            .to_ascii_lowercase()
            .contains("<vbaudiovoicemeetersettings")
}

pub(crate) fn detect_voicemeeter_xml_paths_in(
    documents: &[PathBuf],
    appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut found: Vec<(PathBuf, bool, SystemTime, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut scan_dir = |dir: &Path| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let lower = file_name.to_ascii_lowercase();
            if !lower.ends_with(".xml") {
                continue;
            }
            if !is_voicemeeter_xml(&path) {
                continue;
            }
            let dedup_key = path.to_string_lossy().to_ascii_lowercase();
            if !seen.insert(dedup_key) {
                continue;
            }
            let is_preferred = voicemeeter_edition(file_name).is_some();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((path, is_preferred, modified, lower));
        }
    };

    for docs in documents {
        scan_dir(&docs.join("Voicemeeter"));
        scan_dir(docs);
    }
    if let Some(roaming) = appdata {
        scan_dir(roaming);
    }

    found.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    // Each edition keeps its settings two or three times; the newest copy is enough.
    let mut editions = HashSet::new();
    found
        .into_iter()
        .filter(|(path, is_preferred, _, _)| {
            !is_preferred || editions.insert(setup_file_label(path))
        })
        .take(MAX_DETECTED_XMLS)
        .map(|(path, _, _, _)| path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_prioritizes_banana_default_filters_prefix_and_caps_at_five() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let docs = home.join("Documents");
        let vm_dir = docs.join("Voicemeeter");
        let appdata = tmp.path().join("appdata");
        fs::create_dir_all(&vm_dir).unwrap();
        fs::create_dir_all(&appdata).unwrap();

        // Non-Voicemeeter XML directly in Documents or AppData must be ignored.
        fs::write(docs.join("OtherApp.xml"), "<x/>").unwrap();
        fs::write(appdata.join("Random.xml"), "<x/>").unwrap();
        // Non-XML inside Documents\Voicemeeter must be ignored.
        fs::write(vm_dir.join("notes.txt"), "hello").unwrap();

        // Populate 6 valid XMLs across all three locations; BananaDefault must rank #1.
        for name in ["a.xml", "b.xml", "c.xml", "d.xml"] {
            fs::write(vm_dir.join(name), "<VBAudioVoicemeeterSettings/>").unwrap();
        }
        fs::write(
            docs.join("VoiceMeeterCustom.xml"),
            "<VBAudioVoicemeeterSettings/>",
        )
        .unwrap();
        let preferred = appdata.join("VoiceMeeterBananaDefault.xml");
        fs::write(&preferred, "<VBAudioVoicemeeterSettings/>").unwrap();

        let detected = detect_voicemeeter_xml_paths_in(std::slice::from_ref(&docs), Some(&appdata));
        assert_eq!(detected.len(), MAX_DETECTED_XMLS);
        assert_eq!(detected[0], preferred);
        assert!(detected.iter().all(|p| {
            let name = p.file_name().unwrap().to_str().unwrap();
            name != "OtherApp.xml" && name != "Random.xml" && name != "notes.txt"
        }));
    }

    #[test]
    fn prioritizes_potato_default_alongside_banana_default_ahead_of_other_xmls() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let docs = home.join("Documents");
        let vm_dir = docs.join("Voicemeeter");
        let appdata = tmp.path().join("appdata");
        fs::create_dir_all(&vm_dir).unwrap();
        fs::create_dir_all(&appdata).unwrap();

        for name in ["a.xml", "b.xml", "c.xml", "d.xml", "e.xml"] {
            fs::write(vm_dir.join(name), "<VBAudioVoicemeeterSettings/>").unwrap();
        }
        let potato = appdata.join("VoiceMeeterPotatoDefault.xml");
        fs::write(&potato, "<VBAudioVoicemeeterSettings/>").unwrap();

        let detected = detect_voicemeeter_xml_paths_in(std::slice::from_ref(&docs), Some(&appdata));
        assert_eq!(detected.len(), MAX_DETECTED_XMLS);
        assert_eq!(detected[0], potato);

        let banana = appdata.join("VoiceMeeterBananaDefault.xml");
        fs::write(&banana, "<VBAudioVoicemeeterSettings/>").unwrap();
        let detected_both =
            detect_voicemeeter_xml_paths_in(std::slice::from_ref(&docs), Some(&appdata));
        assert_eq!(detected_both.len(), MAX_DETECTED_XMLS);
        assert!(detected_both[..2].contains(&potato));
        assert!(detected_both[..2].contains(&banana));
    }

    #[test]
    fn lists_every_edition_once_with_its_newest_copy_and_skips_other_voicemeeter_files() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let docs = tmp.path().join("Documents");
        let vm_dir = docs.join("Voicemeeter");
        let appdata = tmp.path().join("appdata");
        fs::create_dir_all(&vm_dir).unwrap();
        fs::create_dir_all(&appdata).unwrap();
        fs::write(vm_dir.join("MacroButtonConfig.xml"), "<MacroButtonMap/>").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        for (default, last) in [
            ("VoiceMeeterDefault", "VoicemeeterStandard_LastSettings"),
            ("VoiceMeeterBananaDefault", "VoicemeeterBanana_LastSettings"),
            ("VoiceMeeterPotatoDefault", "VoicemeeterPotato_LastSettings"),
        ] {
            let stale = appdata.join(format!("{default}.xml"));
            fs::write(&stale, "<VBAudioVoicemeeterSettings/>").unwrap();
            let stale = fs::File::options().write(true).open(stale).unwrap();
            stale.set_modified(old).unwrap();
            let newer = vm_dir.join(format!("{last}.xml"));
            fs::write(newer, "<VBAudioVoicemeeterSettings/>").unwrap();
        }
        let today = vm_dir.join("VoicemeeterBanana_TodaySettings.xml");
        fs::write(&today, "<VBAudioVoicemeeterSettings/>").unwrap();
        let today = fs::File::options().write(true).open(today).unwrap();
        today.set_modified(old).unwrap();
        let own = docs.join("Late night.xml");
        fs::write(&own, "<VBAudioVoicemeeterSettings/>").unwrap();

        let found = detect_voicemeeter_xml_paths_in(std::slice::from_ref(&docs), Some(&appdata));
        let mut labels: Vec<String> = found.iter().map(|p| setup_file_label(p)).collect();
        labels.sort();
        assert_eq!(
            labels,
            [
                "Late night.xml",
                "Voicemeeter",
                "Voicemeeter Banana",
                "Voicemeeter Potato"
            ]
        );
        assert!(found[..3].iter().all(|p| p.starts_with(&vm_dir)));
        assert_eq!(found[3], own);
    }

    #[test]
    fn finds_wave_link_3_and_explains_files_it_cannot_read() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(detect_wave_link_settings_path_in(tmp.path()), None);
        let state = tmp
            .path()
            .join("Packages/Elgato.WaveLink_g54w8ztgkx496/LocalState");
        fs::create_dir_all(&state).unwrap();
        let settings = state.join("Settings.json");
        fs::write(&settings, "{\"General\":{}").unwrap();
        assert_eq!(
            detect_wave_link_settings_path_in(tmp.path()).as_ref(),
            Some(&settings)
        );
        assert_eq!(setup_file_label(&settings), "Wave Link 3");

        let err = |name: &str, bytes: &[u8]| {
            let path = tmp.path().join(name);
            fs::write(&path, bytes).unwrap();
            read_setup_file(&path, &[]).unwrap_err()
        };
        assert_eq!(
            read_setup_file(&settings, &[]).unwrap_err(),
            "The file is damaged or only half saved."
        );
        assert_eq!(err("empty.xml", b""), "The file is empty.");
        assert_eq!(
            err("cut.xml", b"<VBAudioVoicemeeterSettings><Strip index='1' "),
            "The file is damaged or only half saved."
        );
        assert_eq!(
            err("photo.xml", &[0xFF, 0xD8, 0xFF, 0x00, 0x10]),
            "This isn't a Voicemeeter settings file."
        );
        assert!(err("big.xml", &vec![b'<'; MAX_VOICEMEETER_XML_BYTES + 1]).contains("far bigger"));
        assert_eq!(
            read_setup_file(&tmp.path().join("nope.xml"), &[]).unwrap_err(),
            "The file isn't there any more."
        );
    }

    #[test]
    fn names_profiles_after_the_users_own_files_only() {
        for (file, label, profile) in [
            ("VoiceMeeterBananaDefault.xml", "Voicemeeter Banana", ""),
            (
                "VoicemeeterPotato_LastSettings.xml",
                "Voicemeeter Potato",
                "",
            ),
            ("VoiceMeeterDefault.xml", "Voicemeeter", ""),
            ("Mein Stream.xml", "Mein Stream.xml", "Mein Stream"),
            ("Settings.json", "Wave Link 3", ""),
        ] {
            let path = Path::new("x").join(file);
            assert_eq!(setup_file_label(&path), label);
            assert_eq!(setup_profile_name(&path), profile);
        }
    }
}
