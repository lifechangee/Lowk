use crate::state::Shared;
use lowk_types::*;
use tauri::State;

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

#[derive(Clone, Debug, PartialEq, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NavRoute {
    Source { source: SourceRef },
    Settings { page: String },
}

static PENDING: parking_lot::Mutex<Option<NavRoute>> = parking_lot::Mutex::new(None);

fn keep(route: NavRoute) {
    *PENDING.lock() = Some(route);
}

#[tauri::command(async)]
#[specta::specta]
pub fn nav_take() -> Option<NavRoute> {
    PENDING.lock().take()
}

#[tauri::command(async)]
#[specta::specta]
pub fn source_open(st: State<'_, Shared>, source: SourceRef) -> Result<()> {
    let payload = serde_json::to_value(&source).unwrap_or_default();
    keep(NavRoute::Source { source });
    crate::windows::open_main(&st.app);
    st.emitter.to_main("nav://source", payload);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn settings_open(st: State<'_, Shared>, page: String) -> Result<()> {
    let payload = serde_json::json!({ "page": page });
    keep(NavRoute::Settings { page });
    crate::windows::open_main(&st.app);
    st.emitter.to_main("nav://settings", payload);
    Ok(())
}

#[cfg(test)]
mod nav_tests {
    use super::*;

    #[test]
    fn a_route_asked_for_before_the_window_is_ready_is_handed_over_once() {
        keep(NavRoute::Settings { page: "keys".into() });
        keep(NavRoute::Settings {
            page: "providers".into(),
        });
        assert_eq!(
            nav_take(),
            Some(NavRoute::Settings {
                page: "providers".into()
            })
        );
        assert_eq!(nav_take(), None);
    }
}
