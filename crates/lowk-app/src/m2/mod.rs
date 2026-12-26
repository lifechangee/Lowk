pub mod ask_timing;
pub mod embed;
pub mod feed;
pub mod hints;
pub mod ingest;
pub mod retx;
pub mod route;
#[cfg(test)]
mod route_after_load_tests;
pub mod selfcheck;
pub mod summary;

use lowk_index::Index;
use lowk_platform::download::ModelStore;
use lowk_store::Vault;
use lowk_types::*;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub trait KeyProvider: Send + Sync {
    fn openrouter(&self) -> Option<String>;
    fn deepseek(&self) -> Option<String> {
        None
    }
}

pub struct SystemKeys;
impl KeyProvider for SystemKeys {
    fn openrouter(&self) -> Option<String> {
        if cfg!(debug_assertions) || std::env::var_os("LOWK_DEV_KEYS").is_some() {
            if let Ok(k) = std::env::var("OPENROUTER_API_KEY") {
                if !k.trim().is_empty() {
                    return Some(k);
                }
            }
        }
        lowk_platform::secrets::get("openrouter")
            .ok()
            .filter(|k| !k.trim().is_empty())
    }
    fn deepseek(&self) -> Option<String> {
        lowk_platform::secrets::get("deepseek")
            .ok()
            .filter(|k| !k.trim().is_empty())
    }
}

pub struct StaticKey(pub Option<String>);
impl KeyProvider for StaticKey {
    fn openrouter(&self) -> Option<String> {
        self.0.clone()
    }
    fn deepseek(&self) -> Option<String> {
        self.0.clone()
    }
}

impl Env {
    pub fn llm_key(&self, provider: LlmProvider) -> Option<String> {
        match provider {
            LlmProvider::Deepseek => self.keys.deepseek(),
            _ => self.keys.openrouter(),
        }
    }
}

#[derive(Clone)]
pub struct Env {
    pub settings: Arc<dyn SettingsStore>,
    pub sink: Arc<dyn EventSink>,
    pub keys: Arc<dyn KeyProvider>,
    pub models: ModelStore,
    pub embed_worker: Option<PathBuf>,
}

impl Env {
    pub fn emit(&self, ev: AppEvent) {
        self.sink.emit(ev);
    }
    pub fn worker(&self) -> Option<PathBuf> {
        self.embed_worker
            .clone()
            .or_else(lowk_index::embedder::find_worker)
    }
}

pub(crate) enum Job {
    Reconcile,
    Item(Ulid),
    Folder(Ulid),
}

pub struct Services {
    pub env: Env,
    pub vault: Vault,
    pub index: Index,
    pub(crate) feed: Sender<Job>,
    pub(crate) unindexed: Mutex<HashMap<(bool, Ulid), u64>>,
    pub(crate) indexing: Mutex<()>,
    pub(crate) writer_turn: AtomicU64,
    pub(crate) gave_up_on: AtomicU64,
    pub(crate) ingest: ingest::Queue,
    pub(crate) embed: embed::EmbedState,
    pub(crate) readable_runs: Mutex<HashMap<CallId, Arc<AtomicBool>>>,
    pub(crate) summaries: Mutex<HashMap<CallId, Arc<AtomicBool>>>,
    pub(crate) retx: retx::RetxState,
}

pub fn index_path(vault: &Vault) -> PathBuf {
    vault.root().join(lowk_store::vault::SERVICE_DIR).join("index.db")
}

fn open_index(vault: &Vault) -> Result<Index> {
    let p = index_path(vault);
    match Index::open(&p) {
        Ok(i) => Ok(i),
        Err(e) if damaged(&e) => {
            tracing::warn!(?e, "index.db unreadable; rebuilding it from the vault");
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
            }
            Index::open(&p)
        }
        Err(e) => Err(e),
    }
}

fn damaged(e: &AppError) -> bool {
    let never_opens = ["not a database", "malformed", "unsupported file format"];
    e.detail
        .as_deref()
        .is_some_and(|d| never_opens.iter().any(|why| d.contains(why)))
}

