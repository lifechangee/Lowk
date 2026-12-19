use crate::*;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

/// Runs everything inline on the calling thread.
#[derive(Default, Clone, Copy)]
pub struct InlineMainThread;
impl MainThread for InlineMainThread {
    fn run(&self, f: Box<dyn FnOnce() + Send>) {
        f()
    }
    fn is_main(&self) -> bool {
        true
    }
}

#[derive(Default, Clone, Copy)]
pub struct NoopRetriever;
impl Retriever for NoopRetriever {
    fn retrieve(&self, _q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        Ok(vec![])
    }
}

/// In-memory settings store.
pub struct MemSettingsStore {
    cur: Mutex<Settings>,
    subs: Mutex<Vec<Sender<Settings>>>,
}
impl MemSettingsStore {
    pub fn new(s: Settings) -> Self {
        Self {
            cur: Mutex::new(s),
            subs: Mutex::new(vec![]),
        }
    }
}
impl Default for MemSettingsStore {
    fn default() -> Self {
        Self::new(Settings::default())
    }
}
impl SettingsStore for MemSettingsStore {
    fn get(&self) -> Settings {
        self.cur.lock().unwrap().clone()
    }
    fn patch(&self, p: SettingsPatch) -> Result<Settings> {
        let mut cur = self.cur.lock().unwrap();
        let next = cur.apply_patch(&p)?;
        *cur = next.clone();
        self.subs.lock().unwrap().retain(|s| s.send(next.clone()).is_ok());
        Ok(next)
    }
    fn subscribe(&self) -> Receiver<Settings> {
        let (tx, rx) = channel();
        self.subs.lock().unwrap().push(tx);
        rx
    }
}

#[cfg(any(test, feature = "test-support"))]
mod test_support {
    use super::*;
    use std::sync::Arc;

    #[derive(Default, Clone, Copy)]
    pub struct FixedCursor(pub f64, pub f64);
    impl CursorSource for FixedCursor {
        fn position(&self) -> (f64, f64) {
            (self.0, self.1)
        }
    }

    /// Collects STT events and errors (tests).
    #[derive(Default)]
    pub struct CollectSttSink {
        pub events: Mutex<Vec<SttEvent>>,
        pub errors: Mutex<Vec<SttError>>,
    }
    impl SttSink for CollectSttSink {
        fn emit(&self, ev: SttEvent) {
            self.events.lock().unwrap().push(ev)
        }
        fn error(&self, e: SttError) {
            self.errors.lock().unwrap().push(e)
        }
    }

    /// Collects bus events (tests).
    #[derive(Default)]
    pub struct CollectEventSink(pub Mutex<Vec<AppEvent>>);
    impl EventSink for CollectEventSink {
        fn emit(&self, ev: AppEvent) {
            self.0.lock().unwrap().push(ev)
        }
    }

    pub fn arc_sink() -> Arc<CollectSttSink> {
        Arc::new(CollectSttSink::default())
    }

    /// Source label used by the fake retriever and search.
    pub fn fake_source(kind: RefKind, title: &str) -> SourceRef {
        SourceRef {
            kind,
            id: Ulid::new(),
            folder: FolderRef::Unsorted,
            title: title.into(),
            at_s: matches!(kind, RefKind::Call).then_some(765),
            page: matches!(kind, RefKind::Doc).then_some(12),
            heading_path: vec![],
            chunk_id: None,
            pinned: false,
            cite: None,
        }
    }

    /// Retriever that returns one instructions chunk, one pinned doc and one relevant chunk, so the
    /// Ask flow and the sources UI can be exercised.
    #[derive(Default, Clone, Copy)]
    pub struct FakeRetriever;
    impl Retriever for FakeRetriever {
        fn retrieve(&self, _q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
            Ok(vec![chunk(
                ChunkKind::Doc,
                "Spec.pdf",
                "EBITDA is earnings before interest, taxes, depreciation.",
                false,
            )])
        }
        fn retrieve_pack(&self, q: &RetrievalQuery) -> Result<ContextPack> {
            Ok(ContextPack {
                instructions: q.include_folder_context.then(|| {
                    chunk(
                        ChunkKind::Doc,
                        "Instructions",
                        "Client is a fintech; answer formally.",
                        false,
                    )
                }),
                pinned: if q.include_folder_context {
                    vec![chunk(
                        ChunkKind::Doc,
                        "Glossary.md",
                        "ARR: annual recurring revenue.",
                        true,
                    )]
                } else {
                    vec![]
                },
                relevant: self.retrieve(q)?,
                withheld: 0,
                pinned_dropped: 0,
            })
        }
    }
    fn chunk(kind: ChunkKind, title: &str, text: &str, pinned: bool) -> ContextChunk {
        let mut source_ref = fake_source(
            if kind == ChunkKind::Speech {
                RefKind::Call
            } else {
                RefKind::Doc
            },
            title,
        );
        source_ref.pinned = pinned;
        ContextChunk {
            id: format!("fake:{title}"),
            kind,
            text: text.into(),
            source: title.into(),
            heading_path: vec![],
            page: source_ref.page,
            score: 1.0,
            source_ref,
            pinned,
            tokens: (text.len() / 4) as u32,
        }
    }
}
#[cfg(any(test, feature = "test-support"))]
pub use test_support::*;
