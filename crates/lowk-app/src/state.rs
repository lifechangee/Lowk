use crate::emitter::UiEmitter;
use crate::stuck::AfterStuck;
use lowk_input::InputManager;
use lowk_session::Session;
use lowk_stealth::{SamplerSlot, Stealth};
use lowk_store::{FileSettingsStore, Vault};
use lowk_types::*;
use parking_lot::{Mutex, RwLock};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::AppHandle;

const SERVICES_RETRY: Duration = Duration::from_secs(5);

type Job = Box<dyn FnOnce() + Send>;

pub struct Driver {
    tx: Sender<Job>,
}

impl Driver {
    pub fn new() -> Self {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("lowk-driver".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .expect("spawn driver");
        Self { tx }
    }
    pub fn run(&self, f: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send(Box::new(f));
    }
}

pub type Shared = Arc<AppState>;

pub struct AppState {
    pub app: AppHandle,
    pub settings: Arc<FileSettingsStore>,
    pub vault: Arc<RwLock<Option<Vault>>>,
    pub session: Arc<Session>,
    pub input: Mutex<InputManager>,
    pub emitter: Arc<UiEmitter>,
    pub driver: Driver,
    pub stealth: OnceLock<Arc<Stealth>>,
    pub tone: SamplerSlot,
    pub binds_report: Mutex<BindReport>,
    pub code: Mutex<crate::follow_code::Typing>,
    pub placement: Mutex<Option<lowk_stealth::placement::Placement>>,
    pub pill_moving: std::sync::atomic::AtomicU8,
    pub hover_gen: std::sync::atomic::AtomicU64,
    pub template: Mutex<String>,
    pub want: Mutex<crate::visibility::Want>,
    pub main_refused: AtomicBool,
    pub engines: Arc<lowk_stt::EngineRegistry>,
    pub install: Mutex<Option<crate::engines::ActiveInstall>>,
    pub install_ended: parking_lot::Condvar,
    pub shots: Arc<crate::commands::capture::ShotQueue>,
    pub env: crate::m2::Env,
    pub m2: RwLock<Option<Arc<crate::m2::Services>>>,
    pub index_slot: Arc<RwLock<Option<lowk_index::Index>>>,
    startup: crate::m2::Startup,
    watcher_stop: Mutex<Option<Arc<AtomicBool>>>,
    open_vault_lock: Mutex<()>,
    recovered: Mutex<Vec<RecoveredCall>>,
    after_stuck: Mutex<Option<AfterStuck>>,
    stuck_outcome: Mutex<Option<StuckOutcome>>,
}

pub struct AppStateInit {
    pub app: AppHandle,
    pub settings: Arc<FileSettingsStore>,
    pub vault: Arc<RwLock<Option<Vault>>>,
    pub session: Arc<Session>,
    pub input: InputManager,
    pub emitter: Arc<UiEmitter>,
    pub engines: Arc<lowk_stt::EngineRegistry>,
    pub env: crate::m2::Env,
    pub index_slot: Arc<RwLock<Option<lowk_index::Index>>>,
    pub shots: Arc<crate::commands::capture::ShotQueue>,
}

impl AppState {
    pub fn new(init: AppStateInit) -> Self {
        let AppStateInit {
            app,
            settings,
            vault,
            session,
            input,
            emitter,
            engines,
            env,
            index_slot,
            shots,
        } = init;
        let template = start_template(&settings.get());
        let want = crate::visibility::Want::new(settings.get().overlay.visibility);
        Self {
            app,
            settings,
            vault,
            session,
            input: Mutex::new(input),
            emitter,
            driver: Driver::new(),
            stealth: OnceLock::new(),
            tone: SamplerSlot::default(),
            binds_report: Mutex::new(BindReport::default()),
            code: Mutex::default(),
            placement: Mutex::new(None),
            pill_moving: std::sync::atomic::AtomicU8::new(0),
            hover_gen: std::sync::atomic::AtomicU64::new(0),
            template: Mutex::new(template),
            want: Mutex::new(want),
            main_refused: AtomicBool::new(false),
            engines,
            install: Mutex::new(None),
            install_ended: parking_lot::Condvar::new(),
            shots,
            env,
            m2: RwLock::new(None),
            index_slot,
            startup: crate::m2::Startup::new(SERVICES_RETRY),
            watcher_stop: Mutex::new(None),
            open_vault_lock: Mutex::new(()),
            recovered: Mutex::new(vec![]),
            after_stuck: Mutex::new(crate::stuck::received()),
            stuck_outcome: Mutex::new(None),
        }
    }

