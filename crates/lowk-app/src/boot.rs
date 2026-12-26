use crate::callstore::VaultCallStore;
use crate::combo::{self, TauriCombo};
use crate::emitter::UiEmitter;
use crate::mainthread::TauriMainThread;
use crate::state::{data_dir, AppState, AppStateInit, Shared};
use crate::{actions, capture, visibility, windows};
use lowk_input::InputManager;
use lowk_session::{Session, SessionDeps};
use lowk_stealth::{create_stealth, RawWindows, StealthConfig};
use lowk_store::FileSettingsStore;
use lowk_types::*;
use parking_lot::RwLock;
use std::sync::{Arc, Weak};
use tauri::{App, Manager};

type BoxErr = Box<dyn std::error::Error>;

struct PhaseWatcher(Weak<AppState>, parking_lot::Mutex<(SessionPhase, Option<CallId>)>);
impl PhaseWatcher {
    fn new(st: Weak<AppState>) -> Self {
        Self(st, parking_lot::Mutex::new((SessionPhase::Idle, None)))
    }
}
fn track(
    seen: &mut (SessionPhase, Option<CallId>),
    phase: SessionPhase,
    call: Option<CallId>,
) -> (SessionPhase, Option<CallId>) {
    let prev = seen.0;
    seen.0 = phase;
    if call.is_some() {
        seen.1 = call;
    }
    let ended = if phase == SessionPhase::Idle {
        seen.1.take()
    } else {
        None
    };
    (prev, ended)
}

impl EventSink for PhaseWatcher {
    fn emit(&self, ev: AppEvent) {
        let AppEvent::Session(s) = ev else { return };
        let (prev, call) = track(&mut self.1.lock(), s.phase, s.call);
        if let Some(st) = self.0.upgrade() {
            let st2 = st.clone();
            if let Some(svc) = st.m2.read().clone() {
                svc.index.pause_embedding(!matches!(s.phase, SessionPhase::Idle));
                svc.retx_set_recording(!matches!(s.phase, SessionPhase::Idle));
                if s.phase == SessionPhase::Idle && prev != SessionPhase::Idle && !s.demo {
                    if let Some(c) = call {
                        svc.retx_after_recording(c);
                    }
                }
            }
            let ended = s.phase == SessionPhase::Idle && prev != SessionPhase::Idle;
            let queued = std::time::Instant::now();
            st.driver.run(move || {
                if s.phase == SessionPhase::Stopping {
                    tracing::info!(
                        waited_ms = queued.elapsed().as_millis() as u64,
                        "call stop: UI driver picked up Stopping"
                    );
                }
                visibility::phase(&st2, s.phase);
                crate::indicator::recompute(&st2.app, s.phase, st2.engine_ready());
                crate::stuck_ui::session(&st2);
                if ended {
                    visibility::follow_code(&st2, &[]);
                    visibility::session_ended(&st2);
                }
            });
        }
    }
}

struct StealthWatcher(Weak<AppState>, Arc<UiEmitter>);
impl EventSink for StealthWatcher {
    fn emit(&self, ev: AppEvent) {
        let changes_screen = matches!(
            ev,
            AppEvent::Overlay(OverlayEvent::Mode(_)) | AppEvent::Stealth(_)
        );
        self.1.emit(ev);
        if let Some(st) = self.0.upgrade().filter(|_| changes_screen) {
            visibility::sync_follow(&st);
        }
    }
}