impl Services {
    pub fn start(env: Env, vault: Vault) -> Result<Arc<Self>> {
        let index = open_index(&vault)?;
        let sink = env.sink.clone();
        index.on_status(Box::new(move |s| sink.emit(AppEvent::Index(s.clone()))));
        let (feed_tx, feed_rx) = std::sync::mpsc::channel::<Job>();
        let (ingest_q, ingest_rx) = ingest::Queue::new();
        let svc = Arc::new_cyclic(|weak| {
            feed::spawn(weak.clone(), feed_rx);
            ingest::spawn_workers(weak.clone(), ingest_rx);
            Services {
                env,
                vault,
                index,
                feed: feed_tx,
                unindexed: Mutex::default(),
                indexing: Mutex::default(),
                writer_turn: AtomicU64::default(),
                gave_up_on: AtomicU64::default(),
                ingest: ingest_q,
                embed: embed::EmbedState::default(),
                readable_runs: Mutex::new(HashMap::new()),
                summaries: Mutex::new(HashMap::new()),
                retx: retx::RetxState::default(),
            }
        });
        let weak = Arc::downgrade(&svc);
        svc.index
            .before_read(Box::new(move || weak.upgrade().map_or(Ok(()), |s| s.settle())));
        svc.index.start_background();
        let _ = svc.feed.send(Job::Reconcile);
        svc.recover_ingest();
        svc.apply_embedder();
        Ok(svc)
    }

    pub fn busy(&self) -> bool {
        !self.summaries.lock().is_empty()
            || !self.readable_runs.lock().is_empty()
            || self.ingest.busy()
            || self.retx.running()
    }

    pub fn settings(&self) -> Settings {
        self.env.settings.get()
    }

    pub fn on_store_change(&self, c: &StoreChange) {
        *self.unindexed.lock().entry((c.is_folder, c.id)).or_default() += 1;
        let _ = self.feed.send(if c.is_folder {
            Job::Folder(c.id)
        } else {
            Job::Item(c.id)
        });
        if !c.is_folder
            && matches!(
                c.kind,
                StoreChangeKind::Created | StoreChangeKind::Updated | StoreChangeKind::Restored
            )
        {
            if let Ok(d) = self.vault.get_doc(&c.id) {
                if d.status == IngestStatus::Queued && !d.deleted {
                    self.ingest.enqueue(c.id);
                }
            }
        }
    }

    pub fn on_settings(&self, old: &Settings, new: &Settings) {
        if old.embedder != new.embedder {
            self.apply_embedder();
        }
    }

    pub fn request_reconcile(&self) {
        let _ = self.feed.send(Job::Reconcile);
    }

    pub fn emit_status(&self) {
        use lowk_types::SearchIndex as _;
        self.env.emit(AppEvent::Index(self.index.status()));
    }
}

pub struct Startup {
    wait: Duration,
    failed: Mutex<Option<(Instant, AppError)>>,
}

impl Startup {
    pub fn new(wait: Duration) -> Self {
        Self {
            wait,
            failed: Mutex::default(),
        }
    }

    pub fn forget(&self) {
        *self.failed.lock() = None;
    }

    pub fn start(
        &self,
        slot: &RwLock<Option<Arc<Services>>>,
        index_slot: &RwLock<Option<Index>>,
        env: &Env,
        vault: &Vault,
    ) -> Result<Arc<Services>> {
        let mut failed = self.failed.lock();
        if let Some(svc) = slot.read().clone() {
            return Ok(svc);
        }
        if let Some((_, e)) = failed.as_ref().filter(|(at, _)| at.elapsed() < self.wait) {
            return Err(e.clone());
        }
        match Services::start(env.clone(), vault.clone()) {
            Ok(svc) => {
                *index_slot.write() = Some(svc.index.clone());
                *slot.write() = Some(svc.clone());
                svc.spawn_provider_probe();
                *failed = None;
                Ok(svc)
            }
            Err(e) => {
                tracing::error!(?e, "index services could not start");
                *failed = Some((Instant::now(), e.clone()));
                Err(e)
            }
        }
    }
}

