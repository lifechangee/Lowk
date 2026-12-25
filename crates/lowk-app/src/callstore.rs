use lowk_session::{CallRecorder, CallStore};
use lowk_store::{CallWriter, Vault};
use lowk_types::*;
use parking_lot::RwLock;
use std::sync::Arc;

pub struct VaultCallStore {
    pub vault: Arc<RwLock<Option<Vault>>>,
    pub emitter: Arc<crate::emitter::UiEmitter>,
}

struct Recorder {
    w: CallWriter,
    emitter: Arc<crate::emitter::UiEmitter>,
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
                    use lowk_types::EventSink;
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
        use lowk_types::EventSink;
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
        use lowk_types::EventSink;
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
    fn begin_call(&self, new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
        let vault = self
            .vault
            .read()
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::VaultNotOpen))?;
        let folder = new.folder.clone();
        let w = vault.begin_call(new)?;
        let id = w.id();
        use lowk_types::EventSink;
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
    use parking_lot::Mutex;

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
}
