use crate::state::Shared;
use lowk_types::*;
use tauri::{Manager, State};

#[tauri::command(async)]
#[specta::specta]
pub fn search_query(st: State<'_, Shared>, query: SearchQuery) -> Result<SearchResults> {
    st.svc()?.index.search(&query)
}

#[tauri::command(async)]
#[specta::specta]
pub fn index_status(st: State<'_, Shared>) -> Result<IndexStatus> {
    Ok(st.svc()?.index.status())
}

#[tauri::command(async)]
#[specta::specta]
pub fn index_rebuild(st: State<'_, Shared>, scope: ReindexScope) -> Result<()> {
    let svc = st.svc()?;
    svc.index.reindex(scope)?;
    svc.request_reconcile();
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn embedder_info(st: State<'_, Shared>) -> Result<EmbedderInfo> {
    Ok(st.svc()?.embedder_info())
}

#[tauri::command(async)]
#[specta::specta]
pub fn embedder_install(st: State<'_, Shared>) -> Result<()> {
    st.svc()?.embedder_install()
}

#[tauri::command(async)]
#[specta::specta]
pub fn embedder_install_cancel(st: State<'_, Shared>) -> Result<()> {
    st.svc()?.embedder_install_cancel();
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn source_open(st: State<'_, Shared>, source: SourceRef) -> Result<()> {
    let existed = st.app.get_webview_window("main").is_some();
    crate::windows::open_main(&st.app);
    let payload = serde_json::to_value(&source).unwrap_or_default();
    let st2: Shared = st.inner().clone();
    let delay = if existed { 120 } else { 1500 };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        st2.emitter.to_main("nav://source", payload);
    });
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn settings_open(st: State<'_, Shared>, page: String) -> Result<()> {
    let existed = st.app.get_webview_window("main").is_some();
    crate::windows::open_main(&st.app);
    let st2: Shared = st.inner().clone();
    let delay = if existed { 120 } else { 1500 };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay));
        st2.emitter
            .to_main("nav://settings", serde_json::json!({ "page": page }));
    });
    Ok(())
}
