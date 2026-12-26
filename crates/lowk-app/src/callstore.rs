use lowk_session::{CallRecorder, CallStore};
use lowk_store::{CallWriter, Vault};
use lowk_types::*;
use parking_lot::RwLock;
use std::sync::Arc;

pub struct VaultCallStore {
    pub vault: Arc<RwLock<Option<Vault>>>,
    pub emitter: Arc<dyn EventSink>,
}

struct Recorder {
    w: CallWriter,
    emitter: Arc<dyn EventSink>,
    vault: Vault,
    folder: FolderRef,
    keeper: Option<Arc<lowk_store::audio::AudioKeeper>>,
}

impl CallRecorder for Recorder {
    fn push(&mut self, e: CallEntry) -> Result<()> {
        self.w.push(e)
    }

    fn heartbeat(&mut self, offset_s: u32) -> Result<()> {
        self.w.heartbeat(offset_s)
    }
    fn materialize(&mut self) -> Result<()> {
        self.w.materialize()
    }
    fn save_image(&mut self, name: &str, bytes: &[u8]) -> Result<String> {
        self.w.save_asset(name, bytes)
    }
    fn keep_audio(&mut self, clock: SessionClock) -> Option<lowk_session::AudioTap> {
        match self.vault.audio_keeper(&self.w.id(), clock.t0_mono) {
            Ok(k) => {
                let k = Arc::new(k);
                self.keeper = Some(k.clone());
                let emitter = self.emitter.clone();
                Some(audio_tap(k, move |notice| {
                    emitter.emit(notice);
                }))
            }
            Err(e) => {
                tracing::warn!(?e, "cannot keep the call audio");
                None
            }
        }
    }
    fn finish(self: Box<Self>) -> Result<Option<CallMeta>> {
        let id = self.w.id();
        let kept = self.keeper.as_ref().is_some_and(|k| k.finish());
        let mut meta = self.w.finish()?;
        if kept {
            match self.vault.update_call(&id, |d| d.fm.audio = "wav".into()) {
                Ok(m) => meta = m,
                Err(e) => tracing::warn!(?e, "cannot mark the call as having audio"),
            }
        }
        if meta.folder != self.folder {
            self.emitter.emit(AppEvent::Notice(ErrorCode::CallFolderGone));
        }
        self.emitter.emit(AppEvent::Store(StoreChange {
            kind: StoreChangeKind::Updated,
            id,
            is_folder: false,
        }));
        Ok(Some(meta))
    }
    fn discard(self: Box<Self>) {
        let (id, vault, emitter) = (self.w.id(), self.vault.clone(), self.emitter.clone());
        let removed = self
            .w
            .finish()
            .and_then(|_| vault.delete(&id))
            .and_then(|()| vault.delete_forever(&id));
        if let Err(e) = removed {
            tracing::warn!(?e, "a call that never started stays in the library");
        }
        emitter.emit(AppEvent::Store(StoreChange {
            kind: StoreChangeKind::Removed,
            id,
            is_folder: false,
        }));
    }
}

fn audio_tap(
    keeper: Arc<lowk_store::audio::AudioKeeper>,
    emit: impl Fn(AppEvent) + Send + Sync + 'static,
) -> lowk_session::AudioTap {
    Arc::new(move |f: &Frame16k| {
        if keeper.write(f).is_some() {
            emit(AppEvent::Notice(ErrorCode::Io));
        }
    })
}

impl CallStore for VaultCallStore {
    fn folder_allows_cloud(&self, folder: &FolderRef) -> Option<bool> {
        match self.vault.read().as_ref() {
            Some(v) => crate::m2::folder_cloud(v, folder),
            None => (*folder == FolderRef::Unsorted).then_some(true),
        }
    }

