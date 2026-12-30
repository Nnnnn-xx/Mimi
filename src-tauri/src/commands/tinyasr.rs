//! On-device TinyAsr support snapshot. Pack management commands arrive with
//! the download slice; this read-only command never fetches anything.

use super::app::app_is_ui_test;
use super::settings::emit_settings_snapshot;
use super::AppState;
use tauri::{AppHandle, State};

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

#[cfg(test)]
mod tests;
