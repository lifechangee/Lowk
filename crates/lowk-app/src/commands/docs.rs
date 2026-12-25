use crate::commands::vault;
use crate::state::Shared;
use lowk_types::*;
use tauri::State;

fn changed(st: &Shared, kind: StoreChangeKind, id: Ulid) {
    st.emit(AppEvent::Store(StoreChange {
        kind,
        id,
        is_folder: false,
    }));
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_list(st: State<'_, Shared>, folder: FolderRef) -> Result<Vec<Document>> {
    st.svc()?.vault.list_docs(&folder)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_get(st: State<'_, Shared>, id: DocId) -> Result<Document> {
    st.svc()?.vault.get_doc(&id)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_import(st: State<'_, Shared>, files: Vec<NewDocument>) -> Result<Vec<Document>> {
    st.svc()?.import_docs(&files)
}

#[tauri::command(async)]
#[specta::specta]
pub fn file_sizes(paths: Vec<String>) -> Vec<u64> {
    paths
        .iter()
        .map(|p| std::fs::metadata(p).map_or(0, |m| m.len()))
        .collect()
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_find_duplicates(st: State<'_, Shared>, files: Vec<NewDocument>) -> Result<Vec<DuplicateHit>> {
    st.svc()?.vault.find_duplicates(&files)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_get_md(st: State<'_, Shared>, id: DocId) -> Result<String> {
    st.svc()?.vault.read_doc_md(&id)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_save_md(st: State<'_, Shared>, id: DocId, md: String) -> Result<Document> {
    let d = st.svc()?.vault.save_doc_md(&id, &md)?;
    changed(&st, StoreChangeKind::Updated, id);
    Ok(d)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_patch(st: State<'_, Shared>, id: DocId, patch: DocPatch) -> Result<Document> {
    let v = vault::vault(&st)?;
    let d = vault::patch_doc(st.m2.read().clone(), &v, &id, &patch)?;
    changed(
        &st,
        if patch.folder.is_some() {
            StoreChangeKind::Moved
        } else {
            StoreChangeKind::Updated
        },
        id,
    );
    Ok(d)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_delete(st: State<'_, Shared>, id: DocId) -> Result<()> {
    let svc = st.svc()?;
    let _ = svc.cancel_doc(&id);
    svc.vault.delete_doc(&id)?;
    changed(&st, StoreChangeKind::Trashed, id);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_restore(st: State<'_, Shared>, id: DocId) -> Result<Document> {
    let d = st.svc()?.vault.restore_doc(&id)?;
    changed(&st, StoreChangeKind::Restored, id);
    Ok(d)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_retry(st: State<'_, Shared>, id: DocId) -> Result<Document> {
    st.svc()?.retry_doc(&id)
}

#[tauri::command(async)]
#[specta::specta]
pub fn doc_cancel(st: State<'_, Shared>, id: DocId) -> Result<()> {
    st.svc()?.cancel_doc(&id)
}

#[tauri::command(async)]
#[specta::specta]
pub fn docs_pinned_usage(st: State<'_, Shared>, folder: FolderRef) -> Result<PinnedUsage> {
    let budget = st.settings.get().docs.pinned_budget_tokens;
    st.svc()?.vault.pinned_usage(&folder, budget)
}

#[cfg(test)]
mod size_tests {
    #[test]
    fn a_picked_file_reports_its_size_and_a_missing_one_zero() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("deck.pdf");
        std::fs::write(&file, vec![0u8; 4321]).unwrap();
        let paths = [file, dir.path().join("gone.pdf")];
        let sizes = super::file_sizes(paths.iter().map(|p| p.display().to_string()).collect());
        assert_eq!(sizes, [4321, 0]);
    }
}
