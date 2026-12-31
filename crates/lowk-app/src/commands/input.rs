use crate::state::{AppState, Shared};
use lowk_types::*;
use tauri::State;

fn state(st: &AppState) -> BindsState {
    BindsState {
        binds: st.settings.get().binds,
        report: st.binds_report.lock().clone(),
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn binds_get(st: State<'_, Shared>) -> BindsState {
    state(&st)
}