pub fn setup(app: &mut App) -> std::result::Result<(), BoxErr> {
    let handle = app.handle().clone();
    let main_thread: Arc<dyn MainThread> = Arc::new(TauriMainThread::new(handle.clone()));

    let settings = Arc::new(FileSettingsStore::open(&data_dir()?)?);
    if let Some(w) = settings.load_warning() {
        tracing::warn!(warning = %w, "settings.toml was not loaded as written");
    }
    let emitter = UiEmitter::new(handle.clone());
    let vault = Arc::new(RwLock::new(None));
    migrate_settings(&settings);
    let _ = crate::commands::settings::apply_network(&settings.get());

    let index_slot: Arc<RwLock<Option<lowk_index::Index>>> = Arc::new(RwLock::new(None));
    let m2_env = crate::m2::Env {
        settings: settings.clone() as Arc<dyn SettingsStore>,
        sink: emitter.clone(),
        keys: Arc::new(crate::m2::SystemKeys),
        models: lowk_platform::download::ModelStore::default_location().unwrap_or_else(|| {
            lowk_platform::download::ModelStore::new(data_dir().unwrap_or_default().join("models"))
        }),
        embed_worker: None,
    };
    let mut deps = SessionDeps::new(
        main_thread.clone(),
        Arc::new(crate::m2::DynRetriever(index_slot.clone())),
        settings.clone() as Arc<dyn SettingsStore>,
    );
    let shots = Arc::new(crate::commands::capture::ShotQueue::new(emitter.clone()));
    deps.shots = shots.clone();
    #[cfg(feature = "qa")]
    {
        deps.on_stop_step = Arc::new(crate::qa::stop_step);
    }
    deps.hints = Arc::new(crate::m2::hints::LlmHints::new(
        m2_env.clone(),
        vault.clone(),
        Arc::new(crate::m2::DynRetriever(index_slot.clone())),
    ));
    deps.store = Arc::new(VaultCallStore {
        vault: vault.clone(),
        emitter: emitter.clone(),
    });
    deps.folder_mic = {
        let vault = vault.clone();
        Arc::new(move |f: &FolderRef| match f {
            FolderRef::User(id) => vault
                .read()
                .as_ref()
                .and_then(|v| v.folder_doc(id).ok())
                .map(|d| d.mic)
                .unwrap_or_default(),
            _ => MicPreset::Inherit,
        })
    };
    deps.mic_probe = lowk_audio::mic_use::default_probe();
    deps.record_demo = true;
    deps.audio = Arc::new(std::sync::Mutex::new(crate::engines::DynBackend(
        lowk_audio::default_backend(),
    )));
    #[cfg(feature = "qa")]
    {
        let f = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
        let (me, sys) = (f("LOWK_QA_ME_FILE"), f("LOWK_QA_SYSTEM_FILE"));
        if me.is_some() || sys.is_some() {
            deps.audio = Arc::new(std::sync::Mutex::new(lowk_audio::FileAudioSource::new(me, sys)));
        }
    }
    let engines = Arc::new(crate::engines::registry());
    deps.stt = engines.clone();
    deps.corrector = Some(Arc::new(crate::engines::LazyCorrector::new(settings.clone())));
    deps.default_engine = engines.recommended(
        &lowk_platform::hw::probe_report(),
        &settings.get().stt.cloud_vendor,
    );
    let session = Arc::new(Session::new(deps));
    session.add_sink(emitter.clone());
    crate::sigterm::install(handle.clone(), session.clone());

    let input = InputManager::new(Some(Box::new(TauriCombo::new(handle.clone()))));
    let bind_rx = input.events();
    if let Some(e) = input.combo_events() {
        combo::hub().set_events(e);
    }

    let state: Shared = Arc::new(AppState::new(AppStateInit {
        app: handle.clone(),
        settings: settings.clone(),
        vault,
        session: session.clone(),
        input,
        emitter: emitter.clone(),
        engines,
        env: m2_env,
        index_slot,
        shots: shots.clone(),
    }));
    {
        let weak = Arc::downgrade(&state);
        shots.set_grab(Box::new(move || match weak.upgrade() {
            Some(st) => crate::commands::capture::grab_for_ask(&st),
            None => Err(AppError::new(ErrorCode::Unknown)),
        }));
    }
    app.manage(state.clone());
    let after_stuck = state.restarted_after_stuck();
    {
        let weak = Arc::downgrade(&state);
        emitter.set_store_tap(Box::new(move |c| {
            if let Some(st) = weak.upgrade() {
                if let Some(svc) = st.m2.read().clone() {
                    svc.on_store_change(c);
                }
            }
        }));
    }
    session.add_sink(Arc::new(PhaseWatcher::new(Arc::downgrade(&state))));

    let overlay = windows::build_overlay(&handle)?;
    let pill = windows::build_pill(&handle)?;
    let area = windows::build_area(&handle)?;
    let stuck = windows::build_stuck(&handle)?;
    let s = settings.get();
    let raws = RawWindows {
        overlay: Some(windows::raw_window(&overlay)?),
        main: None,
        pill: Some(windows::raw_window(&pill)?),
        area: Some(windows::raw_window(&area)?),
        stuck: Some(windows::raw_window(&stuck)?),
    };
    let tone_emitter = emitter.clone();
    match create_stealth(
        raws,
        main_thread.clone(),
        StealthConfig {
            hide_main: s.stealth.hide_main,
            overlay_capture_visible: false,
            verify_interval_ms: s.stealth.verify_interval_ms,
        },
        Box::new(move |t| tone_emitter.emit(AppEvent::Overlay(OverlayEvent::Tone(t)))),
    ) {
        Ok(stealth) => {
            stealth.set_event_sink(Arc::new(StealthWatcher(Arc::downgrade(&state), emitter.clone())));
            stealth.set_tone_mode(s.overlay.effective_tone_mode());
            if let Some(g) = capture::screen_grab() {
                stealth.overlay.set_selftest_capture(g);
            }
            let em = emitter.clone();
            stealth.capture.set_listener(Arc::new(move |v| {
                em.broadcast(lowk_types::events::STEALTH_CAPTURE, serde_json::json!(v));
            }));
            let weak = Arc::downgrade(&state);
            stealth.guard.on_unshielded(Arc::new(move || {
                if let Some(st) = weak.upgrade() {
                    windows::enforce_visible_main(&st);
                }
            }));
            let stealth = Arc::new(stealth);
            state.tone.set_enabled(s.overlay.sampler_wanted(), || {
                stealth.spawn_tone_sampler(capture::sampler())
            });
            let _ = state.stealth.set(stealth);
            state.place_overlay();
            state.follow_displays();
        }
        Err(e) => {
            tracing::error!(%e, "stealth unavailable; overlay stays hidden");
            emitter.emit(AppEvent::Stealth(StealthStatus::Unavailable(e.to_string())));
        }
    }

    state.heal_engine_setting();
    crate::indicator::recompute(&state.app, SessionPhase::Idle, state.engine_ready());
    #[cfg(any(windows, target_os = "macos"))]
    if let Err(e) = crate::tray::setup(app, state.clone()) {
        tracing::error!(%e, "tray icon could not be created");
    }
    log_startup_facts(&state);

    apply_binds(&state);
    spawn_input_recheck(state.clone());
    actions::spawn(state.clone(), bind_rx);

    #[cfg(debug_assertions)]
    crate::probe::spawn(state.clone());
    #[cfg(feature = "qa")]
    crate::qa::spawn(state.clone());

    spawn_settings_watcher(state.clone());
    state.spawn_engine_warmup();

    if s.onboarding.done {
        if let Err(e) = state.open_vault(None) {
            tracing::warn!(%e, "vault not opened at startup");
        }
        state.spawn_ask_warmup(None);
    }

    let st2 = state.clone();
    state.driver.run(move || visibility::settle(&st2));
    if after_stuck && s.onboarding.done {
        #[cfg(target_os = "macos")]
        let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
    } else {
        windows::open_main(&handle);
    }
    if after_stuck {
        let st2 = state.clone();
        std::thread::spawn(move || {
            if let Some(outcome) = st2.stuck_outcome_take() {
                crate::stuck_ui::outcome(&st2, outcome);
            }
        });
    }
    Ok(())
}