pub struct DynRetriever(pub Arc<RwLock<Option<Index>>>);
impl Retriever for DynRetriever {
    fn retrieve(&self, q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        match self.0.read().as_ref() {
            Some(i) => i.retrieve(q),
            None => Ok(vec![]),
        }
    }
    fn retrieve_pack(&self, q: &RetrievalQuery) -> Result<ContextPack> {
        match self.0.read().as_ref() {
            Some(i) => i.retrieve_pack(q),
            None => Err(AppError::new(ErrorCode::VaultNotOpen).with_detail("no index")),
        }
    }
    fn current(&self, ids: &[String], cloud_provider: bool) -> Result<Vec<ContextChunk>> {
        match self.0.read().as_ref() {
            Some(i) => i.current(ids, cloud_provider),
            None => Err(AppError::new(ErrorCode::VaultNotOpen).with_detail("no index")),
        }
    }
}

pub fn folder_cloud(vault: &Vault, folder: &FolderRef) -> Option<bool> {
    match folder {
        FolderRef::User(_) => vault
            .folders()
            .ok()?
            .into_iter()
            .find(|f| f.id == *folder)
            .map(|f| f.allow_cloud),
        FolderRef::Unsorted => Some(true),
        FolderRef::Trash => Some(false),
    }
}

pub fn folder_allows_cloud(vault: &Vault, folder: &FolderRef) -> bool {
    folder_cloud(vault, folder) == Some(true)
}

pub fn call_cloud_gate(vault: &Vault, id: CallId) -> SendGate {
    let vault = vault.clone();
    Arc::new(move || match vault.read_call(&id) {
        Ok(c) if c.meta.deleted => Err(AppError::new(ErrorCode::LlmCancelled)),
        Ok(c) if folder_allows_cloud(&vault, &c.meta.folder) => Ok(()),
        Ok(_) => Err(AppError::new(ErrorCode::LocalOnlyBlocked)),
        Err(_) => Err(AppError::new(ErrorCode::LlmCancelled)),
    })
}

pub fn folder_cloud_gate(vault: &Vault, folder: FolderRef) -> SendGate {
    let vault = vault.clone();
    Arc::new(move || {
        if folder_allows_cloud(&vault, &folder) {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::LocalOnlyBlocked))
        }
    })
}

#[cfg(test)]
pub(crate) mod fake_cloud {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Copy, Debug)]
    pub enum Change {
        FolderLocalOnly,
        MovedToLocalOnly,
        Trashed,
        CardUnreadable,
    }

    pub const CHANGES: [Change; 4] = [
        Change::FolderLocalOnly,
        Change::MovedToLocalOnly,
        Change::Trashed,
        Change::CardUnreadable,
    ];

    pub fn folder(vault: &Vault, title: &str, allow_cloud: bool) -> FolderRef {
        vault
            .create_folder(NewFolder {
                title: title.into(),
                allow_cloud,
                instructions: String::new(),
            })
            .unwrap()
            .id
    }

    pub fn apply(vault: &Vault, change: Change, call: CallId, folder_of_call: &FolderRef) {
        let FolderRef::User(folder_id) = folder_of_call else {
            panic!("the call needs a folder of its own");
        };
        match change {
            Change::FolderLocalOnly => {
                let patch = lowk_store::FolderPatch {
                    allow_cloud: Some(false),
                    ..Default::default()
                };
                vault.update_folder(folder_id, patch).unwrap();
            }
            Change::MovedToLocalOnly => {
                let to = folder(vault, "Private", false);
                vault.move_call(&call, &to).unwrap();
            }
            Change::Trashed => vault.delete(&call).unwrap(),
            Change::CardUnreadable => {
                let dir = vault
                    .folders()
                    .unwrap()
                    .into_iter()
                    .find(|f| f.id == *folder_of_call);
                let card = vault
                    .root()
                    .join(dir.unwrap().path)
                    .join(lowk_store::vault::FOLDER_FILE);
                std::fs::write(card, [0xff, 0xfe]).unwrap();
            }
        }
    }

    pub fn serve(
        status: u16,
        body: &'static str,
        on_first: impl FnOnce() + Send + 'static,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        std::thread::spawn(move || {
            let mut on_first = Some(on_first);
            for stream in listener.incoming() {
                let mut r = BufReader::new(stream.unwrap());
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut sink = vec![0; len];
                r.read_exact(&mut sink).unwrap();
                seen.fetch_add(1, Ordering::SeqCst);
                if let Some(f) = on_first.take() {
                    f();
                }
                let _ = write!(
                    r.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, hits)
    }
}

#[cfg(test)]
mod busy_tests {
    use super::*;
    use lowk_types::test_support::CollectEventSink;

