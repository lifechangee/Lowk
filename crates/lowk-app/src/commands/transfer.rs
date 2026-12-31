use crate::commands::vault::ImportSummary;
use crate::state::Shared;
use lowk_store::Vault;
use lowk_types::*;
use std::path::{Path, PathBuf};
use tauri::State;

pub(crate) fn transfer<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    let _hold = crate::updater::hold();
    work()
}

fn call_to(vault: impl FnOnce() -> Result<Vault>, id: &CallId, dest: &str) -> Result<()> {
    transfer(|| lowk_store::atomic_write(&PathBuf::from(dest), vault()?.read_call(id)?.md.as_bytes()))
}

fn folder_to(vault: impl FnOnce() -> Result<Vault>, id: &FolderId, dest: &str) -> Result<u32> {
    transfer(|| Ok(vault()?.export_folder_zip(id, &PathBuf::from(dest))? as u32))
}

pub(crate) fn everything_to(
    vault: impl FnOnce() -> Result<Vault>,
    dest: &str,
    include_service: bool,
) -> Result<u32> {
    transfer(|| {
        let v = vault()?;
        let n = v.export_vault_zip(Path::new(dest), include_service)?;
        Ok(n as u32)
    })
}

#[tauri::command(async)]
#[specta::specta]
pub fn call_export(st: State<'_, Shared>, id: CallId, dest: String) -> Result<()> {
    call_to(|| st.vault(), &id, &dest)
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_export(st: State<'_, Shared>, id: FolderId, dest: String) -> Result<u32> {
    folder_to(|| st.vault(), &id, &dest)
}

#[tauri::command(async)]
#[specta::specta]
pub fn folder_import(st: State<'_, Shared>, src: String) -> Result<ImportSummary> {
    crate::commands::vault::import_any(&st, &PathBuf::from(src))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_always_one_archive() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(&dir.path().join("vault")).unwrap();
        let dest = dir.path().join("Lowk-vault");
        everything_to(|| Ok(vault), dest.to_str().unwrap(), false).unwrap();
        assert!(dest.is_file());
    }

    #[test]
    fn every_export_holds_the_update_while_it_works() {
        let _one = crate::updater::HOLDING.lock();
        let probe = |name: &str| -> Result<Vault> {
            assert!(crate::updater::held(), "{name} does not hold the update");
            Err(AppError::new(ErrorCode::VaultNotOpen))
        };
        let id = Ulid::new();
        call_to(|| probe("call export"), &id, "x").unwrap_err();
        folder_to(|| probe("folder export"), &id, "x").unwrap_err();
        everything_to(|| probe("vault export"), "x", false).unwrap_err();
        assert!(!crate::updater::held(), "the hold outlived the export");
    }
}
