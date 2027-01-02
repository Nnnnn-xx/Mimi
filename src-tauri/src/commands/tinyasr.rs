//! On-device TinyAsr support snapshot and explicit Language Pack management.
//! Nothing here downloads automatically; only `prepare_tinyasr_pack` does.

use super::app::app_is_ui_test;
use super::profiles::ensure_profile_mutation_allowed;
use super::settings::emit_settings_snapshot;
use super::AppState;
use crate::core::models::SourceLanguage;
use crate::core::services::network_proxy::ProxyConfig;
use mimi_runtime::clients::transport::provider_network::ProviderNetwork;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// Desktop Language Packs live under the app data directory's `models/tinyasr/`.
pub(crate) fn storage_root(app_data_dir: PathBuf) -> PathBuf {
    app_data_dir.join("models").join("tinyasr")
}

fn app_data_base(app: &AppHandle) -> PathBuf {
    if app_is_ui_test() {
        std::env::var_os("MIMI_UI_TEST_PREFERENCES_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("mimi-ui-test-tinyasr"))
    } else {
        app.path().app_data_dir().unwrap_or_default()
    }
}

pub(crate) fn default_storage_root(app: &AppHandle) -> PathBuf {
    storage_root(app_data_base(app))
}

fn custom_storage_root(custom: Option<&str>) -> Option<PathBuf> {
    let trimmed = custom?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    path.is_absolute().then_some(path)
}

/// Startup picks a configured custom directory only when it can be created and written.
pub(crate) fn resolve_startup_storage_root(default_root: PathBuf, custom: Option<&str>) -> PathBuf {
    let Some(path) = custom_storage_root(custom) else {
        return default_root;
    };
    if path == default_root || ensure_directory_writable(&path).is_ok() {
        path
    } else {
        default_root
    }
}

fn ensure_directory_writable(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root)
        .map_err(|_| String::from("tinyasr_model_directory_unwritable"))?;
    let probe = root.join(format!(
        ".mimi-write-check-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::write(&probe, b"").map_err(|_| String::from("tinyasr_model_directory_unwritable"))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
    let entries =
        std::fs::read_dir(from).map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
    for entry in entries {
        let entry = entry.map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
        let target = to.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target)
                .map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
        }
    }
    Ok(())
}

/// Copy existing installed pack directories to the new root without overwriting
/// packs already present there. Staging leftovers are never migrated. Returns
/// the source directories that were copied so they can be removed after the
/// new root is activated.
fn is_known_pack_directory(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name == crate::tinyasr::LID_PACK_ID || crate::tinyasr::PACKS.iter().any(|pack| pack.id == name)
}

fn validate_directory_transition(
    default_root: &Path,
    current_root: &Path,
    target_root: &Path,
    custom: bool,
    migrate: bool,
) -> Result<(), String> {
    if custom && default_root.starts_with(target_root) {
        return Err(String::from("tinyasr_model_directory_invalid"));
    }
    if target_root != current_root && migrate && target_root.starts_with(current_root) {
        return Err(String::from("tinyasr_model_directory_invalid"));
    }
    Ok(())
}

fn copy_missing_pack_directories(from: &Path, to: &Path) -> Result<Vec<PathBuf>, String> {
    if from == to {
        return Ok(Vec::new());
    }
    if to.starts_with(from) {
        return Err(String::from("tinyasr_model_directory_invalid"));
    }
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(String::from("tinyasr_model_directory_copy_failed")),
    };
    let mut copied = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?;
        if !entry
            .file_type()
            .map_err(|_| String::from("tinyasr_model_directory_copy_failed"))?
            .is_dir()
        {
            continue;
        }
        if !is_known_pack_directory(&entry.file_name()) {
            continue;
        }
        let target = to.join(entry.file_name());
        if target.exists() {
            continue;
        }
        if let Err(error) = copy_dir_recursive(&entry.path(), &target) {
            let _ = std::fs::remove_dir_all(&target);
            return Err(error);
        }
        copied.push(entry.path());
    }
    Ok(copied)
}

fn support_with_model_directories(
    mut support: crate::tinyasr::TinyAsrSupport,
    app: &AppHandle,
) -> crate::tinyasr::TinyAsrSupport {
    let default_root = default_storage_root(app);
    let active_root = crate::tinyasr::packs_manager()
        .map(|manager| manager.storage_root().to_path_buf())
        .unwrap_or_else(|| default_root.clone());
    support.model_directory = Some(active_root.to_string_lossy().into_owned());
    support.default_model_directory = Some(default_root.to_string_lossy().into_owned());
    support
}

pub(crate) fn attach_pack_listener(app: &AppHandle) {
    if let Some(manager) = crate::tinyasr::packs_manager() {
        let event_app = app.clone();
        manager.set_listener(Some(move |event| {
            use tauri::Emitter;
            let _ = event_app.emit("tinyasr-pack", event);
        }));
    }
}

/// Pack downloads use the global network proxy preference.
fn pack_network(proxy: &ProxyConfig) -> Result<ProviderNetwork, String> {
    ProviderNetwork::resolve(proxy).map_err(|_| "tinyasr_network_proxy_invalid".to_string())
}

#[tauri::command]
pub async fn get_tinyasr_support(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::tinyasr::TinyAsrSupport, String> {
    let result = Ok(support_with_model_directories(
        crate::tinyasr::snapshot(),
        &app,
    ));
    if !app_is_ui_test() {
        emit_settings_snapshot(&app, &state.settings)?;
    }
    result
}

/// Pick a custom TinyAsr model directory with the native folder picker.
#[tauri::command]
pub async fn pick_tinyasr_model_directory(
    window: tauri::WebviewWindow,
    app: AppHandle,
) -> Result<Option<String>, String> {
    if window.label() != "settings" {
        return Err(String::from("tinyasr_model_directory_denied"));
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |path| {
        let _ = tx.send(path);
    });
    let Some(path) = rx
        .await
        .map_err(|_| String::from("tinyasr_model_directory_invalid"))?
    else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|_| String::from("tinyasr_model_directory_invalid"))?;
    let path = path
        .into_os_string()
        .into_string()
        .map_err(|_| String::from("tinyasr_model_directory_invalid"))?;
    Ok(Some(path))
}

