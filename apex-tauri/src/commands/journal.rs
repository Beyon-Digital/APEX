//! Read-only view of the shadow audit journal.

use crate::shadow::JournalStatusDto;
use crate::state::AppState;
use tauri::State;

/// Whether the audit journal is open and verified, how far it has got, and where the shadow order
/// book differs from the app's positions. The shape is documented in
/// `docs/superpowers/specs/2026-12-05-phase3-wiring-design.md`.
#[tauri::command]
pub async fn get_journal_status(state: State<'_, AppState>) -> Result<JournalStatusDto, String> {
    journal_status(&state).await
}

pub(crate) async fn journal_status(state: &AppState) -> Result<JournalStatusDto, String> {
    let shadow = state.shadow.clone();
    // It reads the end of the checkpoint file.
    tauri::async_runtime::spawn_blocking(move || shadow.status())
        .await
        .map_err(|e| e.to_string())
}
