use crate::call_codec::{self, Block, CallDoc, CallFm, ImageBlock, Part, QaBlock, Speaker};
use crate::fm;
use crate::util::*;
use crate::vault::{Vault, VaultInner, CALLS_SUBDIR};
use lowk_types::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MERGE_GAP_S: u32 = 2;
const MAX_TURN_S: u32 = 15;
type FinalPieces = Vec<(u32, Speaker, String)>;

pub(crate) fn segment(text: &str, at: u32, end: u32) -> Vec<(String, u32)> {
    let span = end.saturating_sub(at);
    if span <= MAX_TURN_S {
        return vec![(text.to_string(), at)];
    }
    let mut sentences: Vec<String> = vec![];
    let mut cur = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        cur.push(c);
        if matches!(c, '.' | '?' | '!' | '…') && it.peek().is_none_or(|n| n.is_whitespace()) {
            sentences.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    if !cur.trim().is_empty() {
        sentences.push(cur.trim().to_string());
    }
    let groups = span.div_ceil(MAX_TURN_S).max(1) as usize;
    let total: usize = sentences
        .iter()
        .map(|x| x.chars().count() + 1)
        .sum::<usize>()
        .max(1);
    let per = total / groups + 1;
    let (mut out, mut acc, mut used, mut start_chars) = (vec![], String::new(), 0usize, 0usize);
    for sn in sentences {
        if acc.is_empty() {
            start_chars = used;
        }
        used += sn.chars().count() + 1;
        if !acc.is_empty() {
            acc.push(' ');
        }
        acc.push_str(&sn);
        if used - start_chars >= per {
            let t = at + (span as u64 * start_chars as u64 / total as u64) as u32;
            out.push((std::mem::take(&mut acc), t));
        }
    }
    if !acc.is_empty() {
        let t = at + (span as u64 * start_chars as u64 / total as u64) as u32;
        out.push((acc, t));
    }
    if out.is_empty() {
        out.push((text.to_string(), at));
    }
    out
}
const SYNC_EVERY: Duration = Duration::from_secs(2);
const MATERIALIZE_EVERY: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Line {
    Begin {
        id: Ulid,
        new: NewCall,
        clock: SessionClock,
        rel: String,
        folder_title: String,
    },
    Entry {
        e: CallEntry,
    },
    Heartbeat {
        offset_s: u32,
    },
    End {
        ended: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriterNotice {
    ExternalEditMerged,
}

pub(crate) struct Model {
    pub doc: CallDoc,
    clock: SessionClock,
    last_end: u32,
    last_at: u32,
    langs: BTreeSet<String>,
    finals: HashMap<(Stream, UttId), FinalPieces>,
}

impl Model {
    fn new(id: Ulid, m: &NewCall, clock: SessionClock, folder_title: &str) -> Self {
        let mut f = CallFm::new(&id.to_string(), &m.title, &m.started);
        f.folder = folder_title.to_string();
        f.languages = m.languages.clone();
        f.source_me = m.sources.me.clone();
        f.source_system = m.sources.system.clone();
        f.stt_engine = m.stt_engine.clone();
        f.speaker_me = m.speaker_me.clone();
        f.speaker_system = m.speaker_system.clone();
        Self {
            doc: CallDoc::new(f),
            clock,
            last_end: 0,
            last_at: 0,
            langs: m.languages.iter().cloned().collect(),
            finals: HashMap::new(),
        }
    }

    pub(crate) fn apply(&mut self, e: &CallEntry) -> Result<()> {
        match e {
            CallEntry::Final { event } => {
                if event.kind != SttKind::Final || event.text.trim().is_empty() {
                    return Ok(());
                }
                let at = (self.clock.offset_ns(event.t_start_ns) / 1_000_000_000) as u32;
                let end =
                    (self.clock.offset_ns(event.t_audio_end_ns.max(event.t_start_ns)) / 1_000_000_000) as u32;
                let sp = match event.stream {
                    Stream::Me => Speaker::Me,
                    Stream::System => Speaker::System,
                };
                if let Some(l) = &event.lang {
                    if self.langs.insert(l.clone()) {
                        self.doc.fm.languages.push(l.clone());
                    }
                }
                let cleaned = lowk_types::text::clean_speech(&event.text);
                if cleaned.is_empty() {
                    return Ok(());
                }
                let pieces = segment(&cleaned, at, end);
                let key = (event.stream, event.utt);
                if let Some(previous) = self.finals.remove(&key) {
                    let mut rendered = Vec::with_capacity(pieces.len());
                    for (i, (text, at)) in pieces.iter().enumerate() {
                        rendered.push((*at, sp.clone(), text.clone()));
                        let replaced = previous.get(i).is_some_and(|(old_at, old_sp, old_text)| {
                            self.replace_piece(*old_at, old_sp, old_text, text)
                        });
                        if !replaced {
                            self.add_turn(sp.clone(), *at, end, text);
                        }
                    }
                    for (old_at, old_sp, old_text) in previous.iter().skip(pieces.len()) {
                        self.replace_piece(*old_at, old_sp, old_text, "");
                    }
                    self.doc
                        .blocks_mut()
                        .retain(|b| !matches!(b, Block::Turn { text, .. } if text.is_empty()));
                    self.finals.insert(key, rendered);
                    self.last_end = self.last_end.max(end);
                } else {
                    let mut rendered = Vec::with_capacity(pieces.len());
                    for (text, at) in pieces {
                        self.add_turn(sp.clone(), at, end, &text);
                        rendered.push((at, sp.clone(), text));
                    }
                    self.finals.insert(key, rendered);
                }
            }
            CallEntry::Qa {
                id,
                at_s,
                template,
                model,
                range,
                question,
                answer,
                origin,
            } => {
                self.doc.blocks_mut().push(Block::Qa(QaBlock {
                    id: id.to_string(),
                    at_s: *at_s,
                    template: template.clone(),
                    model: model.clone(),
                    range: range.clone(),
                    origin: *origin,
                    extra_attrs: vec![],
                    question: question.clone(),
                    answer: answer.clone(),
                    my_answer: None,
                }));
            }
            CallEntry::Image {
                at_s,
                rel_path,
                source,
                caption,
            } => {
                if source.starts_with("ask:") {
                    if let Some(Block::Image(existing)) = self
                        .doc
                        .blocks_mut()
                        .iter_mut()
                        .find(|b| matches!(b, Block::Image(i) if i.rel_path == *rel_path))
                    {
                        existing.source = source.clone();
                        existing.caption = caption.clone();
                        return Ok(());
                    }
                }
                self.doc.blocks_mut().push(Block::Image(ImageBlock {
                    rel_path: rel_path.clone(),
                    at_s: *at_s,
                    source: source.clone(),
                    caption: caption.clone(),
                    callout: true,
                }));
            }
            CallEntry::Marker { at_s, text } => {
                for s in [
                    lowk_types::Scenario::Listen,
                    lowk_types::Scenario::Assist,
                    lowk_types::Scenario::Run,
                ] {
                    if *text == format!("Сценарий: {}", s.name_ru()) {
                        self.doc.fm.scenario = Some(s);
                    }
                }
                self.doc.blocks_mut().push(Block::Marker {
                    at_s: *at_s,
                    text: text.clone(),
                });
            }
            CallEntry::Pin { at_s, lines } => {
                let text = lines
                    .iter()
                    .filter(|l| !l.text.trim().is_empty())
                    .map(|l| {
                        let who = match l.stream {
                            Stream::Me => &self.doc.fm.speaker_me,
                            Stream::System => &self.doc.fm.speaker_system,
                        };
                        let body = lowk_types::text::clean_speech(&l.text).replace('\n', " ");
                        format!(
                            "[{}] {who}: {body}",
                            lowk_types::fmt_offset(u64::from(l.offset_s))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                self.doc.blocks_mut().push(Block::Pin { at_s: *at_s, text });
            }
            CallEntry::MyAnswer { qa_id, at_s, text } => {
                let id = qa_id.to_string();
                let text = &lowk_types::text::clean_speech(text);
                let q = self.doc.blocks_mut().iter_mut().rev().find_map(|b| match b {
                    Block::Qa(q) if q.id == id => Some(q),
                    _ => None,
                });
                let q = q.ok_or_else(|| err(ErrorCode::NotFound, format!("no Q&A {id}")))?;
                match &mut q.my_answer {
                    Some((_, t)) => {
                        t.push(' ');
                        t.push_str(text);
                    }
                    None => q.my_answer = Some((*at_s, text.to_string())),
                }
            }
        }
        Ok(())
    }

    fn replace_piece(&mut self, old_at: u32, old_sp: &Speaker, old_text: &str, new_text: &str) -> bool {
        let found = self.doc.blocks_mut().iter_mut().rev().find(|b| {
            matches!(b, Block::Turn { at_s, speaker, text } if *at_s <= old_at && speaker == old_sp && text.contains(old_text))
        });
        let Some(Block::Turn { text, .. }) = found else {
            return false;
        };
        *text = text.replacen(old_text, new_text, 1).trim().to_string();
        true
    }

    fn add_turn(&mut self, sp: Speaker, at: u32, end: u32, text: &str) {
        let (last_end, _last_at) = (self.last_end, self.last_at);
        let blocks = self.doc.blocks_mut();
        let block_at = |b: &Block| match b {
            Block::Turn { at_s, .. } => Some(*at_s),
            Block::Qa(q) => Some(q.at_s),
            Block::Image(i) => Some(i.at_s),
            Block::Marker { at_s, .. } | Block::Pin { at_s, .. } => Some(*at_s),
            Block::Raw(_) => None,
        };
        let mut pos = blocks.len();
        while pos > 0 && block_at(&blocks[pos - 1]).is_some_and(|t| t > at) {
            pos -= 1;
        }
        if pos < blocks.len() {
            blocks.insert(
                pos,
                Block::Turn {
                    at_s: at,
                    speaker: sp,
                    text: text.to_string(),
                },
            );
            self.last_end = self.last_end.max(end);
            return;
        }
        if let Some(Block::Turn {
            at_s,
            speaker,
            text: t,
        }) = blocks.last_mut()
        {
            if *speaker == sp
                && at.saturating_sub(last_end) <= MERGE_GAP_S
                && end.saturating_sub(*at_s) <= MAX_TURN_S
                && !t.ends_with(['.', '?', '!', '…'])
            {
                t.push(' ');
                t.push_str(text);
                self.last_end = end.max(last_end);
                return;
            }
        }
        blocks.push(Block::Turn {
            at_s: at,
            speaker: sp,
            text: text.to_string(),
        });
        self.last_end = end;
        self.last_at = at;
    }

    fn last_offset(&self) -> u32 {
        let mut m = self.last_end.max(self.last_at);
        for b in self.doc.blocks() {
            match b {
                Block::Qa(q) => m = m.max(q.at_s).max(q.my_answer.as_ref().map_or(0, |a| a.0)),
                Block::Image(i) => m = m.max(i.at_s),
                _ => {}
            }
        }
        m
    }
}

pub struct CallWriter {
    v: Arc<VaultInner>,
    id: Ulid,
    path: PathBuf,
    folder: FolderRef,
    rel_at_start: String,
    journal_path: PathBuf,
    journal: File,
    m: Model,
    last_sync: Instant,
    last_mat: Instant,
    last_heartbeat: u32,
    unsynced: bool,
    written_hash: Option<String>,
    notice: Option<WriterNotice>,
    done: bool,
}

impl CallWriter {
    pub(crate) fn create(
        v: &Vault,
        id: Ulid,
        new: NewCall,
        clock: SessionClock,
        path: PathBuf,
        folder_title: String,
    ) -> Result<Self> {
        let inner: Arc<VaultInner> = v.arc();
        let rel = rel_string(&inner.root, &path);
        let journal_path = inner.live_dir().join(format!("{id}.jsonl"));
        fs::create_dir_all(inner.live_dir())?;
        let journal = OpenOptions::new().create(true).append(true).open(&journal_path)?;
        let m = Model::new(id, &new, clock, &folder_title);
        let folder = new.folder.clone();
        let mut w = Self {
            v: inner.clone(),
            id,
            path,
            folder,
            rel_at_start: rel.clone(),
            journal_path,
            journal,
            m,
            last_sync: Instant::now(),
            last_mat: Instant::now(),
            last_heartbeat: 0,
            unsynced: false,
            written_hash: None,
            notice: None,
            done: false,
        };
        w.append(&Line::Begin {
            id,
            new,
            clock,
            rel,
            folder_title,
        })?;
        w.sync()?;
        inner.live.lock().insert(id);
        w.write_md()?;
        Ok(w)
    }

    pub fn id(&self) -> Ulid {
        self.id
    }

    pub fn rel_path(&self) -> String {
        rel_string(&self.v.root, &self.path)
    }

    pub fn take_notice(&mut self) -> Option<WriterNotice> {
        self.notice.take()
    }

    fn follow(&mut self) -> Result<()> {
        self.path = self.v.place(
            &self.id,
            &self.path,
            self.written_hash.as_deref(),
            &self.folder,
            &self.rel_at_start,
        )?;
        Ok(())
    }

    fn append(&mut self, l: &Line) -> Result<()> {
        let mut s = serde_json::to_string(l).map_err(|e| err(ErrorCode::Io, e.to_string()))?;
        s.push('\n');
        self.journal.write_all(s.as_bytes())?;
        self.unsynced = true;
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        self.journal.flush()?;
        self.journal.sync_data()?;
        self.unsynced = false;
        self.last_sync = Instant::now();
        Ok(())
    }

    pub fn save_asset(&mut self, name: &str, bytes: &[u8]) -> Result<String> {
        let clean: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.follow()?;
        let stem = self
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| err(ErrorCode::InvalidArgument, "call path"))?
            .to_string();
        let dir = self.path.with_file_name(format!("{stem}.assets"));
        if !dir.is_dir() {
            fs::create_dir(&dir)?;
        }
        fs::write(dir.join(&clean), bytes)?;
        Ok(format!("{stem}.assets/{clean}"))
    }

    pub fn push(&mut self, e: CallEntry) -> Result<()> {
        if let CallEntry::Final { event } = &e {
            if event.kind != SttKind::Final {
                return Ok(());
            }
        }
        self.m.apply(&e)?;
        self.append(&Line::Entry { e })?;
        self.journal.flush()?;
        if self.last_sync.elapsed() >= SYNC_EVERY {
            self.sync()?;
        }
        if self.last_mat.elapsed() >= MATERIALIZE_EVERY {
            if self.unsynced {
                self.sync()?;
            }
            if let Err(e) = self.write_md() {
                tracing::warn!(?e, "call file write failed");
            }
        }
        Ok(())
    }

    pub fn heartbeat(&mut self, offset_s: u32) -> Result<()> {
        if offset_s < self.last_heartbeat.saturating_add(2) {
            return Ok(());
        }
        self.append(&Line::Heartbeat { offset_s })?;
        self.journal.flush()?;
        if self.last_sync.elapsed() >= SYNC_EVERY {
            self.sync()?;
        }
        self.last_heartbeat = offset_s;
        Ok(())
    }

    fn write_md(&mut self) -> Result<()> {
        self.follow()?;
        let pending = self.v.pending_titles.lock().get(&self.id).cloned();
        if let (Some(h), Ok(cur)) = (&self.written_hash, fs::read(&self.path)) {
            let ours = pending.as_ref().is_some_and(|(_, ph)| *ph == hash_bytes(&cur));
            if !ours && hash_bytes(&cur) != *h {
                let ext = call_codec::parse(&String::from_utf8_lossy(&cur));
                if ext.fm.id == self.id.to_string() {
                    let mine = std::mem::take(self.m.doc.blocks_mut());
                    let mut merged = ext;
                    *merged.blocks_mut() = mine;
                    merged.fm.ended = self.m.doc.fm.ended.clone();
                    merged.fm.duration_s = self.m.doc.fm.duration_s;
                    merged.fm.languages = self.m.doc.fm.languages.clone();
                    self.m.doc = merged;
                    self.notice = Some(WriterNotice::ExternalEditMerged);
                }
            }
        }
        if let Some((t, _)) = pending {
            self.m.doc.fm.title = t.clone();
            self.m.doc.heading = t;
        }
        let text = call_codec::render(&self.m.doc);
        write_in_place(&self.path, text.as_bytes())?;
        self.written_hash = Some(hash_bytes(text.as_bytes()));
        self.last_mat = Instant::now();
        Ok(())
    }

    pub fn materialize(&mut self) -> Result<()> {
        if self.unsynced {
            self.sync()?;
        }
        self.write_md()
    }

    fn meta_now(&self) -> Result<CallMeta> {
        self.v
            .rescan_meta(&self.id)
            .ok_or_else(|| err(ErrorCode::NotFound, "finished call not found"))
    }

    pub fn finish(self) -> Result<CallMeta> {
        let ended = now_in_offset_of(&self.m.doc.fm.started);
        self.finish_at(ended)
    }

    pub fn finish_at(mut self, ended: String) -> Result<CallMeta> {
        self.m.doc.fm.duration_s = diff_secs(&self.m.doc.fm.started, &ended).or(Some(0));
        self.m.doc.fm.ended = Some(ended.clone());
        self.materialize()?;
        self.append(&Line::End { ended })?;
        self.done = true;
        self.v.live.lock().remove(&self.id);
        self.v.resync()?;
        let mut name_is_right = true;
        if self.v.pending_titles.lock().contains_key(&self.id) {
            name_is_right = self.v.rename_finished(&self.id)?;
            self.v.resync()?;
        }
        if name_is_right {
            let _ = fs::remove_file(&self.journal_path);
        }
        self.meta_now()
    }
}

impl Drop for CallWriter {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.journal.flush();
            let _ = self.journal.sync_data();
        }
        self.v.live.lock().remove(&self.id);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recoverable {
    pub id: Ulid,
    pub title: String,
    pub started: String,
    pub entries: usize,
}

type JournalRead = (Line, Vec<CallEntry>, Option<String>, Option<u32>);

impl VaultInner {
    fn place(
        &self,
        id: &Ulid,
        last: &Path,
        written: Option<&str>,
        folder: &FolderRef,
        rel_at_start: &str,
    ) -> Result<PathBuf> {
        let ours = |hash: &str| written == Some(hash);
        match fs::read(last) {
            Ok(b) if ours(&hash_bytes(&b)) => return Ok(last.to_path_buf()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Ok(last.to_path_buf()),
            _ => {}
        }
        let mut copies = self.active_copies(id)?;
        if copies.len() > 1 {
            copies.retain(|(_, hash)| ours(hash));
        }
        if let [(path, _)] = copies.as_slice() {
            return Ok(path.clone());
        }
        let home = match folder {
            FolderRef::User(fid) => match self.find_folder(fid) {
                Ok(f) => self.root.join(f.dir),
                Err(e) if e.code != ErrorCode::NotFound => return Err(e),
                Err(_) => {
                    let name = rel_at_start.split('/').next().unwrap_or(rel_at_start);
                    let dir = unique_path(&self.root, name, "");
                    self.create_local_only(&dir)?;
                    dir
                }
            },
            _ => self.root.join(UNSORTED_DIR),
        };
        let calls = home.join(CALLS_SUBDIR);
        fs::create_dir_all(&calls)?;
        let stem = last
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| id.to_string());
        Ok(unique_path(&calls, &stem, "md"))
    }

    pub(crate) fn forget_finished_journal(&self, id: &Ulid) {
        let journal = self.live_dir().join(format!("{id}.jsonl"));
        if matches!(read_journal(&journal), Some((_, _, Some(_), _))) {
            let _ = fs::remove_file(journal);
        }
    }
}

fn read_journal(path: &std::path::Path) -> Option<JournalRead> {
    let f = File::open(path).ok()?;
    let mut begin = None;
    let mut entries = vec![];
    let mut end = None;
    let mut heartbeat: Option<u32> = None;
    for (i, l) in BufReader::new(f).lines().enumerate() {
        let Ok(l) = l else { break };
        let Ok(line) = serde_json::from_str::<Line>(&l) else {
            continue;
        };
        match (i, line) {
            (0, b @ Line::Begin { .. }) => begin = Some(b),
            (_, Line::Entry { e }) => entries.push(e),
            (_, Line::Heartbeat { offset_s }) => {
                heartbeat = Some(heartbeat.unwrap_or_default().max(offset_s));
            }
            (_, Line::End { ended }) => end = Some(ended),
            _ => {}
        }
    }
    Some((begin?, entries, end, heartbeat))
}

impl Vault {
    pub fn recoverable_calls(&self) -> Result<Vec<Recoverable>> {
        let mut out = vec![];
        let Ok(rd) = fs::read_dir(self.live_dir()) else {
            return Ok(out);
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "jsonl") || p.to_string_lossy().ends_with(".chat.jsonl") {
                continue;
            }
            if let Some((Line::Begin { id, new, .. }, entries, None, _)) = read_journal(&p) {
                if !self.live.lock().contains(&id) {
                    out.push(Recoverable {
                        id,
                        title: new.title,
                        started: new.started,
                        entries: entries.len(),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.started.cmp(&b.started));
        Ok(out)
    }

    pub(crate) fn rename_deferred(&self) {
        let Ok(rd) = fs::read_dir(self.live_dir()) else {
            return;
        };
        for p in rd.flatten().map(|e| e.path()) {
            if let Some((Line::Begin { id, rel, .. }, _, Some(_), _)) = read_journal(&p) {
                if self.live.lock().contains(&id) {
                    continue;
                }
                let moved = self.find(&id).is_ok_and(|call| call.rel != rel);
                if moved || self.rename_finished_locked(&id).is_ok() {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }

    pub fn recover_call(&self, id: &Ulid) -> Result<CallMeta> {
        let _g = self.op_lock();
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        let jp = self.live_dir().join(format!("{id}.jsonl"));
        let (begin, entries, _, heartbeat) =
            read_journal(&jp).ok_or_else(|| err(ErrorCode::NotFound, "no journal for call"))?;
        let Line::Begin {
            id: jid,
            new,
            clock,
            rel,
            folder_title,
        } = begin
        else {
            return Err(err(ErrorCode::FormatInvalid, "journal has no header"));
        };
        let mut m = Model::new(jid, &new, clock, &folder_title);
        for e in &entries {
            m.apply(e)?;
        }
        let duration = m.last_offset().max(heartbeat.unwrap_or_default());
        let ended = add_secs(&new.started, duration as u64);
        m.doc.fm.duration_s = Some(duration as u64);
        m.doc.fm.ended = Some(ended);
        let path = self.place(&jid, &self.root.join(&rel), None, &new.folder, &rel)?;
        match read_text_in_use(&path) {
            Ok(cur) => {
                let ext = call_codec::parse(&cur);
                if ext.fm.id == jid.to_string() {
                    let mine = std::mem::take(m.doc.blocks_mut());
                    let (ended, dur, langs) = (
                        m.doc.fm.ended.clone(),
                        m.doc.fm.duration_s,
                        m.doc.fm.languages.clone(),
                    );
                    m.doc = ext;
                    *m.doc.blocks_mut() = mine;
                    m.doc.fm.ended = ended;
                    m.doc.fm.duration_s = dur;
                    m.doc.fm.languages = langs;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        write_in_place(&path, call_codec::render(&m.doc).as_bytes())?;
        fs::remove_file(&jp)?;
        self.resync()?;
        self.rescan_meta(&jid)
            .ok_or_else(|| err(ErrorCode::NotFound, "recovered call not found"))
    }

    pub fn is_recording(&self, id: &Ulid) -> bool {
        self.live.lock().contains(id)
    }

    pub fn reconcile_stale_recordings(&self) -> Result<Vec<Ulid>> {
        Ok(self.reconcile_recordings()?.into_iter().map(|r| r.id).collect())
    }

    pub fn reconcile_recordings(&self) -> Result<Vec<RecoveredCall>> {
        let mut done = vec![];
        let note = |m: &CallMeta| RecoveredCall {
            id: m.id,
            title: m.title.clone(),
            duration_s: m.duration_s.unwrap_or(0),
        };
        for r in self.recoverable_calls()? {
            match self.recover_call(&r.id) {
                Ok(m) => done.push(note(&m)),
                Err(e) => tracing::warn!(?e, "a call could not be recovered"),
            }
        }
        let unfinished = self.recoverable_calls()?;
        for c in self.calls(None)? {
            if c.ended.is_some()
                || self.live.lock().contains(&c.id)
                || unfinished.iter().any(|r| r.id == c.id)
            {
                continue;
            }
            let upd = self.update_call(&c.id, |d| {
                let last = d
                    .blocks()
                    .iter()
                    .map(|b| match b {
                        Block::Turn { at_s, .. } | Block::Marker { at_s, .. } | Block::Pin { at_s, .. } => {
                            *at_s
                        }
                        Block::Qa(q) => q.at_s.max(q.my_answer.as_ref().map_or(0, |a| a.0)),
                        Block::Image(i) => i.at_s,
                        _ => 0,
                    })
                    .max()
                    .unwrap_or(0);
                d.fm.ended = Some(add_secs(&d.fm.started, u64::from(last)));
                d.fm.duration_s = Some(u64::from(last));
            });
            match upd {
                Ok(m) => done.push(note(&m)),
                Err(e) => tracing::warn!(?e, "a call left recording could not be finished"),
            }
        }
        Ok(done)
    }

    pub fn discard_recovery(&self, id: &Ulid) -> Result<()> {
        let jp = self.live_dir().join(format!("{id}.jsonl"));
        if self.live.lock().contains(id) {
            return Err(err(ErrorCode::SessionBusy, "call is being recorded"));
        }
        if jp.exists() {
            fs::remove_file(jp)?;
        }
        Ok(())
    }
}

const _: fn() = || {
    let _ = fm::quote;
    let _ = Part::Other(String::new(), String::new());
};

#[cfg(test)]
mod segment_tests {
    use super::*;

    fn test_call() -> NewCall {
        NewCall {
            title: "Crash recovery".into(),
            folder: FolderRef::Unsorted,
            started: "2026-11-04T13:00:00Z".into(),
            sources: CallSources {
                me: None,
                system: None,
            },
            stt_engine: Some("test".into()),
            languages: vec![],
            speaker_me: "Me".into(),
            speaker_system: "System".into(),
            clock: None,
        }
    }

    #[test]
    fn dropped_writer_recovers_finals_and_duration_from_recent_journal() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create_in(dir.path()).unwrap();
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 1_794_000_000_000,
        };
        let mut writer = vault.begin_call_with_clock(test_call(), clock).unwrap();
        let id = writer.id();
        for (sec, text) in [(1u64, "first final"), (2, "second final"), (5, "third final")] {
            writer
                .push(CallEntry::Final {
                    event: SttEvent {
                        stream: Stream::System,
                        utt: sec,
                        rev: 1,
                        kind: SttKind::Final,
                        text: text.into(),
                        lang: None,
                        lang_src: None,
                        t_start_ns: sec * 1_000_000_000,
                        t_audio_end_ns: sec * 1_000_000_000,
                        t_emit_ns: 0,
                    },
                })
                .unwrap();
            std::thread::sleep(Duration::from_millis(1_050));
        }
        std::thread::sleep(Duration::from_secs(2));
        std::mem::forget(writer);
        drop(vault);
        let vault = Vault::open(dir.path()).unwrap();

        let recovered = vault.recover_call(&id).unwrap();
        let doc = vault.read_call_doc(&id).unwrap();
        let text = doc
            .blocks()
            .iter()
            .filter_map(|b| match b {
                Block::Turn { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains("first final") && text.contains("second final") && text.contains("third final"),
            "{text}"
        );
        assert!(recovered.duration_s.unwrap_or_default().abs_diff(5) <= 2);
    }

    #[test]
    fn a_line_in_the_journal_is_not_reported_lost_when_the_call_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create_in(dir.path()).unwrap();
        let mut writer = vault.begin_call(test_call()).unwrap();
        fs::remove_file(&writer.path).unwrap();
        fs::create_dir_all(writer.path.join("blocker")).unwrap();
        writer.last_mat = Instant::now() - MATERIALIZE_EVERY;
        writer.push(final_event(1, 0, "строка", 1, 2)).unwrap();
        let journal = fs::read_to_string(&writer.journal_path).unwrap();
        assert!(journal.contains("строка"));
    }

    #[test]
    fn a_failed_final_write_leaves_the_journal_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create_in(dir.path()).unwrap();
        let writer = vault.begin_call(test_call()).unwrap();
        let id = writer.id();
        fs::remove_file(&writer.path).unwrap();
        fs::create_dir_all(writer.path.join("blocker")).unwrap();
        assert!(writer.finish_at("2026-11-04T13:05:00Z".into()).is_err());
        let listed: Vec<Ulid> = vault.recoverable_calls().unwrap().iter().map(|r| r.id).collect();
        assert_eq!(listed, vec![id]);
    }

    fn recover_silent_tail(engine: &str) -> u64 {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create_in(dir.path()).unwrap();
        let mut new = test_call();
        new.stt_engine = Some(engine.into());
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 1_794_000_000_000,
        };
        let mut writer = vault.begin_call_with_clock(new, clock).unwrap();
        let id = writer.id();
        writer
            .push(CallEntry::Final {
                event: SttEvent {
                    stream: Stream::System,
                    utt: 1,
                    rev: 0,
                    kind: SttKind::Final,
                    text: "last words".into(),
                    lang: None,
                    lang_src: None,
                    t_start_ns: 1_000_000_000,
                    t_audio_end_ns: 1_000_000_000,
                    t_emit_ns: 1_000_000_000,
                },
            })
            .unwrap();
        for offset in [2, 4, 6] {
            writer.heartbeat(offset).unwrap();
        }
        std::mem::forget(writer);
        drop(vault);
        Vault::open(dir.path())
            .unwrap()
            .recover_call(&id)
            .unwrap()
            .duration_s
            .unwrap()
    }

    #[test]
    fn demo_crash_with_silent_tail_recovers_duration_from_heartbeat() {
        assert!(recover_silent_tail("demo").abs_diff(7) <= 2);
    }

    #[test]
    fn fake_local_engine_crash_with_silent_tail_recovers_duration_from_heartbeat() {
        assert!(recover_silent_tail("fake-local").abs_diff(7) <= 2);
    }

    #[test]
    fn short_final_is_one_segment() {
        assert_eq!(
            segment("Привет. Как дела?", 3, 9),
            vec![("Привет. Как дела?".to_string(), 3)]
        );
    }

    #[test]
    fn long_monologue_is_split_at_sentences_with_increasing_stamps() {
        let t = "Спасибо, что нашёл время. Давай сразу к цифрам. Какой у вас сейчас ARR? А burn rate какой? \
                 Тогда какой runway? Четыре месяца — это мало. Вы уже в раунде? Давай про unit economics. \
                 LTV к CAC какой? А EBITDA когда будет положительной?";
        let segs = segment(t, 100, 145);
        assert!(segs.len() >= 3, "{segs:?}");
        assert!(segs.windows(2).all(|w| w[0].1 < w[1].1));
        assert_eq!(segs[0].1, 100);
        assert!(segs.iter().all(|s| s.0.ends_with(['.', '?', '!'])));
        assert_eq!(segs.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(" "), t);
    }

    fn final_event(utt: u64, rev: u32, text: &str, from_s: u64, to_s: u64) -> CallEntry {
        CallEntry::Final {
            event: SttEvent {
                stream: Stream::System,
                utt,
                rev,
                kind: SttKind::Final,
                text: text.into(),
                lang: None,
                lang_src: None,
                t_start_ns: from_s * 1_000_000_000,
                t_audio_end_ns: to_s * 1_000_000_000,
                t_emit_ns: 0,
            },
        }
    }

    fn turn_texts(m: &Model) -> Vec<String> {
        m.doc
            .blocks()
            .iter()
            .filter_map(|b| match b {
                Block::Turn { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn model() -> Model {
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 1_794_000_000_000,
        };
        Model::new(Ulid::new(), &test_call(), clock, "Unsorted")
    }

    #[test]
    fn correction_of_a_final_merged_into_the_previous_turn_replaces_it() {
        let mut m = model();
        m.apply(&final_event(1, 1, "alpha beta", 1, 3)).unwrap();
        m.apply(&final_event(2, 1, "gamma delta", 4, 6)).unwrap();
        m.apply(&final_event(3, 1, "epsilon zeta", 8, 10)).unwrap();
        assert_eq!(turn_texts(&m), vec!["alpha beta gamma delta epsilon zeta"]);
        m.apply(&final_event(2, 2, "gamma delta fixed", 4, 6)).unwrap();
        m.apply(&final_event(3, 2, "epsilon", 8, 10)).unwrap();
        assert_eq!(turn_texts(&m), vec!["alpha beta gamma delta fixed epsilon"]);
    }

    #[test]
    fn correction_with_fewer_pieces_drops_the_leftover_old_piece() {
        let mut m = model();
        let long = "One two three. Four five six. Seven eight nine. Ten eleven twelve. Thirteen fourteen. Fifteen sixteen.";
        m.apply(&final_event(1, 1, long, 0, 40)).unwrap();
        assert!(turn_texts(&m).len() >= 2);
        m.apply(&final_event(1, 2, "Short.", 0, 40)).unwrap();
        assert_eq!(turn_texts(&m), vec!["Short."]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renamed_during_a_call(v: &Vault) -> CallWriter {
        let clock = SessionClock {
            t0_mono: 0,
            t0_wall_ms: 0,
        };
        let new = NewCall {
            title: "Before".into(),
            folder: FolderRef::Unsorted,
            started: "2026-10-19T10:30:12+03:00".into(),
            sources: CallSources {
                me: None,
                system: None,
            },
            stt_engine: None,
            languages: vec![],
            speaker_me: "Me".into(),
            speaker_system: "Them".into(),
            clock: Some(clock),
        };
        let w = v.begin_call_with_clock(new, clock).unwrap();
        v.rename_call(&w.id(), "After").unwrap();
        w
    }

    fn finish_while_an_export_runs(v: &Vault, w: CallWriter) {
        let shared = v.arc();
        let _export_running = shared.op_lock();
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(w.finish().map(|m| m.title)));
        let title = finished
            .recv_timeout(Duration::from_secs(8))
            .expect("finish waited for the export");
        assert_eq!(title.unwrap(), "After");
    }

    #[test]
    fn finishing_a_renamed_call_does_not_wait_for_an_export() {
        for ending in ["export", "failed export", "restart"] {
            let d = tempfile::tempdir().unwrap();
            let out = tempfile::tempdir().unwrap();
            let v = Vault::open(d.path()).unwrap();
            let w = renamed_during_a_call(&v);
            let id = w.id();
            finish_while_an_export_runs(&v, w);
            let v = match ending {
                "export" => {
                    v.export_vault_zip(&out.path().join("v.zip"), false).unwrap();
                    v
                }
                "failed export" => {
                    let file = out.path().join("file");
                    fs::write(&file, b"x").unwrap();
                    assert!(v.export_vault_zip(&file.join("inside"), false).is_err());
                    v
                }
                _ => {
                    drop(v);
                    Vault::open(d.path()).unwrap()
                }
            };
            let path = v.read_call(&id).unwrap().meta.path;
            assert!(path.ends_with("After.md"), "{ending}: {path}");
        }
    }

    #[test]
    fn an_owed_rename_leaves_a_name_given_by_hand() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let w = renamed_during_a_call(&v);
        let id = w.id();
        finish_while_an_export_runs(&v, w);
        let calls = d.path().join("Unsorted/Calls");
        let old = d.path().join(v.read_call(&id).unwrap().meta.path);
        fs::rename(old, calls.join("Mine.md")).unwrap();
        drop(v);
        let v = Vault::open(d.path()).unwrap();
        let path = v.read_call(&id).unwrap().meta.path;
        assert!(path.ends_with("Mine.md"), "{path}");
    }

    #[test]
    fn a_vault_that_is_gone_during_a_call_is_not_rebuilt() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("disk");
        let v = Vault::open(&root).unwrap();
        let w = renamed_during_a_call(&v);
        fs::rename(&root, d.path().join("unplugged")).unwrap();
        assert!(w.finish().is_err());
        assert!(!root.exists());
    }

    #[test]
    fn deleting_forever_removes_the_owed_journal_of_that_call_only() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let journal = |id: Ulid| d.path().join(format!(".lowk/state/live/{id}.jsonl"));
        let gone = renamed_during_a_call(&v);
        let kept = renamed_during_a_call(&v);
        let unfinished = renamed_during_a_call(&v);
        let (gone_id, kept_id, unfinished_id) = (gone.id(), kept.id(), unfinished.id());
        finish_while_an_export_runs(&v, gone);
        finish_while_an_export_runs(&v, kept);
        drop(unfinished);
        for id in [gone_id, unfinished_id] {
            v.delete(&id).unwrap();
            v.delete_forever(&id).unwrap();
        }
        assert!(!journal(gone_id).exists());
        assert!(journal(kept_id).exists());
        assert!(journal(unfinished_id).exists());
    }

    #[test]
    fn an_owed_rename_never_touches_a_deleted_call() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::open(d.path()).unwrap();
        let w = renamed_during_a_call(&v);
        let id = w.id();
        finish_while_an_export_runs(&v, w);
        v.delete(&id).unwrap();
        let before = v.read_call(&id).unwrap().meta.path;
        v.arc().rename_finished_locked(&id).unwrap();
        assert_eq!(v.read_call(&id).unwrap().meta.path, before);
    }
}