/// Persist and activate a custom TinyAsr model directory. When `migrate` is
/// true, installed packs are moved to the new root before switching.
#[tauri::command]
pub async fn set_tinyasr_model_directory(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
    migrate: bool,
) -> Result<crate::tinyasr::TinyAsrSupport, String> {
    if window.label() != "settings" {
        return Err(String::from("tinyasr_model_directory_denied"));
    }
    let _lifecycle = state.session.settings_mutation_guard(true).await?;
    ensure_profile_mutation_allowed(state.session.has_active_session())?;
    let default_root = default_storage_root(&app);
    let requested = match path.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => {
            let path = PathBuf::from(raw);
            if !path.is_absolute() {
                return Err(String::from("tinyasr_model_directory_invalid"));
            }
            Some(path)
        }
    };
    let normalized = requested
        .as_ref()
        .filter(|path| *path != &default_root)
        .cloned();
    let target_root = normalized.clone().unwrap_or_else(|| default_root.clone());
    let current_root = crate::tinyasr::packs_manager()
        .map(|manager| manager.storage_root().to_path_buf())
        .unwrap_or_else(|| default_root.clone());
    validate_directory_transition(
        &default_root,
        &current_root,
        &target_root,
        normalized.is_some(),
        migrate,
    )?;
    let next_preference = normalized
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    if target_root != current_root {
        if crate::tinyasr::packs_manager().is_some_and(|manager| manager.has_active_download()) {
            return Err(String::from("tinyasr_pack_download_busy"));
        }
        let writable_root = target_root.clone();
        tokio::task::spawn_blocking(move || ensure_directory_writable(&writable_root))
            .await
            .map_err(|_| String::from("tinyasr_model_directory_unwritable"))??;
        let migrated = if migrate {
            let old_root = current_root.clone();
            let new_root = target_root.clone();
            tokio::task::spawn_blocking(move || copy_missing_pack_directories(&old_root, &new_root))
                .await
                .map_err(|_| String::from("tinyasr_model_directory_copy_failed"))??
        } else {
            Vec::new()
        };
        let previous_preference = state.settings.preferences().tiny_asr_model_dir;
        state
            .settings
            .save_preferences(|prefs| prefs.tiny_asr_model_dir = next_preference.clone())?;
        if let Err(error) = crate::tinyasr::reconfigure_packs(target_root) {
            let _ = state
                .settings
                .save_preferences(|prefs| prefs.tiny_asr_model_dir = previous_preference);
            return Err(error);
        }
        if !migrated.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                for source in migrated {
                    let _ = std::fs::remove_dir_all(source);
                }
            })
            .await;
        }
        attach_pack_listener(&app);
    } else if state.settings.preferences().tiny_asr_model_dir != next_preference {
        state
            .settings
            .save_preferences(|prefs| prefs.tiny_asr_model_dir = next_preference)?;
    }
    if !app_is_ui_test() {
        emit_settings_snapshot(&app, &state.settings)?;
    }
    Ok(support_with_model_directories(
        crate::tinyasr::snapshot(),
        &app,
    ))
}

/// Explicit user action: download and install the Language Pack for a Source Language.
#[tauri::command]
pub async fn prepare_tinyasr_pack(
    app: AppHandle,
    state: State<'_, AppState>,
    source_language: SourceLanguage,
) -> Result<crate::tinyasr::TinyAsrSupport, String> {
    if app_is_ui_test() {
        return Err("tinyasr_ui_test_unavailable".into());
    }
    let _lifecycle = state.session.settings_mutation_guard(true).await?;
    ensure_profile_mutation_allowed(state.session.has_active_session())?;
    let proxy = state.settings.preferences().network_proxy;
    let network = pack_network(&proxy)?;
    let result = crate::tinyasr::prepare_source(source_language, network).await;
    emit_settings_snapshot(&app, &state.settings)?;
    result.map(|support| support_with_model_directories(support, &app))
}

/// Stop the in-flight download and remove temporary files.
#[tauri::command]
pub async fn cancel_tinyasr_pack_download(
    app: AppHandle,
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<crate::tinyasr::TinyAsrSupport, String> {
    if app_is_ui_test() {
        return Err("tinyasr_ui_test_unavailable".into());
    }
    let result = crate::tinyasr::cancel_pack_download(&pack_id).await;
    emit_settings_snapshot(&app, &state.settings)?;
    result.map(|support| support_with_model_directories(support, &app))
}

/// Remove an installed Language Pack to reclaim disk space.
#[tauri::command]
pub async fn delete_tinyasr_pack(
    app: AppHandle,
    state: State<'_, AppState>,
    pack_id: String,
) -> Result<crate::tinyasr::TinyAsrSupport, String> {
    if app_is_ui_test() {
        return Err("tinyasr_ui_test_unavailable".into());
    }
    let _lifecycle = state.session.settings_mutation_guard(true).await?;
    ensure_profile_mutation_allowed(state.session.has_active_session())?;
    let result = crate::tinyasr::delete_pack(&pack_id);
    emit_settings_snapshot(&app, &state.settings)?;
    result.map(|support| support_with_model_directories(support, &app))
}

#[cfg(test)]
mod tests;