fn log_startup_facts(st: &AppState) {
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        demo_allowed = crate::commands::session::demo_allowed(),
        engine = ?st.effective_engine(),
        engine_ready = st.engine_ready(),
        worker = ?lowk_stt::local::find_worker(),
        "startup: engine"
    );
    use lowk_platform::perm::status;
    tracing::info!(
        microphone = ?status(PermKind::Microphone),
        system_audio = ?status(PermKind::SystemAudio),
        screen_recording = ?status(PermKind::ScreenRecording),
        input_monitoring = ?status(PermKind::InputMonitoring),
        accessibility = ?status(PermKind::Accessibility),
        "startup: permissions"
    );
}

pub fn apply_binds(st: &AppState) {
    let settings = st.settings.get();
    let binds = settings.binds;
    let mut input = st.input.lock();
    input.set_hold_delay(std::time::Duration::from_millis(
        settings.hold_delay_ms.min(3000) as u64
    ));
    let released = visibility::released(st);
    let r = input.set_live_binds(&binds, |a| released.is_none_or(|r| r.keeps(a)));
    drop(input);
    match r {
        Ok(rep) if rep == *st.binds_report.lock() => {}
        Ok(rep) => {
            for e in &rep.entries {
                let kind = match e.status {
                    BindStatus::Active => {
                        tracing::debug!(action = ?e.action, "bind active");
                        continue;
                    }
                    BindStatus::Degraded(_) => "degraded",
                    BindStatus::Conflict(_) => "conflict",
                    BindStatus::Failed(_) => "failed",
                };
                tracing::warn!(action = ?e.action, kind, detail = ?e.status, "bind not fully active");
            }
            tracing::info!(
                total = rep.entries.len(),
                active = rep
                    .entries
                    .iter()
                    .filter(|e| e.status == BindStatus::Active)
                    .count(),
                "binds applied"
            );
            st.emitter
                .broadcast("binds://report", serde_json::to_value(&rep).unwrap_or_default());
            *st.binds_report.lock() = rep;
        }
        Err(e) => tracing::error!(%e, "binds not applied"),
    }
}