    #[test]
    fn summary_readable_text_and_import_each_count_as_busy() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        let env = Env {
            settings,
            sink: Arc::new(CollectEventSink::default()),
            keys: Arc::new(StaticKey(None)),
            models: ModelStore::new(dir.path().join("models")),
            embed_worker: None,
        };
        let svc = Services::start(env, Vault::open(&dir.path().join("vault")).unwrap()).unwrap();
        let id = Ulid::new();
        let _one = crate::updater::HOLDING.lock();
        assert!(!svc.busy());
        assert!(!crate::updater::background_busy(Some(&svc)));
        svc.summaries.lock().insert(id, Arc::default());
        assert!(svc.busy(), "summary");
        svc.summaries.lock().clear();
        svc.readable_runs.lock().insert(id, Arc::default());
        assert!(svc.busy(), "readable text");
        svc.readable_runs.lock().clear();
        svc.ingest.hold_for_test(id);
        assert!(svc.busy(), "document import");
        assert!(crate::updater::background_busy(Some(&svc)), "the updater sees it");
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use lowk_types::test_support::CollectEventSink;

    #[cfg(unix)]
    #[test]
    fn an_index_that_cannot_be_read_now_is_kept_and_a_damaged_one_is_rebuilt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(&dir.path().join("vault")).unwrap();
        let p = index_path(&vault);
        drop(open_index(&vault).unwrap());
        let mode = |m| std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        let opened = open_index(&vault).map(|_| ());
        assert!(p.exists(), "an index that was only unreadable is gone");
        mode(0o644);
        assert!(opened.is_err(), "{opened:?}");

        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
        }
        std::fs::write(&p, "not a database at all, ".repeat(200)).unwrap();
        open_index(&vault).unwrap();
    }

    #[test]
    fn an_index_this_sqlite_can_never_open_is_rebuilt() {
        let header = |at: usize, bytes: &[u8]| {
            let dir = tempfile::tempdir().unwrap();
            let vault = Vault::open(&dir.path().join("vault")).unwrap();
            let p = index_path(&vault);
            drop(open_index(&vault).unwrap());
            let mut file = std::fs::read(&p).unwrap();
            file[at..at + bytes.len()].copy_from_slice(bytes);
            std::fs::write(&p, file).unwrap();
            for suffix in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
            }
            open_index(&vault).map(|_| ())
        };
        header(44, &[0, 0, 0, 9]).expect("a newer schema format");
        header(100, &[0xff; 100]).expect("a torn first page");
    }

    #[test]
    fn services_that_failed_to_start_are_tried_again_later_and_say_why_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(&dir.path().join("vault")).unwrap();
        let settings = Arc::new(lowk_store::FileSettingsStore::open(dir.path()).unwrap());
        let env = Env {
            settings,
            sink: Arc::new(CollectEventSink::default()),
            keys: Arc::new(StaticKey(None)),
            models: ModelStore::new(dir.path().join("models")),
            embed_worker: None,
        };
        let in_the_way = index_path(&vault);
        let _ = std::fs::remove_file(&in_the_way);
        std::fs::create_dir_all(&in_the_way).unwrap();
        let (slot, index_slot) = (RwLock::new(None), RwLock::new(None));

        let patient = Startup::new(Duration::from_secs(600));
        let why = patient
            .start(&slot, &index_slot, &env, &vault)
            .map(|_| ())
            .unwrap_err();
        assert_ne!(why.code, ErrorCode::VaultNotOpen);
        std::fs::remove_dir(&in_the_way).unwrap();
        let again = patient
            .start(&slot, &index_slot, &env, &vault)
            .map(|_| ())
            .unwrap_err();
        assert_eq!(again, why, "a call right after a failure does not try again");

        std::fs::create_dir_all(&in_the_way).unwrap();
        let soon = Startup::new(Duration::ZERO);
        assert!(soon.start(&slot, &index_slot, &env, &vault).is_err());
        std::fs::remove_dir(&in_the_way).unwrap();
        let svc = soon.start(&slot, &index_slot, &env, &vault).unwrap();
        assert!(index_slot.read().is_some(), "hints and the search see the index");
        let same = soon.start(&slot, &index_slot, &env, &vault).unwrap();
        assert!(Arc::ptr_eq(&svc, &same), "started once");
    }
}