    pub fn stealth(&self) -> Result<&Arc<Stealth>> {
        self.stealth.get().ok_or_else(|| {
            AppError::new(ErrorCode::StealthUnavailable).with_detail("stealth not initialised")
        })
    }

    pub fn vault(&self) -> Result<Vault> {
        self.vault
            .read()
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::VaultNotOpen))
    }

    pub fn spawn_ask_warmup(&self, folder: Option<FolderRef>) {
        if std::env::var_os("LOWK_NO_WARMUP").is_some() {
            return;
        }
        let me = tauri::Manager::state::<Shared>(&self.app).inner().clone();
        let _ = std::thread::Builder::new()
            .name("lowk-ask-warm".into())
            .spawn(move || {
                me.session.warm_hints(&folder.unwrap_or(FolderRef::Unsorted));
                if me.vault.read().is_none() {
                    return;
                }
                if let Ok(svc) = me.svc() {
                    svc.index.warm_query_embedder();
                }
            });
    }

    pub fn svc(&self) -> Result<Arc<crate::m2::Services>> {
        if let Some(s) = self.m2.read().clone() {
            return Ok(s);
        }
        self.open_vault(None)?;
        let _open_guard = self.open_vault_lock.lock();
        self.start_services(&self.vault()?)
    }

    fn start_services(&self, vault: &Vault) -> Result<Arc<crate::m2::Services>> {
        self.startup.start(&self.m2, &self.index_slot, &self.env, vault)
    }

    pub fn recovered_take(&self) -> Vec<RecoveredCall> {
        std::mem::take(&mut *self.recovered.lock())
    }

    pub fn restarted_after_stuck(&self) -> bool {
        self.after_stuck.lock().is_some()
    }

    pub fn stuck_outcome_take(&self) -> Option<StuckOutcome> {
        let waiting = self.after_stuck.lock().is_some();
        if waiting {
            if let Err(e) = self.open_vault(None) {
                tracing::warn!(?e, "no library to recover the call from");
            }
            if self.after_stuck.lock().take().is_some() {
                *self.stuck_outcome.lock() = Some(StuckOutcome::Failed {
                    file: resolve_vault_path(&self.settings.get().vault.path)
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                });
            }
        }
        self.stuck_outcome.lock().take()
    }

    pub fn emit(&self, ev: AppEvent) {
        use lowk_types::EventSink;
        self.emitter.emit(ev);
    }

    pub fn open_vault(&self, path: Option<String>) -> Result<VaultInfo> {
        let _open_guard = self.open_vault_lock.lock();
        let want = path.unwrap_or_else(|| self.settings.get().vault.path);
        let dir = resolve_vault_path(&want)?;
        let current_path = self.vault.read().as_ref().map(|vault| vault.root().to_path_buf());
        if let Some(current_path) = current_path.as_ref().filter(|p| p.as_path() == dir) {
            if want != self.settings.get().vault.path {
                let _ = self
                    .settings
                    .patch(SettingsPatch(serde_json::json!({ "vault": { "path": want } })));
            }
            return Ok(VaultInfo {
                path: current_path.display().to_string(),
            });
        }
        let vault = Vault::open(&dir)?;
        if self.session.state().phase == SessionPhase::Idle {
            let mut done = vault.reconcile_recordings().unwrap_or_else(|e| {
                tracing::warn!(?e, "stale recordings could not be reconciled");
                vec![]
            });
            if let Some(after) = self.after_stuck.lock().take() {
                *self.stuck_outcome.lock() = Some(crate::stuck::outcome(&vault, after, &mut done));
            }
            if !done.is_empty() {
                tracing::info!(calls = done.len(), "finished calls left recording");
                queue_recovered(&mut self.recovered.lock(), done);
            }
        }
        let info = VaultInfo {
            path: vault.root().display().to_string(),
        };
        if let Some(stop) = self.watcher_stop.lock().take() {
            stop.store(true, Ordering::SeqCst);
        }
        self.start_watcher(&vault);
        *self.vault.write() = Some(vault.clone());
        *self.index_slot.write() = None;
        *self.m2.write() = None;
        self.startup.forget();
        let _ = self.start_services(&vault);
        if want != self.settings.get().vault.path {
            let _ = self
                .settings
                .patch(SettingsPatch(serde_json::json!({ "vault": { "path": want } })));
        }
        Ok(info)
    }

    fn start_watcher(&self, vault: &Vault) {
        let Ok(watcher) = vault.watch(Duration::from_millis(1500)) else {
            tracing::warn!("vault watcher could not start");
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        *self.watcher_stop.lock() = Some(stop.clone());
        let emitter = self.emitter.clone();
        std::thread::Builder::new()
            .name("lowk-vault-watch".into())
            .spawn(move || {
                use lowk_types::EventSink;
                while !stop.load(Ordering::SeqCst) {
                    if let Ok(batch) = watcher.changes().recv_timeout(Duration::from_millis(400)) {
                        for c in batch {
                            emitter.emit(AppEvent::Store(c));
                        }
                    }
                }
            })
            .expect("spawn vault watcher");
    }
}

