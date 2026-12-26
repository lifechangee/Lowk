use crate::state::{AppState, Shared};
use lowk_types::*;
use std::sync::Arc;
use tauri::Manager;
use tauri::State;

pub(crate) fn demo_allowed() -> bool {
    cfg!(feature = "qa") || (cfg!(debug_assertions) && std::env::var_os("LOWK_DEMO").is_some())
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, specta::Type)]
pub struct EngineNeeded {
    pub engine: String,
    pub kind: &'static str,
    pub size_mb: u32,
    pub downloading: bool,
}

fn announce_engine_needed(st: &AppState) {
    let id = st.effective_engine().unwrap_or_default();
    let downloading = st.install_progress(&id).is_some();
    tracing::info!(engine = %id, downloading, "record refused: no speech engine ready; showing a prompt");
    let (kind, size_mb) = st
        .engines
        .available()
        .into_iter()
        .find(|d| d.id == id)
        .map_or(("none", 0), |d| {
            (
                if d.kind == EngineKind::Local {
                    "local"
                } else {
                    "cloud"
                },
                d.size_mb,
            )
        });
    let need = EngineNeeded {
        engine: id,
        kind,
        size_mb,
        downloading,
    };
    if st.app.get_webview_window(lowk_stealth::MAIN).is_none() {
        crate::commands::search::hold(crate::commands::search::NavRoute::Engine { need: need.clone() });
    }
    st.emitter
        .broadcast("engine://needed", serde_json::to_value(need).unwrap_or_default());
    crate::windows::open_main(&st.app);
}

fn needs_ready_engine(vault: Option<&lowk_store::Vault>, folder: Option<&FolderRef>) -> bool {
    !folder.is_some_and(|f| vault.is_some_and(|v| !crate::m2::folder_allows_cloud(v, f)))
}

fn effective(st: &AppState, mut o: StartOpts) -> Result<StartOpts> {
    if demo_allowed() {
        if std::env::var_os("LOWK_DEMO").is_some() || !st.engine_ready() {
            o.demo = true;
        }
        return Ok(o);
    }
    o.demo = false;
    let needs_engine = needs_ready_engine(st.vault.read().as_ref(), o.folder.as_ref());
    if needs_engine && !st.engine_ready() {
        announce_engine_needed(st);
        return Err(AppError::new(ErrorCode::EngineNotReady));
    }
    Ok(o)
}

fn start(st: &AppState, o: StartOpts) -> Result<SessionState> {
    if st.vault.read().is_none() {
        st.open_vault(None)?;
    }
    st.heal_engine_setting();
    let mut o = effective(st, o)?;
    let folder = o.folder.clone();
    let last = st.settings.get().audio.last_scenario;
    let scenario = o.scenario.or(last).unwrap_or(Scenario::Assist);
    o.scenario = Some(scenario);
    if last != Some(scenario) {
        let _ = st.settings.patch(SettingsPatch(
            serde_json::json!({ "audio": { "last_scenario": scenario } }),
        ));
    }
    st.session.start(o)?;
    *st.template.lock() = scenario.template().into();
    st.spawn_ask_warmup(folder);
    Ok(st.session.state())
}

pub fn toggle_record(st: &Arc<AppState>) -> Result<()> {
    match st.session.phase() {
        SessionPhase::Idle => start(
            st,
            StartOpts {
                scenario: None,
                title: None,
                folder: None,
                system: None,
                mic: None,
                demo: false,
                languages: None,
            },
        )
        .map(|_| ()),
        SessionPhase::Recording | SessionPhase::Paused => st.session.stop(),
        _ => Ok(()),
    }
}

pub fn toggle_mic(st: &Arc<AppState>) -> Result<()> {
    let on = !st.session.state().mic_on;
    st.session.set_mic_enabled(on)
}

