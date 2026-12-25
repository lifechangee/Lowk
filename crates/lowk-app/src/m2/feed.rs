use super::{Job, Services};
use lowk_store::{fm, Vault};
use lowk_types::*;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Weak;
use std::time::Duration;

const DEBOUNCE: Duration = Duration::from_millis(250);

pub(crate) fn spawn(svc: Weak<Services>, rx: Receiver<Job>) {
    std::thread::Builder::new()
        .name("lowk-index-feed".into())
        .spawn(move || loop {
            let Ok(first) = rx.recv() else { return };
            let mut jobs = vec![first];
            loop {
                match rx.recv_timeout(DEBOUNCE) {
                    Ok(j) => {
                        jobs.push(j);
                        if jobs.len() > 20_000 {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            let Some(svc) = svc.upgrade() else { return };
            svc.run_jobs(jobs);
        })
        .expect("spawn index feed");
}

fn folder_key(f: &FolderRef) -> String {
    match f {
        FolderRef::User(id) => id.to_string(),
        FolderRef::Unsorted => SYS_UNSORTED_ID.into(),
        FolderRef::Trash => SYS_TRASH_ID.into(),
    }
}

pub(crate) fn item_hash(i: &IndexItem) -> String {
    let mut h = blake3::Hasher::new();
    for part in [
        format!("{:?}", i.kind),
        i.title.clone(),
        i.tags.join("\u{1f}"),
        i.pinned.to_string(),
        i.deleted.to_string(),
        folder_key(&i.folder),
        i.when.clone().unwrap_or_default(),
    ] {
        h.update(part.as_bytes());
        h.update(&[0]);
    }
    h.update(i.md.as_bytes());
    h.finalize().to_hex().to_string()
}

fn finish(mut i: IndexItem) -> IndexItem {
    i.content_hash = item_hash(&i);
    i
}

pub(crate) fn call_item(vault: &Vault, id: &Ulid) -> Result<IndexItem> {
    let c = vault.read_call(id)?;
    let body = fm::split(&c.md).1.to_string();
    Ok(finish(IndexItem {
        id: c.meta.id,
        kind: IndexItemKind::Call,
        folder: c.meta.folder.clone(),
        title: c.meta.title.clone(),
        tags: c.meta.tags.clone(),
        when: Some(c.meta.started.clone()),
        md: body,
        content_hash: String::new(),
        pinned: false,
        deleted: c.meta.deleted,
    }))
}

pub(crate) fn doc_item(vault: &Vault, d: &Document) -> Option<IndexItem> {
    if !matches!(d.status, IngestStatus::Indexing | IngestStatus::Ready) {
        return None;
    }
    let md = vault.read_doc_md(&d.id).ok()?;
    Some(finish(IndexItem {
        id: d.id,
        kind: IndexItemKind::Doc,
        folder: d.folder.clone(),
        title: d.title.clone(),
        tags: d.tags.clone(),
        when: Some(d.added.clone()),
        md,
        content_hash: String::new(),
        pinned: d.pinned,
        deleted: d.deleted,
    }))
}

pub(crate) fn index_folder(vault: &Vault, f: &FolderMeta) -> IndexFolder {
    let instructions = match &f.id {
        FolderRef::User(u) => vault
            .folder_doc(u)
            .map(|d| d.instructions().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };
    IndexFolder {
        folder: f.id.clone(),
        title: f.title.clone(),
        allow_cloud: f.allow_cloud,
        instructions,
        tags: f.tags.clone(),
    }
}

impl Services {
    pub(crate) fn run_jobs(&self, jobs: Vec<Job>) {
        if jobs.iter().any(|j| matches!(j, Job::Reconcile)) {
            if let Err(e) = self.reconcile() {
                tracing::warn!(?e, "index reconcile failed");
            }
        } else {
            let mut seen = HashSet::new();
            for j in jobs {
                let r = match j {
                    Job::Item(id) if seen.insert((false, id)) => self.index_one(&id),
                    Job::Folder(id) if seen.insert((true, id)) => self.index_folder_one(&id),
                    _ => continue,
                };
                if let Err(e) = r {
                    tracing::warn!(?e, "index update failed");
                }
            }
        }
        self.emit_status();
    }

    fn index_one(&self, id: &Ulid) -> Result<()> {
        use SearchIndex as _;
        if let Ok(d) = self.vault.get_doc(id) {
            if let Some(item) = doc_item(&self.vault, &d) {
                self.index.upsert(&item)?;
                self.doc_indexed(&d);
            }
            return Ok(());
        }
        match call_item(&self.vault, id) {
            Ok(item) => self.index.upsert(&item),
            Err(e) if e.code == ErrorCode::NotFound => self.index.remove(id, true),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn update_folder(&self, id: &Ulid, patch: lowk_store::FolderPatch) -> Result<FolderMeta> {
        let meta = self.vault.update_folder(id, patch)?;
        if let Err(e) = self.index_folder_one(id) {
            tracing::warn!(?e, "index folder row not updated at once");
        }
        Ok(meta)
    }

    pub(crate) fn move_call(&self, id: &Ulid, to: &FolderRef) -> Result<CallMeta> {
        let meta = self.vault.move_call(id, to)?;
        self.index_now(id);
        Ok(meta)
    }

    pub(crate) fn patch_doc(&self, id: &Ulid, patch: &DocPatch) -> Result<Document> {
        let doc = self.vault.patch_doc(id, patch)?;
        self.index_now(id);
        Ok(doc)
    }

    fn index_now(&self, id: &Ulid) {
        if let Err(e) = self.index_one(id) {
            tracing::warn!(?e, "index row not updated at once");
        }
    }

    fn index_folder_one(&self, id: &Ulid) -> Result<()> {
        use SearchIndex as _;
        if let Some(f) = self
            .vault
            .folders()?
            .into_iter()
            .find(|f| f.id == FolderRef::User(*id))
        {
            self.index.upsert_folder(&index_folder(&self.vault, &f))?;
        }
        Ok(())
    }

    fn doc_indexed(&self, d: &Document) {
        if d.status != IngestStatus::Indexing {
            return;
        }
        match self.vault.set_doc_status(&d.id, IngestStatus::Ready, None) {
            Ok(doc) => self.env.emit(AppEvent::Ingest(IngestProgress {
                doc: doc.id,
                folder: doc.folder,
                status: IngestStatus::Ready,
                done: doc.pages.unwrap_or(0),
                total: doc.pages.unwrap_or(0),
                eta_s: None,
                error: None,
            })),
            Err(e) => tracing::warn!(?e, "could not mark the document ready"),
        }
    }

    pub fn reconcile(&self) -> Result<()> {
        use SearchIndex as _;
        let folders = self.vault.folders()?;
        for f in folders.iter().filter(|f| f.id != FolderRef::Trash) {
            self.index.upsert_folder(&index_folder(&self.vault, f))?;
        }
        let known: HashMap<Ulid, String> = self.index.known()?.into_iter().collect();
        let mut seen: HashSet<Ulid> = HashSet::new();
        let mut upserted = 0u32;
        let mut feed_item = |item: IndexItem, svc: &Services| -> Result<()> {
            seen.insert(item.id);
            if known.get(&item.id) != Some(&item.content_hash) {
                svc.index.upsert(&item)?;
                upserted += 1;
            }
            Ok(())
        };
        for f in &folders {
            for c in self.vault.calls_in(&f.id)? {
                match call_item(&self.vault, &c.id) {
                    Ok(item) => feed_item(item, self)?,
                    Err(e) => tracing::warn!(id = %c.id, ?e, "call not indexed"),
                }
            }
            for d in self.vault.list_docs(&f.id)? {
                if let Some(item) = doc_item(&self.vault, &d) {
                    feed_item(item, self)?;
                    self.doc_indexed(&d);
                }
            }
        }
        let gone: Vec<Ulid> = known.keys().filter(|k| !seen.contains(k)).copied().collect();
        for id in &gone {
            self.index.remove(id, true)?;
        }
        tracing::info!(
            upserted,
            removed = gone.len(),
            known = known.len(),
            "index reconciled with the vault"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m2::{Env, StaticKey};
    use lowk_store::{FileSettingsStore, FolderPatch};
    use lowk_types::test_support::CollectEventSink;
    use std::sync::Arc;

    #[test]
    fn a_folder_switched_to_local_only_is_local_only_in_the_index_when_the_call_returns() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let env = Env {
            settings: Arc::new(FileSettingsStore::open(&data).unwrap()),
            sink: Arc::new(CollectEventSink::default()),
            keys: Arc::new(StaticKey(None)),
            models: lowk_platform::download::ModelStore::new(dir.path().join("models")),
            embed_worker: None,
        };
        let svc = Services::start(env, Vault::open(&dir.path().join("vault")).unwrap()).unwrap();
        let folder = svc
            .vault
            .create_folder(NewFolder {
                title: "Client".into(),
                allow_cloud: true,
                instructions: "Answer formally.".into(),
            })
            .unwrap()
            .id;
        let FolderRef::User(id) = folder else {
            panic!("a user folder")
        };
        svc.reconcile().unwrap();
        let withheld = || {
            let ask = RetrievalQuery {
                text: "anything".into(),
                scope: RetrievalScope {
                    folder: Some(id),
                    call: None,
                    all_folders: false,
                },
                budget_tokens: 500,
                exclude: vec![],
                cloud_provider: true,
                pinned_budget_tokens: 500,
                include_folder_context: true,
                include_previous_calls: true,
            };
            svc.index.retrieve_pack(&ask).unwrap().withheld
        };
        assert_eq!(withheld(), 0);
        let patch = FolderPatch {
            allow_cloud: Some(false),
            ..FolderPatch::default()
        };
        svc.update_folder(&id, patch).unwrap();
        assert_eq!(withheld(), 1);
    }

    #[test]
    fn a_call_or_document_moved_to_local_only_is_local_only_in_the_index_when_the_move_returns() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let env = Env {
            settings: Arc::new(FileSettingsStore::open(&data).unwrap()),
            sink: Arc::new(CollectEventSink::default()),
            keys: Arc::new(StaticKey(None)),
            models: lowk_platform::download::ModelStore::new(dir.path().join("models")),
            embed_worker: None,
        };
        let svc = Services::start(env, Vault::open(&dir.path().join("vault")).unwrap()).unwrap();
        let folder = |title: &str, allow_cloud| {
            svc.vault
                .create_folder(NewFolder {
                    title: title.into(),
                    allow_cloud,
                    instructions: String::new(),
                })
                .unwrap()
                .id
        };
        let (open, closed) = (folder("Open", true), folder("Closed", false));
        let src = dir.path().join("price.txt");
        std::fs::write(&src, "price").unwrap();
        let doc = svc
            .vault
            .add_doc(&NewDocument {
                folder: open.clone(),
                source_path: src.display().to_string(),
                title: None,
                pin: true,
                on_duplicate: DupAction::Reject,
            })
            .unwrap()
            .id;
        svc.vault.save_doc_md(&doc, "The price is secret.").unwrap();
        let mut call = svc
            .vault
            .begin_call(NewCall {
                title: "Budget".into(),
                folder: open.clone(),
                started: "2026-10-19T10:30:12+03:00".into(),
                sources: CallSources {
                    me: None,
                    system: None,
                },
                stt_engine: None,
                languages: vec![],
                speaker_me: "Me".into(),
                speaker_system: "Other".into(),
                clock: None,
            })
            .unwrap();
        call.push(CallEntry::Marker {
            at_s: 1,
            text: "quarterly budget".into(),
        })
        .unwrap();
        let call = call.finish_at("2026-10-19T10:31:12+03:00".into()).unwrap().id;
        svc.reconcile().unwrap();
        let FolderRef::User(to) = closed else {
            panic!("a user folder")
        };
        let withheld = |query: &str| {
            let ask = RetrievalQuery {
                text: query.into(),
                scope: RetrievalScope {
                    folder: Some(to),
                    call: None,
                    all_folders: false,
                },
                budget_tokens: 500,
                exclude: vec![],
                cloud_provider: true,
                pinned_budget_tokens: 500,
                include_folder_context: true,
                include_previous_calls: true,
            };
            svc.index.retrieve_pack(&ask).unwrap().withheld
        };
        assert_eq!(withheld("quarterly budget"), 0);
        let patch = DocPatch {
            folder: Some(closed.clone()),
            ..Default::default()
        };
        svc.patch_doc(&doc, &patch).unwrap();
        assert!(withheld("unrelated") > 0, "the document");
        let before = withheld("quarterly budget");
        svc.move_call(&call, &closed).unwrap();
        assert!(withheld("quarterly budget") > before, "the call");
    }
}