pub(crate) fn queue_recovered(queue: &mut Vec<RecoveredCall>, new: Vec<RecoveredCall>) {
    for r in new {
        if !queue.iter().any(|q| q.id == r.id) {
            queue.push(r);
        }
    }
}

pub fn data_dir() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("LOWK_DATA_DIR") {
        return Ok(PathBuf::from(p));
    }
    lowk_platform::dirs::app_data().ok_or_else(|| AppError::new(ErrorCode::Io).with_detail("no app data dir"))
}

pub fn resolve_vault_path(p: &str) -> Result<PathBuf> {
    let bad = || AppError::new(ErrorCode::VaultInvalid).with_detail(format!("cannot resolve {p}"));
    if p == DEFAULT_VAULT_PATH {
        return lowk_platform::dirs::default_vault().ok_or_else(bad);
    }
    if let Some(rest) = p.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(bad)?;
        return Ok(PathBuf::from(home).join(rest));
    }
    let path = PathBuf::from(p);
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(bad())
    }
}

fn start_template(s: &Settings) -> String {
    let scenario = s.audio.last_scenario.unwrap_or(Scenario::Assist);
    scenario.template().into()
}

#[cfg(test)]
mod recovered_tests {
    use super::*;

    #[test]
    fn a_saved_default_template_does_not_replace_the_one_of_the_mode() {
        let mut s = Settings::default();
        s.llm.default_template = "complement".into();
        assert_eq!(start_template(&s), "brief");
        s.audio.last_scenario = Some(Scenario::Listen);
        assert_eq!(start_template(&s), "explain");
    }

    fn rc(n: u8, secs: u64) -> RecoveredCall {
        RecoveredCall {
            id: Ulid::from_parts(1, u128::from(n)),
            title: format!("c{n}"),
            duration_s: secs,
        }
    }

    #[test]
    fn a_recovered_call_is_queued_once_even_if_the_vault_is_reopened() {
        let mut q = vec![];
        queue_recovered(&mut q, vec![rc(1, 60), rc(2, 5)]);
        queue_recovered(&mut q, vec![rc(1, 60)]);
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].duration_s, 60);
    }
}
