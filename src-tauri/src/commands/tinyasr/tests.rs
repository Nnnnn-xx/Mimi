//! TinyAsr command capability regressions.

use super::super::tests::command_registered;
use super::{pack_network, storage_root};
use crate::core::services::network_proxy::{ProxyConfig, ProxyMode};
use std::path::PathBuf;

#[test]
fn tinyasr_support_is_settings_only() {
    let command = "get_tinyasr_support";
    let permissions = include_str!("../../../permissions/app.toml");
    let permitted: Vec<_> = permissions
        .split("[[permission]]")
        .filter(|entry| entry.contains(&format!("\"{command}\"")))
        .collect();
    assert_eq!(permitted.len(), 1);
    assert!(permitted[0].contains("identifier = \"app-settings\""));
    assert!(command_registered(command));
}

#[test]
fn tinyasr_support_snapshot_is_readable_without_downloads() {
    let support = crate::tinyasr::snapshot();
    assert!(support.available);
    assert_eq!(support.languages.len(), 84);
    assert!(support
        .languages
        .iter()
        .all(|language| language.status == crate::tinyasr::TinyAsrPackStatus::NotInstalled));
    assert!(support
        .languages
        .iter()
        .all(|language| !language.installed && !language.downloading));
    assert!(support
        .languages
        .iter()
        .any(
            |language| language.source_language == crate::core::models::SourceLanguage::English
                && language.pack_id == "en-es-it-pt"
                && language.model_language == "en"
                && language.pack_size_bytes == 32_201_841 + 1_936_861
        ));
}