fn spawn_input_recheck(st: Shared) {
    std::thread::Builder::new()
        .name("lowk-input-recheck".into())
        .spawn(move || {
            let mut last = lowk_input::platform::permissions();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let now = lowk_input::platform::permissions();
                if now == last {
                    continue;
                }
                last = now;
                let degraded = st
                    .binds_report
                    .lock()
                    .entries
                    .iter()
                    .any(|e| matches!(e.status, BindStatus::Degraded(_)));
                if degraded {
                    tracing::info!(?now, "input permission changed; re-applying binds");
                    apply_binds(&st);
                }
            }
        })
        .expect("spawn input recheck");
}

fn spawn_settings_watcher(st: Shared) {
    let rx = st.settings.subscribe();
    std::thread::Builder::new()
        .name("lowk-settings".into())
        .spawn(move || {
            let mut last = st.settings.get();
            for new in rx {
                on_settings(&st, &last, &new);
                last = new;
            }
        })
        .expect("spawn settings watcher");
}

fn llm_migration(l: &LlmSettings) -> Option<serde_json::Value> {
    let local_program = matches!(
        l.provider,
        LlmProvider::Ollama | LlmProvider::Lmstudio | LlmProvider::LlamaServer
    );
    let mut patch = serde_json::Map::new();
    for (key, name, current) in [
        ("model", &l.model, DEFAULT_LLM_MODEL),
        ("summary_model", &l.summary_model, DEFAULT_LLM_MODEL_PINNED),
    ] {
        let superseded = SUPERSEDED_LLM_MODELS.contains(&name.as_str());
        if local_program && (superseded || name == current) {
            patch.insert(key.into(), "".into());
        } else if superseded {
            patch.insert(key.into(), current.into());
        }
    }
    if l.pinned_provider.is_some() {
        if !patch.is_empty() {
            patch.insert("pinned_provider".into(), serde_json::Value::Null);
            patch.insert("pinned_model".into(), serde_json::Value::Null);
        } else if l.pinned_model.is_none() {
            patch.insert("pinned_model".into(), l.model.clone().into());
        }
    }
    (!patch.is_empty()).then(|| serde_json::json!({ "llm": patch }))
}

fn migrate_settings(settings: &lowk_store::FileSettingsStore) {
    if let Some(p) = llm_migration(&settings.get().llm) {
        tracing::info!("migrating the llm models to the current defaults");
        let _ = settings.patch(SettingsPatch(p));
    }
    if settings.get().stealth.overlay_capture_visible {
        tracing::info!("overlay visibility to others ended with the last run");
        let _ = settings.patch(SettingsPatch(
            serde_json::json!({ "stealth": { "overlay_capture_visible": false } }),
        ));
    }
}

