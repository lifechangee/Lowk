use crate::state::Shared;
use lowk_types::*;
use tauri::State;

#[tauri::command(async)]
#[specta::specta]
pub fn retx_status(st: State<'_, Shared>, call: CallId) -> Result<RetxStatus> {
    st.svc()?.retx_status(&call)
}

#[tauri::command(async)]
#[specta::specta]
pub fn retx_start(st: State<'_, Shared>, call: CallId) -> Result<()> {
    st.svc()?.retx_start(call, false)
}

#[tauri::command(async)]
#[specta::specta]
pub fn retx_cancel(st: State<'_, Shared>, call: CallId) -> Result<()> {
    st.svc()?.retx_cancel(&call);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn retx_restore(st: State<'_, Shared>, call: CallId, rev: u32) -> Result<()> {
    st.svc()?.retx_restore(&call, rev)
}