    fn begin_call(&self, new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
        let vault = self
            .vault
            .read()
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::VaultNotOpen))?;
        let folder = new.folder.clone();
        let w = vault.begin_call(new)?;
        let id = w.id();
        self.emitter.emit(AppEvent::Store(StoreChange {
            kind: StoreChangeKind::Created,
            id,
            is_folder: false,
        }));
        Ok((
            id,
            Box::new(Recorder {
                w,
                emitter: self.emitter.clone(),
                vault,
                folder,
                keeper: None,
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lowk_session::{Session, SessionDeps};
    use lowk_stt::{EngineRegistry, SttConfig, SttEngine, SttEngineFactory};
    use lowk_types::fakes::{InlineMainThread, MemSettingsStore, NoopRetriever};
    use parking_lot::Mutex;

    struct Silent;
    impl EventSink for Silent {
        fn emit(&self, _: AppEvent) {}
    }

    struct CloudSpy(Arc<Mutex<u32>>);
    impl SttEngineFactory for CloudSpy {
        fn descriptor(&self) -> EngineDescriptor {
            EngineDescriptor {
                id: "vendor".into(),
                name: "vendor".into(),
                kind: EngineKind::Cloud,
                languages: vec![],
                streaming: StreamingMode::Native,
                size_mb: 0,
                license: String::new(),
            }
        }
        fn fitness(&self, _: &HwInfo) -> Fitness {
            Fitness::Possible
        }
        fn create(&self, _: Stream) -> Result<Box<dyn SttEngine>> {
            *self.0.lock() += 1;
            Ok(Box::new(Deaf(self.descriptor())))
        }
        fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
            vec![]
        }
    }

    struct Deaf(EngineDescriptor);
    impl SttEngine for Deaf {
        fn descriptor(&self) -> &EngineDescriptor {
            &self.0
        }
        fn start(&mut self, _: &SttConfig, _: Arc<dyn SttSink>) -> Result<()> {
            Ok(())
        }
        fn push(&mut self, _: &Frame16k) -> Result<()> {
            Ok(())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
        fn stop(&mut self) -> Result<()> {
            Ok(())
        }
        fn backlog_ms(&self) -> u32 {
            0
        }
    }

    #[test]
    fn the_folder_card_in_the_vault_keeps_live_sound_out_of_the_cloud() {
        let d = tempfile::tempdir().unwrap();
        let vault = Vault::open(&d.path().join("vault")).unwrap();
        let folder = |title: &str, allow_cloud| {
            vault
                .create_folder(NewFolder {
                    title: title.into(),
                    allow_cloud,
                    instructions: String::new(),
                })
                .unwrap()
        };
        let open = folder("Open", true);
        let private = folder("Private", false);
        let broken = folder("Broken", true);
        std::fs::write(
            d.path().join("vault").join(&broken.path).join("_folder.md"),
            "\u{0}not a card",
        )
        .unwrap();
        let cloud = Arc::new(Mutex::new(0));
        let mut registry = EngineRegistry::default();
        registry.register(Box::new(CloudSpy(cloud.clone())));
        let mut settings = Settings::default();
        settings.stt.engine = "vendor".into();
        let mut deps = SessionDeps::new(
            Arc::new(InlineMainThread),
            Arc::new(NoopRetriever),
            Arc::new(MemSettingsStore::new(settings)),
        );
        deps.stt = Arc::new(registry);
        deps.audio = Arc::new(std::sync::Mutex::new(lowk_audio::FakeAudioBackend::new().0));
        deps.store = Arc::new(VaultCallStore {
            vault: Arc::new(RwLock::new(Some(vault.clone()))),
            emitter: Arc::new(Silent),
        });
        let session = Session::new(deps);
        let start = |folder: &FolderRef| {
            session.start(StartOpts {
                scenario: None,
                title: None,
                folder: Some(folder.clone()),
                system: None,
                mic: None,
                demo: false,
                languages: None,
            })
        };
        for f in [&private, &broken] {
            assert_eq!(start(&f.id).unwrap_err().code, ErrorCode::LocalSpeechNeeded);
        }
        assert_eq!(*cloud.lock(), 0);
        assert_eq!(crate::m2::folder_cloud(&vault, &broken.id), None);
        let call = start(&open.id).unwrap();
        assert_eq!(*cloud.lock(), 2);
        assert_eq!(
            vault.move_call(&call, &private.id).unwrap_err().code,
            ErrorCode::SessionBusy
        );
        let FolderRef::User(open_id) = open.id else {
            panic!("a created folder is a user folder");
        };
        let local_only = crate::commands::vault::FolderUpdate {
            allow_cloud: Some(false),
            ..Default::default()
        };
        crate::commands::vault::save_folder(None, &vault, &session, &open_id, local_only).unwrap();
        assert!(session.state().cloud_cut);
        session.stop().unwrap();

        let card = |allow_cloud| lowk_store::FolderPatch {
            allow_cloud: Some(allow_cloud),
            ..Default::default()
        };
        vault.update_folder(&open_id, card(true)).unwrap();
        start(&open.id).unwrap();
        vault.update_folder(&open_id, card(false)).unwrap();
        let rename = crate::commands::vault::FolderUpdate {
            title: Some("Renamed".into()),
            ..Default::default()
        };
        let refused = crate::commands::vault::save_folder(None, &vault, &session, &open_id, rename);
        assert_eq!(refused.unwrap_err().code, ErrorCode::SessionBusy);
        assert!(session.state().cloud_cut);
        session.stop().unwrap();
    }

    fn answer_matching_the_folder_list(vault: &Vault, folder: &FolderRef) -> Option<bool> {
        let one = crate::m2::folder_cloud(vault, folder);
        let listed = vault
            .folders()
            .ok()
            .and_then(|all| all.into_iter().find(|f| f.id == *folder))
            .map(|f| f.allow_cloud);
        assert_eq!(one, listed);
        one
    }

    fn new_folder(vault: &Vault, title: &str) -> FolderRef {
        vault
            .create_folder(NewFolder {
                title: title.into(),
                allow_cloud: true,
                instructions: String::new(),
            })
            .unwrap()
            .id
    }

    #[test]
    fn asking_about_one_folder_leaves_the_rest_of_the_library_unread() {
        let d = tempfile::tempdir().unwrap();
        let vault = Vault::open(d.path()).unwrap();
        let work = new_folder(&vault, "Work");
        std::fs::create_dir(d.path().join("Neighbour")).unwrap();
        assert_eq!(crate::m2::folder_cloud(&vault, &work), Some(true));
        assert!(!d.path().join("Neighbour").join("_folder.md").exists());
    }

    #[test]
    fn one_folder_answers_like_the_folder_list_after_outside_changes() {
        let d = tempfile::tempdir().unwrap();
        let vault = Vault::open(d.path()).unwrap();
        let work = new_folder(&vault, "Work");
        let card = d.path().join("Work").join("_folder.md");
        let open = std::fs::read_to_string(&card).unwrap();
        let local_only = open.replace("allow_cloud: true", "allow_cloud: false");
        assert_ne!(open, local_only);
        let ask = || answer_matching_the_folder_list(&vault, &work);

        assert_eq!(ask(), Some(true));
        std::fs::write(&card, &local_only).unwrap();
        assert_eq!(ask(), Some(false));
        std::fs::write(&card, "\u{0}not a card").unwrap();
        assert_eq!(ask(), None);
        std::fs::write(&card, &open).unwrap();
        assert_eq!(ask(), Some(true));

        std::fs::rename(d.path().join("Work"), d.path().join("Moved")).unwrap();
        assert_eq!(ask(), Some(true));
        std::fs::create_dir(d.path().join("Work")).unwrap();
        std::fs::write(&card, "---\nallow_cloud: false\n---\n").unwrap();
        assert_eq!(ask(), Some(true));

        std::fs::create_dir(d.path().join("Copy")).unwrap();
        std::fs::write(d.path().join("Copy").join("_folder.md"), &local_only).unwrap();
        vault.rescan().unwrap();
        assert_eq!(ask(), Some(false));

        std::fs::remove_dir_all(d.path().join("Copy")).unwrap();
        std::fs::remove_dir_all(d.path().join("Moved")).unwrap();
        assert_eq!(ask(), None);
    }

    #[test]
    fn a_folder_with_a_broken_card_answers_like_the_folder_list() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("Broken")).unwrap();
        std::fs::write(d.path().join("Broken").join("_folder.md"), "not a card").unwrap();
        let vault = Vault::open(d.path()).unwrap();
        let broken = vault
            .folders()
            .unwrap()
            .into_iter()
            .find(|f| f.path == "Broken")
            .unwrap()
            .id;
        assert_eq!(answer_matching_the_folder_list(&vault, &broken), Some(false));
    }

    #[test]
    fn audio_that_cannot_be_saved_raises_one_notice() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("me.wav")).unwrap();
        let keeper = lowk_store::audio::AudioKeeper::create(d.path().to_path_buf(), 0).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let tap = audio_tap(Arc::new(keeper), move |e| got.lock().push(e));
        let frame = Frame16k {
            stream: Stream::Me,
            t_mono_ns: 0,
            pcm: vec![0.0; 160],
        };
        tap(&frame);
        tap(&frame);
        assert!(matches!(
            seen.lock().as_slice(),
            [AppEvent::Notice(ErrorCode::Io)]
        ));
    }

    #[test]
    fn a_folder_nobody_can_read_is_never_reported_as_allowing_the_cloud() {
        let user = FolderRef::User(Ulid::new());
        let closed = VaultCallStore {
            vault: Arc::new(RwLock::new(None)),
            emitter: Arc::new(Silent),
        };
        assert_eq!(closed.folder_allows_cloud(&user), None);
        assert_eq!(closed.folder_allows_cloud(&FolderRef::Unsorted), Some(true));
        let d = tempfile::tempdir().unwrap();
        let open = VaultCallStore {
            vault: Arc::new(RwLock::new(Some(Vault::open(d.path()).unwrap()))),
            emitter: Arc::new(Silent),
        };
        assert_eq!(open.folder_allows_cloud(&user), None);
        assert_eq!(open.folder_allows_cloud(&FolderRef::Trash), Some(false));
    }
}