pub fn set_scenario(st: &AppState, scenario: Scenario) -> Result<SessionState> {
    st.session.set_scenario(scenario)?;
    *st.template.lock() = scenario.template().into();
    Ok(st.session.state())
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_set_scenario(st: State<'_, Shared>, scenario: Scenario) -> Result<SessionState> {
    set_scenario(&st, scenario)
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_set_mic(st: State<'_, Shared>, on: bool) -> Result<SessionState> {
    st.session.set_mic_enabled(on)?;
    Ok(st.session.state())
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_set_mic_mode(st: State<'_, Shared>, mode: MicMode) -> Result<SessionState> {
    st.session.set_mic_mode(mode)?;
    Ok(st.session.state())
}

fn refusal_opens_main(code: ErrorCode) -> bool {
    !matches!(code, ErrorCode::EngineNotReady | ErrorCode::SessionBusy)
}

pub fn tell_refused_start(st: &AppState, code: ErrorCode) {
    if !refusal_opens_main(code) {
        return;
    }
    if st.app.get_webview_window(lowk_stealth::MAIN).is_none() {
        crate::commands::search::hold(crate::commands::search::NavRoute::Notice { code });
    }
    crate::windows::open_main(&st.app);
    st.emitter.to_main(
        lowk_types::events::APP_NOTICE,
        serde_json::json!({ "code": code }),
    );
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_start(
    webview: tauri::Webview,
    st: State<'_, Shared>,
    opts: StartOpts,
) -> Result<SessionState> {
    let langs = opts.languages.clone();
    let state = start(&st, opts).inspect_err(|e| {
        if webview.label() == lowk_stealth::PILL {
            tell_refused_start(&st, e.code);
        }
    })?;
    if let Some(l) = langs.filter(|l| !l.is_empty()) {
        let l = lowk_types::langselect::normalize(&l);
        if l != st.settings.get().stt.last_languages {
            let _ = st.settings.patch(SettingsPatch(
                serde_json::json!({ "stt": { "last_languages": l } }),
            ));
        }
    }
    Ok(state)
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_stop(st: State<'_, Shared>) -> Result<()> {
    st.session.stop()
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_state(st: State<'_, Shared>) -> SessionState {
    st.session.state()
}

#[tauri::command(async)]
#[specta::specta]
pub fn session_snapshot(st: State<'_, Shared>) -> SessionSnapshot {
    st.session.snapshot()
}

pub fn demo_start_inner(st: &AppState) -> Result<SessionState> {
    if !demo_allowed() {
        return Err(AppError::new(ErrorCode::Unsupported).with_detail("demo is a dev/QA feature"));
    }
    start(
        st,
        StartOpts {
            scenario: None,
            title: None,
            folder: None,
            system: None,
            mic: None,
            demo: true,
            languages: None,
        },
    )
}

#[tauri::command(async)]
#[specta::specta]
pub async fn source_list() -> Result<Vec<SourceInfo>> {
    blocking(lowk_audio::list_sources).await
}

#[tauri::command(async)]
#[specta::specta]
pub async fn source_list_installed() -> Result<Vec<SourceInfo>> {
    blocking(lowk_audio::list_installed_sources).await
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::new(ErrorCode::Unknown).with_detail(e.to_string()))?
}

#[tauri::command(async)]
#[specta::specta]
pub fn engine_list(st: State<'_, Shared>) -> Vec<EngineDescriptor> {
    st.engines.available()
}

#[tauri::command(async)]
#[specta::specta]
pub fn engine_status(st: State<'_, Shared>) -> Vec<EngineInfo> {
    let stt = st.settings.get().stt;
    let mut infos = st
        .engines
        .infos(&lowk_platform::hw::probe_report(), &stt.cloud_vendor);
    if stt.background_correction {
        if let Some(store) = lowk_platform::download::ModelStore::default_location() {
            if !lowk_stt::local::whisper_installed(&store) {
                let mb: u32 = lowk_stt::local::whisper_assets()
                    .iter()
                    .map(|a| a.size_mb())
                    .sum();
                for i in &mut infos {
                    if i.descriptor.id == lowk_stt::local::NEMOTRON_ID {
                        i.extra_mb = mb;
                    }
                }
            }
        }
    }
    for i in &mut infos {
        i.installing = st.install_progress(&i.descriptor.id);
    }
    infos
}

#[tauri::command(async)]
#[specta::specta]
pub async fn engine_install(st: State<'_, Shared>, id: String) -> Result<()> {
    let st = st.inner().clone();
    let st2 = st.clone();
    let r = blocking(move || st.install_engine(&id)).await;
    crate::indicator::refresh(&st2);
    r
}

#[tauri::command(async)]
#[specta::specta]
pub fn engine_install_cancel(st: State<'_, Shared>) {
    st.cancel_install();
}

#[tauri::command(async)]
#[specta::specta]
pub fn stt_diagnostics(st: State<'_, Shared>) -> Option<SttDiagnostics> {
    st.session.stt_diagnostics()
}

#[cfg(test)]
mod install_dispatch_tests {
    use super::*;

    #[test]
    fn a_refused_start_opens_the_main_window_unless_it_already_has_its_say() {
        assert!(refusal_opens_main(ErrorCode::NoAudioSource));
        assert!(refusal_opens_main(ErrorCode::PermMicrophone));
        assert!(!refusal_opens_main(ErrorCode::EngineNotReady));
        assert!(!refusal_opens_main(ErrorCode::SessionBusy));
    }

    #[test]
    fn only_a_folder_that_allows_the_cloud_is_refused_for_an_unready_engine() {
        let d = tempfile::tempdir().unwrap();
        let vault = lowk_store::Vault::open(d.path()).unwrap();
        let folder = |title: &str, allow_cloud| {
            let new = NewFolder {
                title: title.into(),
                allow_cloud,
                instructions: String::new(),
            };
            vault.create_folder(new).unwrap().id
        };
        let needs = |f: &FolderRef| needs_ready_engine(Some(&vault), Some(f));
        assert!(!needs(&folder("Private", false)));
        assert!(needs(&folder("Open", true)));
        assert!(needs(&FolderRef::Unsorted));
        assert!(needs_ready_engine(Some(&vault), None));
    }

    #[test]
    fn engine_install_work_runs_on_a_blocking_thread() {
        let caller = std::thread::current().id();
        let worker = tauri::async_runtime::block_on(blocking(|| Ok(std::thread::current().id()))).unwrap();
        assert_ne!(caller, worker);
    }
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_ask(st: State<'_, Shared>, typed_text: Option<String>) -> Result<QaId> {
    let template_id = st.template.lock().clone();
    st.session.ask(AskRequest {
        template_id,
        typed_text,
    })
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_cancel(st: State<'_, Shared>) -> Result<()> {
    st.session.cancel_ask();
    Ok(())
}

#[tauri::command(async)]
#[specta::specta]
pub fn llm_set_template(st: State<'_, Shared>, id: String) -> Result<()> {
    if !st.settings.get().templates.iter().any(|t| t.id == id) {
        return Err(AppError::new(ErrorCode::NotFound).with_detail("template"));
    }
    *st.template.lock() = id;
    Ok(())
}