fn on_settings(st: &Shared, old: &Settings, new: &Settings) {
    st.emitter.broadcast(
        lowk_types::events::SETTINGS_CHANGED,
        serde_json::to_value(new).unwrap_or_default(),
    );
    if let Some(svc) = st.m2.read().clone() {
        svc.on_settings(old, new);
        if old.llm.model != new.llm.model {
            svc.spawn_provider_probe();
        }
    }
    if let Ok(stealth) = st.stealth() {
        if old.stealth.hide_main != new.stealth.hide_main {
            if let Err(e) = stealth.set_hide_main(new.stealth.hide_main) {
                tracing::warn!(%e, "hide_main not applied");
            }
            crate::commands::stealth::on_main(st, |st| {
                windows::enforce_main(st);
            });
        }
        let cur = || {
            st.settings.get().stealth.overlay_capture_visible && visibility::live(st.session.state().phase)
        };
        if let Some(Err(e)) = stealth.capture.reconcile(&cur, "settings") {
            tracing::warn!(%e, "overlay capture visibility not applied; saving it as hidden");
            let _ = st.settings.patch(SettingsPatch(
                serde_json::json!({ "stealth": { "overlay_capture_visible": false } }),
            ));
        }
        if new.stealth.overlay_capture_visible && !visibility::live(st.session.state().phase) {
            let _ = st.settings.patch(SettingsPatch(
                serde_json::json!({ "stealth": { "overlay_capture_visible": false } }),
            ));
        }
        if old.overlay.effective_tone_mode() != new.overlay.effective_tone_mode() {
            stealth.set_tone_mode(new.overlay.effective_tone_mode());
        }
        if old.overlay.sampler_wanted() != new.overlay.sampler_wanted() {
            let on = new.overlay.sampler_wanted();
            let running = st
                .tone
                .set_enabled(on, || stealth.spawn_tone_sampler(capture::sampler()));
            tracing::info!(adaptive_scrim = on, running, "adaptive scrim sampler switched");
        }
    }
    if old.audio.default_source != new.audio.default_source {
        let mode = CaptureSource::of_target(new.audio.default_source.as_ref());
        if new.capture.default_source != mode {
            let _ = st.settings.patch(SettingsPatch(
                serde_json::json!({ "capture": { "default_source": mode } }),
            ));
        }
    }
    if old.binds != new.binds || old.hold_delay_ms != new.hold_delay_ms {
        apply_binds(st);
    }
    crate::indicator::refresh(st);
    if old.overlay.pill_edge != new.overlay.pill_edge && !new.overlay.pill_positions.is_empty() {
        let _ = st.settings.patch(SettingsPatch(
            serde_json::json!({ "overlay": { "pill_positions": null } }),
        ));
    }
    if old.overlay.visibility != new.overlay.visibility || old.overlay.pill_edge != new.overlay.pill_edge {
        visibility::setting(st, new.overlay.visibility);
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    fn migrated(mut s: Settings) -> Settings {
        if let Some(p) = llm_migration(&s.llm) {
            s = s.apply_patch(&SettingsPatch(p)).unwrap();
        }
        s
    }

    #[test]
    fn a_superseded_default_moves_to_the_current_one_and_drops_its_pin() {
        let mut s = Settings::default();
        s.llm.model = LEGACY_LLM_MODEL.into();
        s.llm.summary_model = LEGACY_LLM_MODEL.into();
        s.llm.pinned_provider = Some("OldHost".into());
        s.llm.pinned_model = Some(LEGACY_LLM_MODEL.into());
        let l = migrated(s).llm;
        assert_eq!(l.model, DEFAULT_LLM_MODEL);
        assert_eq!(l.summary_model, DEFAULT_LLM_MODEL_PINNED);
        assert_eq!((l.pinned_provider, l.pinned_model), (None, None));
    }

    #[test]
    fn a_model_the_user_chose_is_left_alone() {
        let mut s = Settings::default();
        s.llm.model = "google/gemini-2.5-flash".into();
        s.llm.summary_model = "google/gemini-2.5-flash".into();
        s.llm.pinned_provider = Some("Google".into());
        s.llm.pinned_model = Some("google/gemini-2.5-flash".into());
        let before = s.llm.clone();
        assert_eq!(migrated(s).llm, before);
    }

    #[test]
    fn a_pin_from_before_pins_remembered_their_model_gets_stamped_with_it() {
        let mut s = Settings::default();
        s.llm.pinned_provider = Some("Host".into());
        let l = migrated(s).llm;
        assert_eq!(l.pinned_model.as_deref(), Some(DEFAULT_LLM_MODEL));
        assert_eq!(l.pin_for(DEFAULT_LLM_MODEL).as_deref(), Some("Host"));
        assert_eq!(l.pin_for("some/other-model"), None);
    }

    #[test]
    fn a_shipped_cloud_name_saved_for_a_local_program_in_0_1_2_is_cleared() {
        use crate::m2::route::{resolve, Purpose};
        for (provider, local_model, name, sent) in [
            ("ollama", "qwen3", DEFAULT_LLM_MODEL, "qwen3"),
            ("lmstudio", "qwen3", LEGACY_LLM_MODEL, "qwen3"),
            ("llama_server", "", DEFAULT_LLM_MODEL, ""),
            ("ollama", "", DEFAULT_LLM_MODEL, ""),
            ("ollama", "qwen3", "llama3:8b", "llama3:8b"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = format!(
                "schema_version = 3\n\n[llm]\nprovider = \"{provider}\"\n\
                 base_url = \"https://openrouter.ai/api/v1\"\nmodel = \"{name}\"\n\
                 summary_model = \"{name}\"\nlocal_base_url = \"\"\nlocal_model = \"{local_model}\"\n"
            );
            std::fs::write(dir.path().join("settings.toml"), file).unwrap();
            let store = lowk_store::FileSettingsStore::open(dir.path()).unwrap();
            migrate_settings(&store);
            let llm = store.get().llm;
            for purpose in [Purpose::Ask { session_id: None }, Purpose::Summary] {
                let route = resolve(&llm, false, None, &purpose).unwrap();
                assert_eq!(route.cfg.model, sent, "{provider} {name}");
                if sent.is_empty() && provider == "ollama" {
                    let refused = lowk_llm::CloudLlm::new(route.cfg).test_key().unwrap_err();
                    assert_eq!(refused.code, ErrorCode::LlmModelMissing);
                }
            }
        }
    }

    #[test]
    fn a_damaged_llm_section_never_leaves_a_cloud_name_or_address_behind() {
        use crate::m2::route::{resolve, Purpose};
        for damage in ["provider = \"mlx\"", "model = 5"] {
            let dir = tempfile::tempdir().unwrap();
            let file = format!("schema_version = 3\n\n[llm]\n{damage}\nlocal_model = \"qwen3\"\n");
            std::fs::write(dir.path().join("settings.toml"), file).unwrap();
            for start in ["first", "second", "with a picked model"] {
                let store = lowk_store::FileSettingsStore::open(dir.path()).unwrap();
                migrate_settings(&store);
                let picked = if start == "with a picked model" {
                    let pick = serde_json::json!({ "llm": { "local_model": "gemma3" } });
                    store.patch(SettingsPatch(pick)).unwrap();
                    "gemma3"
                } else {
                    ""
                };
                for llm in [store.get().llm, store.reload().unwrap().llm] {
                    for purpose in [Purpose::Ask { session_id: None }, Purpose::Summary] {
                        let route = resolve(&llm, false, None, &purpose).unwrap();
                        let at = format!("{damage}, {start} start: {}", route.cfg.model);
                        assert_eq!(route.cfg.base_url, "http://127.0.0.1:11434/v1", "{at}");
                        assert!(!route.cloud, "{at}");
                        assert_eq!(route.cfg.model, picked, "{at}");
                        if picked.is_empty() {
                            let refused = lowk_llm::CloudLlm::new(route.cfg).test_key().unwrap_err();
                            assert_eq!(refused.code, ErrorCode::LlmModelMissing, "{at}");
                        }
                    }
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_damaged_file_that_cannot_be_rewritten_still_names_no_cloud_model() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.toml"), "[llm]\nmodel = 5\n").unwrap();
        let mode = |m| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        let store = lowk_store::FileSettingsStore::open(dir.path());
        mode(0o700);
        let store = store.unwrap();
        mode(0o500);
        migrate_settings(&store);
        mode(0o700);
        let llm = store.get().llm;
        assert_eq!((llm.model.as_str(), llm.summary_model.as_str()), ("", ""));
    }

    #[test]
    fn current_defaults_without_a_pin_need_no_migration() {
        assert!(llm_migration(&Settings::default().llm).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_start_does_not_bring_the_previous_call_back() {
        let mut seen = (SessionPhase::Idle, None);
        let mut step = |phase, call| track(&mut seen, phase, call);
        let id = Some(CallId::from_parts(1, 1));
        step(SessionPhase::Starting, None);
        step(SessionPhase::Recording, id);
        step(SessionPhase::Stopping, id);
        assert_eq!(step(SessionPhase::Idle, None), (SessionPhase::Stopping, id));
        step(SessionPhase::Starting, None);
        assert_eq!(step(SessionPhase::Idle, None), (SessionPhase::Starting, None));
    }
}
