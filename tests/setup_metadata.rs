//! Regression tests for the exe/installer publisher metadata.
//!
//! Std-only config checks: the Inno setup script must name publisher
//! "Chryypt" with copyright and URLs, its default version must match the
//! Cargo.toml package version, and the app `build.rs` must keep embedding
//! the full version resource (CompanyName, copyright, quad version).

use std::path::PathBuf;

fn repo_root() -> PathBuf {
    // Set by Cargo at compile time. The fallback (current dir) lets the same
    // file run standalone via `rustc --test` from the repo root.
    option_env!("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn quoted_after<'a>(text: &'a str, marker: &str) -> &'a str {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("marker not found: {marker}"))
        + marker.len();
    let end = text[start..].find('"').expect("closing quote not found") + start;
    &text[start..end]
}

#[test]
fn setup_script_names_chryypt_publisher_with_copyright() {
    let iss = read("installer/AudTatoSetup.iss");
    for required in [
        "AppPublisher=Chryypt",
        "AppCopyright=Copyright (c) 2026 Chryypt",
        "AppPublisherURL=https://audtato.ry0x7.dev/",
        "AppSupportURL=https://audtato.ry0x7.dev/",
        "VersionInfoVersion={#MyAppVersion}.0",
        "VersionInfoProductVersion={#MyAppVersion}.0",
        "VersionInfoCompany=Chryypt",
        "VersionInfoCopyright=Copyright (c) 2026 Chryypt",
        "VersionInfoDescription={#MyAppName} Setup",
        "VersionInfoProductName={#MyAppName}",
    ] {
        assert!(
            iss.contains(required),
            "AudTatoSetup.iss missing: {required}"
        );
    }
}

#[test]
fn setup_default_version_matches_cargo_version() {
    let iss = read("installer/AudTatoSetup.iss");
    let iss_version = quoted_after(&iss, "#define MyAppVersion \"");
    let cargo = read("Cargo.toml");
    let cargo_version = quoted_after(&cargo, "version = \"");
    assert_eq!(
        iss_version, cargo_version,
        "setup default version must match Cargo.toml"
    );
}

#[test]
fn app_build_script_embeds_full_version_resource() {
    let build_rs = read("build.rs");
    for required in [
        "VALUE \"CompanyName\", \"Chryypt",
        "VALUE \"ProductName\", \"AudTato",
        "VALUE \"FileDescription\", \"AudTato\\0",
        "VALUE \"LegalCopyright\", \"Copyright (c) 2026 Chryypt",
        "VALUE \"OriginalFilename\", \"audtato.exe",
        "VALUE \"InternalName\", \"audtato",
        "FILEVERSION {ver_commas}",
    ] {
        assert!(build_rs.contains(required), "build.rs missing: {required}");
    }
}
