use crate::error::err;
use crate::model::*;
use crate::state::AppState;
use std::path::PathBuf;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub async fn proposals_import(app: AppHandle, state: State<'_, AppState>, path: Option<String>) -> Result<Option<ProposalDocument>, CommandError> {
    match path {
        Some(p) => {
            let roots = state.read_roots();
            state.proposals().import_path(&PathBuf::from(p), &roots).map(Some)
        }
        None => {
            // The picker is opened from Rust, so the webview needs no dialog permission.
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.dialog().file().add_filter("Markdown", &["md"]).pick_file(move |f| {
                let _ = tx.send(f);
            });
            let picked = rx.await.map_err(|_| err(ErrorCode::EIo, "file dialog closed unexpectedly"))?;
            let Some(fp) = picked else { return Ok(None) };
            let path = fp.into_path().map_err(|e| err(ErrorCode::EIo, format!("invalid picked path: {e}")))?;
            state.proposals().import_file_unchecked(&path).map(Some)
        }
    }
}

#[tauri::command]
pub async fn proposals_list(state: State<'_, AppState>) -> Result<Vec<ProposalDocSummary>, CommandError> {
    Ok(state.proposals().list())
}

#[tauri::command]
pub async fn proposal_doc_get(state: State<'_, AppState>, doc_id: String) -> Result<ProposalDocument, CommandError> {
    state.proposals().doc(&doc_id)
}

#[tauri::command]
pub async fn proposal_preview(state: State<'_, AppState>, block_ref: String) -> Result<ApplyPreview, CommandError> {
    let ctx = state.apply_ctx();
    state.proposals().preview(&block_ref, &ctx)
}

#[tauri::command]
pub async fn proposal_approve(state: State<'_, AppState>, block_ref: String, expected_hash_before: Option<String>) -> Result<ApplyResult, CommandError> {
    let ctx = state.apply_ctx();
    state.proposals().approve(&block_ref, expected_hash_before.as_deref(), &ctx)
}

#[tauri::command]
pub async fn proposal_reject(state: State<'_, AppState>, block_ref: String, reason: Option<String>) -> Result<DecisionResult, CommandError> {
    state.proposals().reject(&block_ref, reason.as_deref())
}

#[tauri::command]
pub async fn apply_undo(state: State<'_, AppState>, audit_id: String) -> Result<ApplyResult, CommandError> {
    let ctx = state.apply_ctx();
    state.proposals().undo(&audit_id, &ctx)
}
