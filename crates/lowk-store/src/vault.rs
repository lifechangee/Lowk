use crate::call_codec::{self, Block, CallDoc, CallFm};
use crate::fm;
use crate::folder_codec::{self, FolderDoc};
use crate::util::*;
use crate::writer::CallWriter;
use lowk_types::*;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub const SERVICE_DIR: &str = ".lowk";
pub const FOLDER_FILE: &str = "_folder.md";
pub(crate) const CALLS_SUBDIR: &str = "Calls";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Call,
    Doc,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashItem {
    pub id: Ulid,
    pub kind: ItemKind,
    pub title: String,
    pub orig_path: String,
    pub deleted_at: String,
    pub names: Vec<String>,
    #[serde(default)]
    pub folder: Option<Ulid>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderPatch {
    pub title: Option<String>,
    pub allow_cloud: Option<bool>,
    pub default_template: Option<Option<String>>,
    pub mic: Option<MicPreset>,
    pub retx: Option<RetxPreset>,
    pub instructions: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct FileRec {
    pub id: Ulid,
    pub kind: ItemKind,
    pub rel: String,
    pub folder: FolderRef,
    pub meta: Option<CallMeta>,
    pub title: String,
    pub hash: String,
    pub deleted: bool,
    pub spoken: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct FolderRec {
    pub fref: FolderRef,
    pub dir: String,
    pub doc: Option<FolderDoc>,
    pub hash: String,
    pub card_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Scan {
    pub folders: Vec<FolderRec>,
    pub files: Vec<FileRec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    rel: String,
    hash: String,
    is_folder: bool,
    deleted: bool,
}

type CacheEntry = (u64, u128, Option<FileRec>);

pub struct VaultInner {
    pub(crate) root: PathBuf,
    op: Mutex<()>,
    cache: Mutex<HashMap<PathBuf, CacheEntry>>,
    known: Mutex<HashMap<Ulid, Known>>,
    pub(crate) live: Arc<Mutex<HashSet<Ulid>>>,
    pub(crate) pending_titles: Mutex<HashMap<Ulid, (String, String)>>,
}

#[derive(Clone)]
pub struct Vault(Arc<VaultInner>);

impl Deref for Vault {
    type Target = VaultInner;
    fn deref(&self) -> &VaultInner {
        &self.0
    }
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vault({})", self.root.display())
    }
}

#[derive(Debug)]
pub struct Call {
    pub meta: CallMeta,
    pub md: String,
}

fn mtime_ns(m: &fs::Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub(crate) fn user_id(folder: &FolderRef) -> Option<Ulid> {
    match folder {
        FolderRef::User(id) => Some(*id),
        _ => None,
    }
}

type LoadedFolder = (Ulid, Option<FolderDoc>, String, Option<std::io::Error>);

fn create_new_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = fs::File::create_new(path)?;
    let res = f.write_all(data).and_then(|()| f.sync_all());
    if res.is_err() {
        drop(f);
        let _ = fs::remove_file(path);
    }
    res
}

fn stand_in_id(dir_name: &str) -> Ulid {
    let mut b = [0u8; 16];
    b.copy_from_slice(&blake3::hash(dir_name.as_bytes()).as_bytes()[..16]);
    Ulid::from_parts(0, u128::from_be_bytes(b))
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn walk_md(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if is_hidden(&name) {
            continue;
        }
        let p = e.path();
        if p.is_dir() {
            if !name.ends_with(".assets") {
                walk_md(&p, out);
            }
        } else if name.ends_with(".md") && name != FOLDER_FILE {
            out.push(p);
        }
    }
}

fn meta_of(doc: &CallDoc, rel: &str, folder: FolderRef, deleted: bool) -> Option<CallMeta> {
    let id: Ulid = doc.fm.id.parse().ok()?;
    let f = &doc.fm;
    Some(CallMeta {
        id,
        title: f.title.clone(),
        folder,
        started: f.started.clone(),
        ended: f.ended.clone(),
        duration_s: f.duration_s,
        languages: f.languages.clone(),
        tags: f.tags.clone(),
        sources: CallSources {
            me: f.source_me.clone(),
            system: f.source_system.clone(),
        },
        stt_engine: f.stt_engine.clone(),
        path: rel.to_string(),
        deleted,
    })
}

impl Vault {
    pub fn open(p: &Path) -> Result<Self> {
        fs::create_dir_all(p)?;
        let root = lowk_types::paths::canonicalize_plain(p).unwrap_or_else(|_| p.to_path_buf());
        for d in [
            root.join(SERVICE_DIR).join("trash"),
            root.join(SERVICE_DIR).join("state").join("live"),
            root.join(UNSORTED_DIR).join(CALLS_SUBDIR),
        ] {
            fs::create_dir_all(d)?;
        }
        let v = Vault(Arc::new(VaultInner {
            root,
            op: Mutex::new(()),
            cache: Mutex::new(HashMap::new()),
            known: Mutex::new(HashMap::new()),
            live: Arc::new(Mutex::new(HashSet::new())),
            pending_titles: Mutex::new(HashMap::new()),
        }));
        v.rename_deferred();
        v.resync()?;
        Ok(v)
    }

    pub fn begin_call(&self, m: NewCall) -> Result<CallWriter> {
        let clock = m.clock.unwrap_or_else(|| SessionClock {
            t0_mono: now_mono_ns(),
            t0_wall_ms: wall_ms(),
        });
        self.begin_call_with_clock(m, clock)
    }

    pub fn begin_call_with_clock(&self, m: NewCall, clock: SessionClock) -> Result<CallWriter> {
        let _g = self.0.op_lock();
        let dir = self.0.folder_dir(&m.folder)?;
        let offset = lowk_types::clock::local_offset_secs().unwrap_or_else(|| {
            crate::util::parse_rfc3339(&m.started).map_or(0, |started| started.offset().whole_seconds())
        });
        let name = format!("{} {}", file_stamp(&m.started, offset), sanitize_name(&m.title));
        let calls_dir = self.0.root.join(&dir).join(CALLS_SUBDIR);
        fs::create_dir_all(&calls_dir)?;
        let path = unique_path(&calls_dir, &name, "md");
        let id = Ulid::new();
        let folder_title = match &m.folder {
            FolderRef::User(fid) => self
                .0
                .find_folder(fid)?
                .doc
                .map(|d| d.title)
                .unwrap_or(dir.clone()),
            _ => dir.clone(),
        };
        let w = CallWriter::create(self, id, m, clock, path, folder_title)?;
        self.0.resync()?;
        Ok(w)
    }

    pub(crate) fn arc(&self) -> Arc<VaultInner> {
        self.0.clone()
    }

    pub fn create_in(p: &Path) -> Result<Self> {
        Self::open(p)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl VaultInner {
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn service(&self) -> PathBuf {
        self.root.join(SERVICE_DIR)
    }
    pub(crate) fn trash_root(&self) -> PathBuf {
        self.root.join(TRASH_DIR)
    }
    pub fn journal_path(&self, id: &Ulid) -> PathBuf {
        self.live_dir().join(format!("{id}.jsonl"))
    }

    pub(crate) fn live_dir(&self) -> PathBuf {
        self.service().join("state").join("live")
    }

    fn read_rec(&self, path: &Path, folder: &FolderRef, deleted: bool, rel: String) -> Option<FileRec> {
        let md = fs::metadata(path).ok()?;
        let (size, mt) = (md.len(), mtime_ns(&md));
        let fresh = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos().saturating_sub(mt) < Duration::from_secs(2).as_nanos())
            .unwrap_or(true);
        if !fresh {
            if let Some((s, m, rec)) = self.cache.lock().get(path) {
                if *s == size && *m == mt {
                    return rec.clone().map(|mut r| {
                        r.rel = rel;
                        r.folder = folder.clone();
                        r.deleted = deleted;
                        if let Some(m) = &mut r.meta {
                            m.path = r.rel.clone();
                            m.folder = folder.clone();
                            m.deleted = deleted;
                        }
                        r
                    });
                }
            }
        }
        let bytes = read_in_use(path).ok()?;
        let hash = hash_bytes(&bytes);
        let text = fm::normalize_eol(&String::from_utf8_lossy(&bytes));
        let (front, _) = fm::split(&text);
        let rec = front.and_then(|f| {
            let ty = f.get("type").map(fm::scalar).unwrap_or_default();
            let id: Ulid = f.get("id").map(fm::scalar)?.parse().ok()?;
            match ty.as_str() {
                "call" => {
                    let doc = call_codec::parse(&text);
                    let meta = meta_of(&doc, &rel, folder.clone(), deleted)?;
                    let spoken = doc
                        .blocks()
                        .iter()
                        .map(|b| match b {
                            Block::Turn { text, .. } | Block::Marker { text, .. } => text.len(),
                            _ => 0,
                        })
                        .sum();
                    Some(FileRec {
                        id,
                        spoken,
                        kind: ItemKind::Call,
                        title: doc.fm.title.clone(),
                        rel: rel.clone(),
                        folder: folder.clone(),
                        meta: Some(meta),
                        hash: hash.clone(),
                        deleted,
                    })
                }
                "doc" => Some(FileRec {
                    id,
                    spoken: 0,
                    kind: ItemKind::Doc,
                    title: f.get("title").map(fm::scalar).unwrap_or_default(),
                    rel: rel.clone(),
                    folder: folder.clone(),
                    meta: None,
                    hash: hash.clone(),
                    deleted,
                }),
                _ => None,
            }
        });
        self.cache
            .lock()
            .insert(path.to_path_buf(), (size, mt, rec.clone()));
        rec
    }

    pub(crate) fn scan(&self) -> Result<Scan> {
        let mut sc = Scan::default();
        let mut seen: HashSet<Ulid> = HashSet::new();
        let mut dirs: Vec<_> = fs::read_dir(&self.root)?.flatten().collect();
        dirs.sort_by_key(|e| e.file_name());
        for e in dirs {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_hidden(&name) || !e.path().is_dir() {
                continue;
            }
            let dir = e.path();
            let (fref, doc, hash, card_error) = if name == UNSORTED_DIR {
                (FolderRef::Unsorted, None, String::new(), None)
            } else {
                let (id, doc, hash, card_error) = self.load_or_adopt_folder(&dir, &name)?;
                (FolderRef::User(id), doc, hash, card_error)
            };
            if let FolderRef::User(id) = &fref {
                if !seen.insert(*id) {
                    continue;
                }
            }
            let mut files = vec![];
            walk_md(&dir, &mut files);
            for f in files {
                let rel = rel_string(&self.root, &f);
                if let Some(rec) = self.read_rec(&f, &fref, false, rel) {
                    if seen.insert(rec.id) {
                        sc.files.push(rec);
                    } else if let Some(shown) = sc
                        .files
                        .iter_mut()
                        .find(|f| f.id == rec.id && f.spoken < rec.spoken)
                    {
                        *shown = rec;
                    }
                }
            }
            sc.folders.push(FolderRec {
                fref,
                dir: name,
                doc,
                hash,
                card_error: card_error.map(|e| format!("{:?} os={:?}", e.kind(), e.raw_os_error())),
            });
        }
        let tr = self.trash_root();
        for item in self.trash_items()? {
            let base = tr.join(item.id.to_string());
            let mut files = vec![];
            walk_md(&base, &mut files);
            for f in files {
                let rel = rel_string(&self.root, &f);
                if let Some(rec) = self.read_rec(&f, &FolderRef::Trash, true, rel) {
                    if seen.insert(rec.id) {
                        sc.files.push(rec);
                    }
                }
            }
        }
        Ok(sc)
    }

    pub(crate) fn active_copies(&self, id: &Ulid) -> Result<Vec<(PathBuf, String)>> {
        let mut files = vec![];
        for e in fs::read_dir(&self.root)?.flatten() {
            if !is_hidden(&e.file_name().to_string_lossy()) {
                walk_md(&e.path(), &mut files);
            }
        }
        let id = id.to_string();
        Ok(files
            .into_iter()
            .filter_map(|f| {
                let bytes = read_in_use(&f).ok()?;
                (call_codec::parse(&String::from_utf8_lossy(&bytes)).fm.id == id)
                    .then(|| (f, hash_bytes(&bytes)))
            })
            .collect())
    }

    fn load_or_adopt_folder(&self, dir: &Path, name: &str) -> Result<LoadedFolder> {
        self.load_or_adopt_folder_then(dir, name, || ())
    }

    fn load_or_adopt_folder_then(
        &self,
        dir: &Path,
        name: &str,
        before_write: impl FnOnce(),
    ) -> Result<LoadedFolder> {
        let f = dir.join(FOLDER_FILE);
        let read = read_in_use(&f);
        let mut hash = hash_bytes(read.as_deref().unwrap_or_default());
        let text = read.and_then(|b| String::from_utf8(b).map_err(std::io::Error::other));
        let mut missing = false;
        let mut doc = match text {
            Ok(t) if fm::split(&fm::normalize_eol(&t)).0.is_some() => folder_codec::parse(&t),
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && !dir.join(format!(".{FOLDER_FILE}.icloud")).exists() =>
            {
                missing = true;
                FolderDoc::new("", name)
            }
            other => return Ok((stand_in_id(name), None, hash, other.err())),
        };
        let id = match doc.id.parse::<Ulid>() {
            Ok(id) => id,
            Err(_) => {
                let id = Ulid::new();
                doc.id = id.to_string();
                if doc.title.is_empty() {
                    doc.title = name.to_string();
                }
                let card = folder_codec::render(&doc);
                before_write();
                if !missing {
                    write_in_place(&f, card.as_bytes())?;
                } else if let Err(e) = create_new_file(&f, card.as_bytes()) {
                    return match e.kind() {
                        std::io::ErrorKind::AlreadyExists if read_in_use(&f).is_ok() => {
                            self.load_or_adopt_folder(dir, name)
                        }
                        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::NotFound => {
                            Ok((stand_in_id(name), None, hash, Some(e)))
                        }
                        _ => Err(e.into()),
                    };
                }
                hash = hash_bytes(card.as_bytes());
                id
            }
        };
        Ok((id, Some(doc), hash, None))
    }

    pub(crate) fn resync(&self) -> Result<()> {
        let sc = self.scan()?;
        *self.known.lock() = Self::snapshot(&sc);
        Ok(())
    }

    fn snapshot(sc: &Scan) -> HashMap<Ulid, Known> {
        let mut m = HashMap::new();
        for f in &sc.folders {
            if let FolderRef::User(id) = &f.fref {
                m.insert(
                    *id,
                    Known {
                        rel: f.dir.clone(),
                        hash: f.hash.clone(),
                        is_folder: true,
                        deleted: false,
                    },
                );
            }
        }
        for f in &sc.files {
            m.insert(
                f.id,
                Known {
                    rel: f.rel.clone(),
                    hash: f.hash.clone(),
                    is_folder: false,
                    deleted: f.deleted,
                },
            );
        }
        m
    }

    pub fn rescan(&self) -> Result<Vec<StoreChange>> {
        let _g = self.op.lock();
        if let Err(e) = self.adopt_external_docs_locked() {
            tracing::warn!(%e, "adopting external documents failed");
        }
        let sc = self.scan()?;
        let now = Self::snapshot(&sc);
        let mut known = self.known.lock();
        let mut out = vec![];
        let mut push = |kind, id, is_folder| out.push(StoreChange { kind, id, is_folder });
        for (id, n) in &now {
            match known.get(id) {
                None => push(StoreChangeKind::Created, *id, n.is_folder),
                Some(o) if o.deleted != n.deleted => push(
                    if n.deleted {
                        StoreChangeKind::Trashed
                    } else {
                        StoreChangeKind::Restored
                    },
                    *id,
                    n.is_folder,
                ),
                Some(o) if o.rel != n.rel => push(StoreChangeKind::Moved, *id, n.is_folder),
                Some(o) if o.hash != n.hash => push(StoreChangeKind::Updated, *id, n.is_folder),
                _ => {}
            }
        }
        for (id, o) in known.iter() {
            if !now.contains_key(id) {
                push(StoreChangeKind::Removed, *id, o.is_folder);
            }
        }
        *known = now;
        out.sort_by_key(|c| c.id);
        Ok(out)
    }

    pub(crate) fn find(&self, id: &Ulid) -> Result<FileRec> {
        self.scan()?
            .files
            .into_iter()
            .find(|f| f.id == *id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no item {id}")))
    }

    pub(crate) fn find_folder(&self, id: &Ulid) -> Result<FolderRec> {
        self.scan()?
            .folders
            .into_iter()
            .find(|f| f.fref == FolderRef::User(*id))
            .ok_or_else(|| err(ErrorCode::NotFound, format!("no folder {id}")))
    }

    pub(crate) fn folder_dir(&self, f: &FolderRef) -> Result<String> {
        match f {
            FolderRef::Unsorted => Ok(UNSORTED_DIR.into()),
            FolderRef::Trash => Err(err(
                ErrorCode::InvalidArgument,
                "cannot place items in the trash directly",
            )),
            FolderRef::User(id) => Ok(self.find_folder(id)?.dir),
        }
    }

    pub fn folder_allow_cloud(&self, id: &Ulid) -> Option<bool> {
        let last = self
            .known
            .lock()
            .get(id)
            .filter(|k| k.is_folder)
            .map(|k| k.rel.clone());
        if let Some(name) = last {
            let dir = self.root.join(&name);
            if dir.is_dir() {
                if let Ok((found, doc, ..)) = self.load_or_adopt_folder(&dir, &name) {
                    if found == *id {
                        return Some(doc.is_some_and(|d| d.allow_cloud));
                    }
                }
            }
        }
        let folder = self.find_folder(id).ok()?;
        Some(folder.doc.is_some_and(|d| d.allow_cloud))
    }

    pub fn folders(&self) -> Result<Vec<FolderMeta>> {
        Ok(Self::folder_metas(&self.scan()?))
    }

    fn folder_metas(sc: &Scan) -> Vec<FolderMeta> {
        let count = |r: &FolderRef| {
            sc.files
                .iter()
                .filter(|f| f.kind == ItemKind::Call && f.folder == *r)
                .count() as u32
        };
        let mut out = vec![];
        for f in &sc.folders {
            let (title, tags, allow_cloud, default_template, mic, retx) = match &f.doc {
                Some(d) => (
                    d.title.clone(),
                    d.tags.clone(),
                    d.allow_cloud,
                    d.default_template.clone(),
                    d.mic,
                    d.retx,
                ),
                None => (
                    match f.fref {
                        FolderRef::Unsorted => "Unsorted".into(),
                        _ => f.dir.clone(),
                    },
                    vec![],
                    f.fref == FolderRef::Unsorted,
                    None,
                    MicPreset::Inherit,
                    RetxPreset::Inherit,
                ),
            };
            out.push(FolderMeta {
                id: f.fref.clone(),
                title,
                tags,
                allow_cloud,
                default_template,
                mic,
                retx,
                path: f.dir.clone(),
                call_count: count(&f.fref),
            });
        }
        out.push(FolderMeta {
            id: FolderRef::Trash,
            title: "Trash".into(),
            tags: vec![],
            allow_cloud: false,
            default_template: None,
            mic: MicPreset::Inherit,
            retx: RetxPreset::Inherit,
            path: TRASH_DIR.into(),
            call_count: count(&FolderRef::Trash),
        });
        out
    }

    pub fn create_folder(&self, f: NewFolder) -> Result<FolderMeta> {
        let _g = self.op.lock();
        if f.title.trim().is_empty() {
            return Err(err(ErrorCode::InvalidArgument, "empty folder title"));
        }
        let dir = unique_path(&self.root, &sanitize_name(&f.title), "");
        let id = Ulid::new();
        let mut doc = FolderDoc::new(&id.to_string(), f.title.trim());
        doc.allow_cloud = f.allow_cloud;
        doc.set_instructions(&f.instructions);
        self.make_folder(&dir, folder_codec::render(&doc).as_bytes())?;
        self.resync()?;
        let fid = FolderRef::User(id);
        let sc = self.scan()?;
        Self::folder_metas(&sc)
            .into_iter()
            .find(|m| m.id == fid)
            .ok_or_else(|| {
                let made = dir.file_name().unwrap_or_default().to_string_lossy();
                let seen = match sc.folders.iter().find(|f| f.dir == made) {
                    None => "its directory was not listed".to_string(),
                    Some(FolderRec {
                        card_error: Some(e), ..
                    }) => format!("its card was unreadable: {e}"),
                    Some(FolderRec { doc: None, .. }) => "its card had no front matter".to_string(),
                    Some(_) => "its card was read with another id".to_string(),
                };
                let listed = sc.folders.len();
                err(
                    ErrorCode::Io,
                    format!("created folder not found: {seen}; {listed} listed"),
                )
            })
    }

    pub fn folder_doc(&self, id: &Ulid) -> Result<FolderDoc> {
        self.find_folder(id)?
            .doc
            .ok_or_else(|| err(ErrorCode::NotFound, "no folder card"))
    }

    pub fn update_folder(&self, id: &Ulid, p: FolderPatch) -> Result<FolderMeta> {
        let _g = self.op.lock();
        let rec = self.find_folder(id)?;
        let mut doc = rec
            .doc
            .ok_or_else(|| err(ErrorCode::NotFound, "no folder card"))?;
        let mut dir = self.root.join(&rec.dir);
        let mut retitled = false;
        if let Some(t) = p
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != doc.title)
        {
            {
                let live = self.live.lock();
                if self
                    .scan()?
                    .files
                    .iter()
                    .any(|f| f.folder == FolderRef::User(*id) && live.contains(&f.id))
                {
                    return Err(err(
                        ErrorCode::SessionBusy,
                        "a call is being recorded in this folder",
                    ));
                }
            }
            doc.title = t.to_string();
            retitled = true;
            let want = sanitize_name(&doc.title);
            if want != rec.dir {
                let dst = unique_path(&self.root, &want, "");
                fs::rename(&dir, &dst)?;
                dir = dst;
            }
        }
        if let Some(c) = p.allow_cloud {
            doc.allow_cloud = c;
        }
        if let Some(t) = p.default_template {
            doc.default_template = t;
        }
        if let Some(m) = p.mic {
            doc.mic = m;
        }
        if let Some(m) = p.retx {
            doc.retx = m;
        }
        if let Some(i) = p.instructions {
            doc.set_instructions(&i);
        }
        atomic_write(&dir.join(FOLDER_FILE), folder_codec::render(&doc).as_bytes())?;
        if retitled {
            if let Ok(rd) = fs::read_dir(dir.join(CALLS_SUBDIR)) {
                for e in rd.flatten() {
                    let path = e.path();
                    if path.extension().is_none_or(|x| x != "md") {
                        continue;
                    }
                    let Ok(text) = fs::read_to_string(&path) else {
                        continue;
                    };
                    let mut c = call_codec::parse(&text);
                    if !c.fm.id.is_empty() && c.fm.folder != doc.title {
                        c.fm.folder = doc.title.clone();
                        atomic_write(&path, call_codec::render(&c).as_bytes())?;
                    }
                }
            }
        }
        self.resync()?;
        let fid = FolderRef::User(*id);
        self.folders()?
            .into_iter()
            .find(|m| m.id == fid)
            .ok_or_else(|| err(ErrorCode::NotFound, "folder"))
    }

    pub fn calls(&self, folder: Option<&Ulid>) -> Result<Vec<CallMeta>> {
        match folder {
            Some(id) => self.calls_in(&FolderRef::User(*id)),
            None => Ok(self.scan_calls()?.into_iter().filter(|c| !c.deleted).collect()),
        }
    }

    pub fn calls_with_trash(&self) -> Result<Vec<CallMeta>> {
        Ok(self
            .scan_calls()?
            .into_iter()
            .map(|mut c| {
                c.deleted = c.folder == FolderRef::Trash;
                c
            })
            .collect())
    }

    pub fn calls_in(&self, folder: &FolderRef) -> Result<Vec<CallMeta>> {
        Ok(self
            .scan_calls()?
            .into_iter()
            .filter(|c| c.folder == *folder)
            .collect())
    }

    fn scan_calls(&self) -> Result<Vec<CallMeta>> {
        let mut v: Vec<CallMeta> = self.scan()?.files.into_iter().filter_map(|f| f.meta).collect();
        v.sort_by(|a, b| b.started.cmp(&a.started).then(a.id.cmp(&b.id)));
        Ok(v)
    }

    pub fn read_call(&self, id: &Ulid) -> Result<Call> {
        let rec = self.find(id)?;
        let meta = rec.meta.ok_or_else(|| err(ErrorCode::NotFound, "not a call"))?;
        let md = fs::read_to_string(self.root.join(&rec.rel))?;
        Ok(Call { meta, md })
    }

    pub fn read_call_doc(&self, id: &Ulid) -> Result<CallDoc> {
        Ok(call_codec::parse(&self.read_call(id)?.md))
    }

    pub fn save_md(&self, id: &Ulid, md: &str) -> Result<()> {
        let _g = self.op.lock();
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        let rec = self.find(id)?;
        if rec.deleted {
            return Err(err(ErrorCode::InvalidArgument, "call is in the trash"));
        }
        let doc = call_codec::parse(md);
        if doc.fm.id != id.to_string() {
            return Err(err(ErrorCode::FormatInvalid, "frontmatter id does not match"));
        }
        let path = self.root.join(&rec.rel);
        atomic_write(&path, fm::normalize_eol(md).as_bytes())?;
        self.rename_to_title(&path, &doc.fm)?;
        self.resync()
    }

    pub fn update_call(&self, id: &Ulid, f: impl FnOnce(&mut CallDoc)) -> Result<CallMeta> {
        let _g = self.op.lock();
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        let rec = self.find(id)?;
        let path = self.root.join(&rec.rel);
        let mut doc = call_codec::parse(&fs::read_to_string(&path)?);
        f(&mut doc);
        atomic_write(&path, call_codec::render(&doc).as_bytes())?;
        let path = self.rename_to_title(&path, &doc.fm)?;
        self.resync()?;
        self.find(id).and_then(|r| {
            let _ = path;
            r.meta.ok_or_else(|| err(ErrorCode::NotFound, "call"))
        })
    }

    pub fn rename_call(&self, id: &Ulid, title: &str) -> Result<CallMeta> {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(err(ErrorCode::InvalidArgument, "empty title"));
        }
        if !self.live.lock().contains(id) {
            return self.update_call(id, |d| {
                d.fm.title = title.clone();
                d.heading = title;
            });
        }
        let _g = self.op.lock();
        let rec = self.find(id)?;
        let path = self.root.join(&rec.rel);
        let mut doc = call_codec::parse(&fs::read_to_string(&path)?);
        doc.fm.title = title.clone();
        doc.heading = title.clone();
        let text = call_codec::render(&doc);
        atomic_write(&path, text.as_bytes())?;
        self.pending_titles
            .lock()
            .insert(*id, (title, hash_bytes(text.as_bytes())));
        self.resync()?;
        self.find(id)?
            .meta
            .ok_or_else(|| err(ErrorCode::NotFound, "call"))
    }

    pub(crate) fn rename_finished(&self, id: &Ulid) -> Result<bool> {
        self.pending_titles.lock().remove(id);
        let Some(_g) = self.op.try_lock_for(Duration::from_secs(1)) else {
            return Ok(false);
        };
        self.rename_finished_locked(id)?;
        Ok(true)
    }

    pub(crate) fn rename_finished_locked(&self, id: &Ulid) -> Result<()> {
        let rec = self.find(id)?;
        if rec.deleted {
            return Ok(());
        }
        let path = self.root.join(&rec.rel);
        let doc = call_codec::parse(&fs::read_to_string(&path)?);
        self.rename_to_title(&path, &doc.fm)?;
        Ok(())
    }

    pub fn set_call_summary(&self, id: &Ulid, summary: &str) -> Result<CallMeta> {
        self.update_call(id, |d| d.set_summary(summary))
    }

    pub fn move_call(&self, id: &Ulid, to: &FolderRef) -> Result<CallMeta> {
        if *to == FolderRef::Trash {
            self.delete(id)?;
            return self
                .find(id)?
                .meta
                .ok_or_else(|| err(ErrorCode::NotFound, "call"));
        }
        let _g = self.op.lock();
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        let rec = self.find(id)?;
        if rec.deleted {
            return Err(err(ErrorCode::InvalidArgument, "restore the call first"));
        }
        let dir = self.folder_dir(to)?;
        let title = match to {
            FolderRef::User(fid) => self.find_folder(fid)?.doc.map(|d| d.title).unwrap_or(dir.clone()),
            _ => dir.clone(),
        };
        let src = self.root.join(&rec.rel);
        let calls_dir = self.root.join(&dir).join(CALLS_SUBDIR);
        fs::create_dir_all(&calls_dir)?;
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dst = unique_path(&calls_dir, &stem, "md");
        self.move_with_assets(&src, &dst)?;
        let mut doc = call_codec::parse(&fs::read_to_string(&dst)?);
        doc.fm.folder = title;
        atomic_write(&dst, call_codec::render(&doc).as_bytes())?;
        self.resync()?;
        self.find(id)?
            .meta
            .ok_or_else(|| err(ErrorCode::NotFound, "call"))
    }

    fn move_with_assets(&self, src: &Path, dst: &Path) -> Result<()> {
        let stem = |p: &Path| {
            p.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (os, ns) = (stem(src), stem(dst));
        fs::rename(src, dst)?;
        let old_assets = src.with_file_name(format!("{os}.assets"));
        if old_assets.is_dir() {
            fs::rename(&old_assets, dst.with_file_name(format!("{ns}.assets")))?;
        }
        if os != ns {
            if let Ok(t) = fs::read_to_string(dst) {
                let n = t.replace(&format!("![[{os}.assets/"), &format!("![[{ns}.assets/"));
                if n != t {
                    atomic_write(dst, n.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    fn rename_to_title(&self, path: &Path, f: &CallFm) -> Result<PathBuf> {
        let offset = lowk_types::clock::local_offset_secs().unwrap_or_else(|| {
            parse_rfc3339(&f.started).map_or(0, |started| started.offset().whole_seconds())
        });
        let want = format!(
            "{} {}",
            file_stamp_existing(&f.started, offset),
            sanitize_name(&f.title)
        );
        let cur = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let base = cur.split(" (").next().unwrap_or(&cur);
        if want == cur || want == base {
            return Ok(path.to_path_buf());
        }
        let dst = unique_path(path.parent().unwrap_or(&self.root), &want, "md");
        self.move_with_assets(path, &dst)?;
        Ok(dst)
    }

    pub fn delete(&self, id: &Ulid) -> Result<()> {
        let _g = self.op.lock();
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        let sc = self.scan()?;
        if let Some(f) = sc.files.iter().find(|f| f.id == *id && f.kind == ItemKind::Doc) {
            return if f.deleted {
                Ok(())
            } else {
                self.trash_doc_locked(f)
            };
        }
        let tdir = self.trash_root().join(id.to_string());
        if self
            .trash_items()?
            .iter()
            .any(|i| i.id == *id && tdir.join(&i.names[0]).exists())
        {
            return Err(err(
                ErrorCode::AlreadyExists,
                "another copy of this item is in the trash",
            ));
        }
        let mut folder = None;
        let (kind, title, orig, names, moves): (
            ItemKind,
            String,
            String,
            Vec<String>,
            Vec<(PathBuf, PathBuf)>,
        ) = if let Some(f) = sc.files.iter().find(|f| f.id == *id) {
            if f.deleted {
                return Ok(());
            }
            folder = user_id(&f.folder);
            let src = self.root.join(&f.rel);
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut names = vec![src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()];
            let mut moves = vec![(src.clone(), tdir.join(&names[0]))];
            let assets = src.with_file_name(format!("{stem}.assets"));
            if assets.is_dir() {
                let n = format!("{stem}.assets");
                moves.push((assets, tdir.join(&n)));
                names.push(n);
            }
            (f.kind, f.title.clone(), f.rel.clone(), names, moves)
        } else if let Some(fo) = sc.folders.iter().find(|f| f.fref == FolderRef::User(*id)) {
            {
                let live = self.live.lock();
                if sc
                    .files
                    .iter()
                    .any(|f| f.folder == FolderRef::User(*id) && live.contains(&f.id))
                {
                    return Err(err(
                        ErrorCode::SessionBusy,
                        "a call is being recorded in this folder",
                    ));
                }
            }
            let t = fo
                .doc
                .as_ref()
                .map_or_else(|| fo.dir.clone(), |d| d.title.clone());
            (
                ItemKind::Folder,
                t,
                fo.dir.clone(),
                vec![fo.dir.clone()],
                vec![(self.root.join(&fo.dir), tdir.join(&fo.dir))],
            )
        } else {
            return Err(err(ErrorCode::NotFound, format!("no item {id}")));
        };
        let item = TrashItem {
            id: *id,
            kind,
            title,
            orig_path: orig,
            deleted_at: fmt_rfc3339(::time::OffsetDateTime::now_utc()),
            names,
            folder,
        };
        self.record_then_move(&item, &moves)?;
        self.resync()
    }

    fn record_path(&self, id: &Ulid) -> PathBuf {
        self.trash_root().join(format!("{id}.trash.json"))
    }

    pub(crate) fn record_then_move(&self, item: &TrashItem, moves: &[(PathBuf, PathBuf)]) -> Result<()> {
        let json = serde_json::to_vec_pretty(item).map_err(|e| err(ErrorCode::Io, e.to_string()))?;
        atomic_write(&self.record_path(&item.id), &json)?;
        fs::create_dir_all(self.trash_root().join(item.id.to_string()))?;
        for (i, (from, to)) in moves.iter().enumerate() {
            if let Err(e) = fs::rename(from, to) {
                if i == 0 {
                    fs::remove_file(self.record_path(&item.id))?;
                }
                return Err(e.into());
            }
        }
        Ok(())
    }

    pub(crate) fn forget_record(&self, id: &Ulid) -> Result<()> {
        let _ = fs::remove_dir(self.trash_root().join(id.to_string()));
        fs::remove_file(self.record_path(id))?;
        Ok(())
    }

    pub fn folder_counts(&self, id: &Ulid) -> Result<(u32, u32)> {
        let sc = self.scan()?;
        let f = FolderRef::User(*id);
        let mut n = (0u32, 0u32);
        for r in sc.files.iter().filter(|r| r.folder == f && !r.deleted) {
            match r.kind {
                ItemKind::Call => n.0 += 1,
                ItemKind::Doc => n.1 += 1,
                ItemKind::Folder => {}
            }
        }
        Ok(n)
    }

    pub fn folder_item_ids(&self, id: &Ulid) -> Result<Vec<Ulid>> {
        let sc = self.scan()?;
        let f = FolderRef::User(*id);
        Ok(sc.files.iter().filter(|r| r.folder == f).map(|r| r.id).collect())
    }

    pub fn trashed_folders(&self) -> Result<Vec<TrashedFolder>> {
        let items: Vec<TrashItem> = self
            .trash_items()?
            .into_iter()
            .filter(|i| i.kind == ItemKind::Folder)
            .collect();
        if items.is_empty() {
            return Ok(vec![]);
        }
        let sc = self.scan()?;
        Ok(items
            .into_iter()
            .map(|i| {
                let prefix = format!("{TRASH_DIR}/{}/", i.id);
                let mut t = TrashedFolder {
                    id: i.id,
                    title: i.title.clone(),
                    deleted_at: i.deleted_at.clone(),
                    calls: 0,
                    docs: 0,
                    call_ids: vec![],
                };
                for r in sc.files.iter().filter(|r| r.rel.starts_with(&prefix)) {
                    match r.kind {
                        ItemKind::Call => {
                            t.calls += 1;
                            t.call_ids.push(r.id);
                        }
                        ItemKind::Doc => t.docs += 1,
                        ItemKind::Folder => {}
                    }
                }
                t
            })
            .collect())
    }

    pub fn trash_items(&self) -> Result<Vec<TrashItem>> {
        let mut out = vec![];
        let Ok(rd) = fs::read_dir(self.trash_root()) else {
            return Ok(out);
        };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".trash.json") {
                if let Ok(item) = serde_json::from_slice::<TrashItem>(&fs::read(e.path())?) {
                    out.push(item);
                }
            }
        }
        out.sort_by(|a, b| b.deleted_at.cmp(&a.deleted_at).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn restore(&self, id: &Ulid) -> Result<()> {
        let _g = self.op.lock();
        let item = self
            .trash_items()?
            .into_iter()
            .find(|i| i.id == *id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("{id} is not in the trash")))?;
        if item.kind == ItemKind::Doc {
            return self.restore_doc_locked(&item);
        }
        self.ensure_findable(&item)?;
        let tdir = self.trash_root().join(id.to_string());
        let name = &item.names[0];
        match item.kind {
            ItemKind::Folder => {
                if tdir.join(name).is_dir() {
                    fs::rename(tdir.join(name), unique_path(&self.root, name, ""))?;
                }
            }
            _ => {
                let assets = item.names.get(1).filter(|a| tdir.join(a).is_dir());
                if tdir.join(name).is_file() {
                    let parent = self.restore_dir(&item)?;
                    let stem = name.strip_suffix(".md").unwrap_or(name);
                    let nstem = (1..)
                        .map(|n| match n {
                            1 => stem.to_string(),
                            _ => format!("{stem} ({n})"),
                        })
                        .find(|s| {
                            !parent.join(format!("{s}.md")).exists()
                                && (assets.is_none() || !parent.join(format!("{s}.assets")).exists())
                        })
                        .expect("unbounded range");
                    let dst = parent.join(format!("{nstem}.md"));
                    fs::rename(tdir.join(name), &dst)?;
                    if let Some(a) = assets {
                        fs::rename(tdir.join(a), parent.join(format!("{nstem}.assets")))?;
                    }
                    if nstem != stem {
                        if let Ok(t) = fs::read_to_string(&dst) {
                            let n = t.replace(&format!("![[{stem}.assets/"), &format!("![[{nstem}.assets/"));
                            atomic_write(&dst, n.as_bytes())?;
                        }
                    }
                } else if let Some(a) = assets {
                    let parent = self.restore_dir(&item)?;
                    if !parent.join(a).exists() {
                        fs::rename(tdir.join(a), parent.join(a))?;
                    }
                }
            }
        }
        self.forget_record(id)?;
        self.resync()
    }

    pub(crate) fn ensure_findable(&self, item: &TrashItem) -> Result<()> {
        let tdir = self.trash_root().join(item.id.to_string());
        let first = &item.names[0];
        let sc = self.scan()?;
        let found = if item.kind == ItemKind::Folder {
            tdir.join(first).is_dir() || sc.folders.iter().any(|f| f.fref == FolderRef::User(item.id))
        } else {
            let original = self.root.join(&item.orig_path);
            let home = original.parent().unwrap_or(&self.root);
            let missing = item.names[1..]
                .iter()
                .any(|n| !tdir.join(n).exists() && !home.join(n).exists());
            let stray = fs::read_dir(&tdir).into_iter().flatten().flatten().any(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                !is_hidden(&name) && !item.names.contains(&name)
            });
            (tdir.join(first).is_file() || sc.files.iter().any(|f| f.id == item.id && !f.deleted))
                && !(missing && stray)
        };
        if found {
            return Ok(());
        }
        Err(AppError::new(ErrorCode::TrashFilesMissing).with_param("path", tdir.display()))
    }

    pub(crate) fn restore_dir(&self, item: &TrashItem) -> Result<PathBuf> {
        let mut rel = Path::new(&item.orig_path).components();
        let orig = rel
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .ok_or_else(|| err(ErrorCode::FormatInvalid, "trash record has no path"))?;
        let dir = self
            .root
            .join(self.restore_home(item.folder, &orig)?)
            .join(rel.as_path().parent().unwrap_or(Path::new("")));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn restore_home(&self, folder: Option<Ulid>, orig: &str) -> Result<String> {
        let folders = self.scan()?.folders;
        if let Some(f) = folder.and_then(|id| folders.iter().find(|f| f.fref == FolderRef::User(id))) {
            return Ok(f.dir.clone());
        }
        if orig == UNSORTED_DIR || (folder.is_none() && self.root.join(orig).is_dir()) {
            return Ok(orig.into());
        }
        let mut name = orig.to_string();
        let mut n = 1;
        loop {
            match folders.iter().find(|f| f.dir == name) {
                Some(f) if f.doc.as_ref().is_none_or(|d| !d.allow_cloud) => return Ok(name),
                None if !self.root.join(&name).exists() => break,
                _ => {}
            }
            n += 1;
            name = format!("{orig} ({n})");
        }
        self.create_local_only(&self.root.join(&name))?;
        Ok(name)
    }

    pub(crate) fn create_local_only(&self, dir: &Path) -> Result<()> {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let mut card = FolderDoc::new(&Ulid::new().to_string(), &name);
        card.allow_cloud = false;
        self.make_folder(dir, folder_codec::render(&card).as_bytes())
    }

    pub(crate) fn make_folder(&self, dir: &Path, card: &[u8]) -> Result<()> {
        let stage = self.service().join("tmp").join(format!("folder-{}", Ulid::new()));
        let res = (|| -> Result<()> {
            fs::create_dir_all(stage.join(CALLS_SUBDIR))?;
            atomic_write(&stage.join(FOLDER_FILE), card)?;
            rename_dir(&stage, dir)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_dir_all(&stage);
        }
        res
    }

    pub fn empty_trash(&self) -> Result<usize> {
        let _g = self.op.lock();
        let items = self.trash_items()?;
        for it in &items {
            self.purge_item(it)?;
        }
        self.resync()?;
        Ok(items.len())
    }

    pub fn delete_forever(&self, id: &Ulid) -> Result<()> {
        let _g = self.op.lock();
        let item = self
            .trash_items()?
            .into_iter()
            .find(|i| i.id == *id)
            .ok_or_else(|| err(ErrorCode::NotFound, format!("{id} is not in the trash")))?;
        self.purge_item(&item)?;
        self.resync()
    }

    fn purge_item(&self, it: &TrashItem) -> Result<()> {
        self.purge_item_files(it)?;
        let _ = fs::remove_dir_all(self.trash_root().join(it.id.to_string()));
        fs::remove_file(self.record_path(&it.id))?;
        Ok(())
    }

    fn purge_item_files(&self, it: &TrashItem) -> Result<()> {
        let svc = self.service();
        let mut ids = vec![it.id];
        fn walk(dir: &Path, ids: &mut Vec<Ulid>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, ids);
                } else if p.extension().is_some_and(|x| x == "md") {
                    if let Ok(t) = fs::read_to_string(&p) {
                        let t = crate::fm::normalize_eol(&t);
                        if let (Some(front), _) = crate::fm::split(&t) {
                            if let Some(id) = front
                                .get("id")
                                .and_then(|v| crate::fm::scalar(v).parse::<Ulid>().ok())
                            {
                                ids.push(id);
                            }
                        }
                    }
                }
            }
        }
        if it.kind == ItemKind::Folder {
            walk(&self.trash_root().join(it.id.to_string()), &mut ids);
        }
        let mut kept = vec![];
        for other in self.trash_items()?.into_iter().filter(|i| i.id != it.id) {
            walk(&self.trash_root().join(other.id.to_string()), &mut kept);
        }
        let live: HashSet<Ulid> = self
            .scan()?
            .files
            .iter()
            .filter(|f| !f.deleted)
            .map(|f| f.id)
            .chain(kept)
            .collect();
        for id in ids.into_iter().filter(|id| !live.contains(id)) {
            for d in ["audio", "revisions"] {
                let _ = fs::remove_dir_all(svc.join(d).join(id.to_string()));
            }
            self.forget_finished_journal(&id);
        }
        Ok(())
    }

    pub fn folder_docs(&self, folder: &FolderRef) -> Result<Vec<(Ulid, String, String)>> {
        Ok(self
            .scan()?
            .files
            .into_iter()
            .filter(|f| f.kind == ItemKind::Doc && f.folder == *folder && !f.deleted)
            .map(|f| (f.id, f.title, f.rel))
            .collect())
    }

    pub(crate) fn rescan_meta(&self, id: &Ulid) -> Option<CallMeta> {
        self.find(id).ok().and_then(|r| r.meta)
    }

    pub(crate) fn op_lock(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.op.lock()
    }
}

pub(crate) fn wall_ms() -> i64 {
    (::time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_written_during_adoption_survives() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let dir = d.path().join("Secret");
        fs::create_dir(&dir).unwrap();
        let id = Ulid::new();
        let mut real = FolderDoc::new(&id.to_string(), "Secret");
        real.allow_cloud = false;
        real.set_instructions("keep it here");
        let card = folder_codec::render(&real);

        let (found, doc, ..) = v
            .load_or_adopt_folder_then(&dir, "Secret", || {
                atomic_write(&dir.join(FOLDER_FILE), card.as_bytes()).unwrap();
            })
            .unwrap();

        let doc = doc.unwrap();
        assert_eq!(found, id);
        assert!(!doc.allow_cloud);
        assert_eq!(doc.instructions(), "keep it here");
        assert_eq!(fs::read_to_string(dir.join(FOLDER_FILE)).unwrap(), card);
    }

    #[test]
    fn adoption_does_not_bring_back_a_folder_that_is_gone() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let dir = d.path().join("Old name");
        fs::create_dir(&dir).unwrap();

        let (_, doc, ..) = v
            .load_or_adopt_folder_then(&dir, "Old name", || fs::remove_dir(&dir).unwrap())
            .unwrap();

        assert!(doc.is_none());
        assert!(!dir.exists());
    }

    #[test]
    fn a_scan_never_sees_a_new_folder_without_its_card() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    for f in v.folders().unwrap() {
                        assert!(!matches!(f.id, FolderRef::User(_)) || !f.allow_cloud);
                    }
                }
            });
            let made: Vec<_> = (0..20)
                .map(|n| {
                    v.create_folder(NewFolder {
                        title: format!("Secret {n}"),
                        allow_cloud: false,
                        instructions: "keep it here".into(),
                    })
                })
                .collect();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(made.iter().all(Result::is_ok));
        });
    }
}
