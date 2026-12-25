use lowk_platform::{dirs, migrate, purge};
use lowk_types::{AppError, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

const MB: u64 = 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type)]
pub struct MoveProgress {
    pub done_mb: u32,
    pub total_mb: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub struct DataDirInfo {
    pub path: String,
    pub default_path: String,
    pub is_default: bool,
    pub used_mb: u32,
    pub moving: Option<MoveProgress>,
    pub error: Option<String>,
    pub leftover: Option<String>,
    pub missing: Option<String>,
}

#[derive(Default)]
struct Status {
    moving: Option<MoveProgress>,
    error: Option<String>,
    leftover: Option<String>,
    missing: Option<String>,
}

static STATUS: Mutex<Status> = Mutex::new(Status {
    moving: None,
    error: None,
    leftover: None,
    missing: None,
});

fn status() -> std::sync::MutexGuard<'static, Status> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner())
}

fn mb(b: u64) -> u32 {
    (b / MB).min(u64::from(u32::MAX)) as u32
}

fn set_progress(done: u64, total: u64) {
    status().moving = Some(MoveProgress {
        done_mb: mb(done),
        total_mb: mb(total),
    });
}

pub fn moving() -> bool {
    status().moving.is_some()
}

pub fn log_startup() {
    if let Some(missing) = status().missing.as_deref() {
        tracing::warn!(missing, "data folder is missing, using the default meanwhile");
    }
}

pub fn startup() {
    let (Some(app), Some(default)) = (dirs::app_data(), dirs::default_data_root()) else {
        return;
    };
    if std::env::var_os("LOWK_DATA_ROOT").is_some() {
        return;
    }
    if dirs::read_pointer(&app).is_some() {
        if let Some(gone) = dirs::missing_pointer_target(&app, &default) {
            status().missing = Some(gone.display().to_string());
            dirs::use_root_for_now(&default);
        }
        return;
    }
    let legacy = migrate::movable_size(&app);
    if legacy == 0 || default == app {
        let (_, root) = migrate::first_run(&app, &default, &mut |_, _| {});
        dirs::use_root_for_now(&root);
        return;
    }
    dirs::use_root_for_now(&app);
    set_progress(0, legacy);
    std::thread::spawn(move || {
        let (outcome, root) = migrate::first_run(&app, &default, &mut set_progress);
        dirs::use_root_for_now(&root);
        status().moving = None;
        tracing::info!(?outcome, root = %root.display(), "data root decided");
    });
}

fn io(detail: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Io).with_detail(detail.to_string())
}

pub fn info() -> Result<DataDirInfo> {
    let l = dirs::layout().ok_or_else(|| io("no data dir"))?;
    let default = dirs::default_data_root().unwrap_or_else(|| l.data_root.clone());
    let used = migrate::movable_size(&l.data_root);
    let st = status();
    Ok(DataDirInfo {
        path: l.data_root.display().to_string(),
        default_path: default.display().to_string(),
        is_default: l.data_root == default,
        used_mb: mb(used),
        moving: st.moving.clone(),
        error: st.error.clone(),
        leftover: st.leftover.clone(),
        missing: st.missing.clone(),
    })
}

fn check_target(from: &Path, to: &Path) -> Result<()> {
    if !to.is_absolute() {
        return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("not an absolute path"));
    }
    if to == from || to.starts_with(from) {
        return Err(
            AppError::new(ErrorCode::InvalidArgument).with_detail("target is inside the current folder")
        );
    }
    if !dirs::dir_writable(to) {
        return Err(AppError::new(ErrorCode::Io).with_detail("folder is not writable"));
    }
    Ok(())
}

pub fn start_move(path: Option<String>) -> Result<()> {
    let from = dirs::data_root().ok_or_else(|| io("no data dir"))?;
    let to = match path {
        Some(p) => PathBuf::from(p),
        None => dirs::default_data_root().ok_or_else(|| io("no default"))?,
    };
    if to == from {
        return Ok(());
    }
    check_target(&from, &to)?;
    {
        let mut st = status();
        if st.moving.is_some() {
            return Err(AppError::new(ErrorCode::InvalidArgument).with_detail("a move is already running"));
        }
        st.moving = Some(MoveProgress::default());
        st.error = None;
        st.leftover = None;
    }
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let r = migrate::move_root(&from, &to, &cancel, &mut set_progress);
        let mut st = status();
        st.moving = None;
        match r {
            Ok(m) => {
                if let Err(e) = dirs::set_data_root(&to) {
                    st.error = Some(e.to_string());
                    return;
                }
                st.missing = None;
                if !m.leftovers.is_empty() {
                    st.leftover = Some(
                        m.leftovers
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                    );
                }
                tracing::info!(bytes = m.bytes, to = %to.display(), "data root moved");
            }
            Err(e) => {
                tracing::warn!(error = %e, "moving the data root failed");
                st.error = Some(e.to_string());
            }
        }
    });
    Ok(())
}

pub fn purge_cli() -> i32 {
    let Some(layout) = dirs::layout() else {
        return 1;
    };
    let mut protected = vec![];
    if let Ok(store) = lowk_store::settings::FileSettingsStore::open(&layout.app_data) {
        use lowk_types::SettingsStore;
        if let Ok(v) = crate::state::resolve_vault_path(&store.get().vault.path) {
            protected.push(v);
        }
    }
    let extras = purge::Extras::from_system(protected);
    let report = purge::purge(&layout, &extras, &mut |p| {
        lowk_platform::secrets::delete(p).map_err(|e| e.to_string())
    });
    for (p, e) in &report.failed {
        eprintln!("purge: {}: {e}", p.display());
    }
    i32::from(!report.failed.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_must_be_absolute_writable_and_outside() {
        let t = tempfile::tempdir().unwrap();
        let from = t.path().join("root");
        assert!(check_target(&from, Path::new("relative")).is_err());
        assert!(check_target(&from, &from).is_err());
        assert!(check_target(&from, &from.join("sub")).is_err());
        assert!(check_target(&from, &t.path().join("other")).is_ok());
    }

    #[test]
    fn every_model_folder_lowk_writes_is_one_it_may_move_and_remove() {
        for id in [
            lowk_stt::local::NEMOTRON_ID,
            lowk_stt::local::WHISPER_ID,
            lowk_index::embedder::GEMMA_ENGINE_ID,
        ] {
            assert!(dirs::MODEL_DIRS.contains(&id), "{id}");
        }
    }

    #[test]
    fn mb_saturates() {
        assert_eq!(mb(3 * MB + 5), 3);
        assert_eq!(mb(u64::MAX), u32::MAX);
    }
}
