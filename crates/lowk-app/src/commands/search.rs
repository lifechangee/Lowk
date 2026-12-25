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
    Notice { code: lowk_types::ErrorCode },
}

static PENDING: parking_lot::Mutex<Option<NavRoute>> = parking_lot::Mutex::new(None);

fn request(route: NavRoute) -> (&'static str, serde_json::Value) {
    let event = match &route {
        NavRoute::Source { source } => ("nav://source", serde_json::to_value(source).unwrap_or_default()),
        NavRoute::Settings { page } => ("nav://settings", serde_json::json!({ "page": page })),
        NavRoute::Notice { code } => (
            lowk_types::events::APP_NOTICE,
            serde_json::json!({ "code": code }),
        ),
    };
    *PENDING.lock() = Some(route);
    event
}

pub fn hold_notice(code: lowk_types::ErrorCode) {
    request(NavRoute::Notice { code });
}

#[tauri::command(async)]
#[specta::specta]
pub fn nav_take() -> Option<NavRoute> {
    PENDING.lock().take()
}

#[tauri::command(async)]
#[specta::specta]
pub fn source_open(st: State<'_, Shared>, source: SourceRef) -> Result<()> {
    let (event, payload) = request(NavRoute::Source { source });
    crate::windows::open_main(&st.app);
    st.emitter.to_main(event, payload);
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn settings_open(st: State<'_, Shared>, page: String) -> Result<()> {
    let (event, payload) = request(NavRoute::Settings { page });
    crate::windows::open_main(&st.app);
    st.emitter.to_main(event, payload);
    Ok(())
}

#[cfg(test)]
mod nav_tests {
    use super::*;

    #[test]
    fn a_notice_for_a_window_not_yet_open_is_handed_over_once() {
        hold_notice(lowk_types::ErrorCode::NoAudioSource);
        assert_eq!(
            nav_take(),
            Some(NavRoute::Notice {
                code: lowk_types::ErrorCode::NoAudioSource
            })
        );
        assert_eq!(nav_take(), None);
    }

    #[test]
    fn a_route_asked_for_before_the_window_is_ready_is_handed_over_once() {
        request(NavRoute::Settings { page: "keys".into() });
        let (event, payload) = request(NavRoute::Settings {
            page: "providers".into(),
        });
        assert_eq!(
            (event, payload),
            ("nav://settings", serde_json::json!({ "page": "providers" }))
        );
        assert_eq!(
            nav_take(),
            Some(NavRoute::Settings {
                page: "providers".into()
            })
        );
        assert_eq!(nav_take(), None);
    }
}
