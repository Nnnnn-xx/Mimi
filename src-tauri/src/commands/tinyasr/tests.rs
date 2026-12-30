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
fn tinyasr_pack_commands_are_settings_only() {
    let permissions = include_str!("../../../permissions/app.toml");
    for command in [
        "prepare_tinyasr_pack",
        "cancel_tinyasr_pack_download",
        "delete_tinyasr_pack",
    ] {
        let permitted: Vec<_> = permissions
            .split("[[permission]]")
            .filter(|entry| entry.contains(&format!("\"{command}\"")))
            .collect();
        assert_eq!(permitted.len(), 1, "{command}");
        assert!(
            permitted[0].contains("identifier = \"app-settings\""),
            "{command}"
        );
        assert!(command_registered(command), "{command}");
    }
}

#[test]
fn tinyasr_pack_storage_root_uses_app_data_models_directory() {
    let root = storage_root(PathBuf::from("app-data"));
    assert_eq!(
        root,
        PathBuf::from("app-data").join("models").join("tinyasr")
    );
}

#[test]
fn tinyasr_pack_network_uses_the_global_proxy_configuration() {
    assert!(pack_network(&ProxyConfig::default()).is_ok());
    assert!(pack_network(&ProxyConfig {
        mode: ProxyMode::Direct,
        url: None,
    })
    .is_ok());
    assert_eq!(
        pack_network(&ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some("not-a-proxy".into()),
        })
        .unwrap_err(),
        "tinyasr_network_proxy_invalid"
    );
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
