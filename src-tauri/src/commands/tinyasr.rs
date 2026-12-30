//! On-device TinyAsr support snapshot and explicit Language Pack management.
//! Nothing here downloads automatically; only `prepare_tinyasr_pack` does.

use super::app::app_is_ui_test;
use super::profiles::ensure_profile_mutation_allowed;
use super::settings::emit_settings_snapshot;
use super::AppState;
use crate::core::models::SourceLanguage;
use crate::core::services::network_proxy::ProxyConfig;
use mimi_runtime::clients::transport::provider_network::ProviderNetwork;
use std::path::PathBuf;
use tauri::{AppHandle, State};

/// Desktop Language Packs live under the app data directory's `models/tinyasr/`.
pub(crate) fn storage_root(app_data_dir: PathBuf) -> PathBuf {
    app_data_dir.join("models").join("tinyasr")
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
    let result = Ok(crate::tinyasr::snapshot());
    if !app_is_ui_test() {
        emit_settings_snapshot(&app, &state.settings)?;
    }
    result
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
    result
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
    result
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
    result
}

#[cfg(test)]
mod tests;
