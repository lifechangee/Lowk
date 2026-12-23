use crate::commands::vault::ImportSummary;
use crate::state::Shared;
use lowk_types::*;
use std::path::PathBuf;
use tauri::State;

#[tauri::command(async)]
#[specta::specta]
pub fn call_export(st: State<'_, Shared>, id: CallId, dest: String) -> Result<()> {
    lowk_store::atomic_write(&PathBuf::from(dest), st.vault()?.read_call(&id)?.md.as_bytes())
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_export(st: State<'_, Shared>, id: FolderId, dest: String) -> Result<u32> {
    Ok(st.vault()?.export_folder_zip(&id, &PathBuf::from(dest))? as u32)
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_import(st: State<'_, Shared>, src: String) -> Result<ImportSummary> {
    crate::commands::vault::import_any(&st, &PathBuf::from(src))
}
