//! TinyAsr command capability regressions.

use super::super::tests::command_registered;
use super::{
    copy_missing_pack_directories, ensure_directory_writable, pack_network,
    resolve_startup_storage_root, storage_root, validate_directory_transition,
};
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
        "pick_tinyasr_model_directory",
        "set_tinyasr_model_directory",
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
fn tinyasr_startup_storage_root_uses_only_writable_absolute_custom_directories() {
    let temp = tempfile::tempdir().unwrap();
    let default_root = temp.path().join("default");
    let custom_root = temp.path().join("custom-models");
    assert_eq!(
        resolve_startup_storage_root(default_root.clone(), Some("relative/models")),
        default_root
    );
    assert_eq!(
        resolve_startup_storage_root(default_root.clone(), Some("   ")),
        default_root
    );
    assert_eq!(
        resolve_startup_storage_root(
            default_root.clone(),
            Some(custom_root.to_string_lossy().as_ref())
        ),
        custom_root
    );
    assert!(custom_root.is_dir());
}

#[test]
fn tinyasr_model_directory_migration_copies_packs_and_skips_staging_and_existing_targets() {
    let temp = tempfile::tempdir().unwrap();
    let old_root = temp.path().join("old");
    let new_root = temp.path().join("new");
    std::fs::create_dir_all(old_root.join("zh")).unwrap();
    std::fs::write(old_root.join("zh").join("zh.tzf"), b"old-zh").unwrap();
    std::fs::create_dir_all(old_root.join("staging").join("zh")).unwrap();
    std::fs::write(
        old_root.join("staging").join("zh").join("partial"),
        b"partial",
    )
    .unwrap();
    std::fs::create_dir_all(old_root.join("en-es-it-pt")).unwrap();
    std::fs::write(old_root.join("en-es-it-pt").join("en.tzf"), b"old-en").unwrap();
    std::fs::create_dir_all(old_root.join("unrelated-models")).unwrap();
    std::fs::write(
        old_root.join("unrelated-models").join("weights.bin"),
        b"keep",
    )
    .unwrap();
    std::fs::create_dir_all(new_root.join("en-es-it-pt")).unwrap();
    std::fs::write(new_root.join("en-es-it-pt").join("en.tzf"), b"new-en").unwrap();

    let copied = copy_missing_pack_directories(&old_root, &new_root).unwrap();

    assert_eq!(copied, vec![old_root.join("zh")]);
    assert_eq!(
        std::fs::read(new_root.join("zh").join("zh.tzf")).unwrap(),
        b"old-zh"
    );
    assert_eq!(
        std::fs::read(new_root.join("en-es-it-pt").join("en.tzf")).unwrap(),
        b"new-en"
    );
    assert!(!new_root.join("staging").exists());
    assert!(!new_root.join("unrelated-models").exists());
    assert!(old_root
        .join("unrelated-models")
        .join("weights.bin")
        .exists());
}

#[test]
fn tinyasr_model_directory_transition_blocks_ancestors_but_allows_resetting_default() {
    let default_root = PathBuf::from("/app/models/tinyasr");
    let ancestor = PathBuf::from("/app");
    let custom_child = PathBuf::from("/app/models/tinyasr/custom");
    assert_eq!(
        validate_directory_transition(&default_root, &default_root, &ancestor, true, false),
        Err("tinyasr_model_directory_invalid".into())
    );
    // An older custom ancestor can still return to the default folder
    // without deleting/moving data.
    assert_eq!(
        validate_directory_transition(&default_root, &ancestor, &default_root, false, false),
        Ok(())
    );
    assert_eq!(
        validate_directory_transition(&default_root, &default_root, &custom_child, false, false),
        Ok(())
    );
    assert_eq!(
        validate_directory_transition(&default_root, &default_root, &custom_child, true, true),
        Err("tinyasr_model_directory_invalid".into())
    );
}

#[test]
fn tinyasr_model_directory_migration_rejects_a_target_nested_under_the_source() {
    let temp = tempfile::tempdir().unwrap();
    let old_root = temp.path().join("models");
    let nested = old_root.join("child");
    std::fs::create_dir_all(old_root.join("zh")).unwrap();
    std::fs::write(old_root.join("zh").join("zh.tzf"), b"zh").unwrap();
    assert_eq!(
        copy_missing_pack_directories(&old_root, &nested).unwrap_err(),
        "tinyasr_model_directory_invalid"
    );
    assert!(!nested.exists());
}

#[test]
fn tinyasr_model_directory_probe_rejects_a_file_path() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("not-a-directory");
    std::fs::write(&file, b"file").unwrap();
    assert_eq!(
        ensure_directory_writable(&file).unwrap_err(),
        "tinyasr_model_directory_unwritable"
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
    assert_eq!(support.languages.len(), 85);
    assert!(support.languages.iter().any(|language| {
        language.source_language == crate::core::models::SourceLanguage::Automatic
            && language.pack_id == "tinylid"
            && language.model_language == "auto"
    }));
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
