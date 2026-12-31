use crate::replay::DemoPace;
use lowk_audio::{AudioBackend, NoopAudioBackend};
use lowk_stt::{Corrector, EngineRegistry, FakeEngineFactory};
use lowk_types::{
    CallEntry, CallId, CallMeta, ContextPack, FolderRef, Frame16k, LlmUsage, MainThread, MicPreset, NewCall,
    QaId, QueuedImage, RefKind, Result, Retriever, SentImage, SessionClock, SettingsStore, SourceRef,
    TranscriptLine, Ulid,
};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub trait CallRecorder: Send {
    fn push(&mut self, e: CallEntry) -> Result<()>;
    fn heartbeat(&mut self, _offset_s: u32) -> Result<()> {
        Ok(())
    }
    fn materialize(&mut self) -> Result<()>;
    fn finish(self: Box<Self>) -> Result<Option<CallMeta>>;
    fn discard(self: Box<Self>) {
        let _ = self.finish();
    }
    fn keep_audio(&mut self, _clock: SessionClock) -> Option<AudioTap> {
        None
    }
    fn save_image(&mut self, _name: &str, _bytes: &[u8]) -> Result<String> {
        Err(lowk_types::AppError::new(lowk_types::ErrorCode::Unsupported))
    }
}

pub type AudioTap = Arc<dyn Fn(&Frame16k) + Send + Sync>;

pub trait CallStore: Send + Sync {
    fn begin_call(&self, new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)>;
    fn folder_allows_cloud(&self, folder: &FolderRef) -> Option<bool>;
}

#[derive(Default)]
pub struct NullCallStore;
struct NullRecorder;
impl CallRecorder for NullRecorder {
    fn push(&mut self, _e: CallEntry) -> Result<()> {
        Ok(())
    }
    fn materialize(&mut self) -> Result<()> {
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<Option<CallMeta>> {
        Ok(None)
    }
}
impl CallStore for NullCallStore {
    fn begin_call(&self, _new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
        Ok((Ulid::new(), Box::new(NullRecorder)))
    }
    fn folder_allows_cloud(&self, _folder: &FolderRef) -> Option<bool> {
        Some(true)
    }
}

#[derive(Default)]
pub struct MemCallStore {
    pub calls: Mutex<Vec<NewCall>>,
    pub entries: Arc<Mutex<Vec<CallEntry>>>,
    pub materializations: Arc<Mutex<u32>>,
    pub finished: Arc<Mutex<u32>>,
    pub discarded: Arc<Mutex<u32>>,
    pub kept_frames: Arc<Mutex<Vec<(lowk_types::Stream, u64)>>>,
    pub images: Arc<Mutex<Vec<(String, usize)>>>,
    pub heartbeats: Arc<Mutex<Vec<u32>>>,
    pub local_only: Mutex<Vec<FolderRef>>,
    pub unreadable: Mutex<Vec<FolderRef>>,
}
struct MemRecorder {
    entries: Arc<Mutex<Vec<CallEntry>>>,
    mats: Arc<Mutex<u32>>,
    finished: Arc<Mutex<u32>>,
    discarded: Arc<Mutex<u32>>,
    kept: Arc<Mutex<Vec<(lowk_types::Stream, u64)>>>,
    images: Arc<Mutex<Vec<(String, usize)>>>,
    heartbeats: Arc<Mutex<Vec<u32>>>,
}
impl CallRecorder for MemRecorder {
    fn save_image(&mut self, name: &str, bytes: &[u8]) -> Result<String> {
        self.images.lock().unwrap().push((name.to_string(), bytes.len()));
        Ok(format!("mem.assets/{name}"))
    }
    fn push(&mut self, e: CallEntry) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        if let CallEntry::Final { event } = &e {
            if let Some(existing) = entries.iter_mut().find(|old| {
                matches!(old,
                CallEntry::Final { event: prev } if prev.stream == event.stream && prev.utt == event.utt)
            }) {
                *existing = e;
                return Ok(());
            }
        }
        entries.push(e);
        Ok(())
    }
    fn materialize(&mut self) -> Result<()> {
        *self.mats.lock().unwrap() += 1;
        Ok(())
    }
    fn heartbeat(&mut self, offset_s: u32) -> Result<()> {
        self.heartbeats.lock().unwrap().push(offset_s);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<Option<CallMeta>> {
        *self.finished.lock().unwrap() += 1;
        Ok(None)
    }
    fn discard(self: Box<Self>) {
        *self.discarded.lock().unwrap() += 1;
    }
    fn keep_audio(&mut self, _clock: SessionClock) -> Option<AudioTap> {
        let kept = self.kept.clone();
        Some(Arc::new(move |f: &Frame16k| {
            kept.lock().unwrap().push((f.stream, f.t_mono_ns))
        }))
    }
}
impl CallStore for MemCallStore {
    fn folder_allows_cloud(&self, folder: &FolderRef) -> Option<bool> {
        if self.unreadable.lock().unwrap().contains(folder) {
            return None;
        }
        Some(!self.local_only.lock().unwrap().contains(folder))
    }
    fn begin_call(&self, new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
        self.calls.lock().unwrap().push(new);
        Ok((
            Ulid::new(),
            Box::new(MemRecorder {
                entries: self.entries.clone(),
                mats: self.materializations.clone(),
                finished: self.finished.clone(),
                discarded: self.discarded.clone(),
                kept: self.kept_frames.clone(),
                images: self.images.clone(),
                heartbeats: self.heartbeats.clone(),
            }),
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AskPhases {
    pub asked_at: Option<Instant>,
    pub preflight_ms: u64,
    pub shots_ms: u64,
    pub retrieval_ms: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Preflight {
    pub cloud: bool,
    pub folder_allows_cloud: bool,
}

#[derive(Clone, Debug)]
pub struct HintRequest {
    pub qa_id: QaId,
    pub template_id: String,
    pub question: String,
    pub typed_text: Option<String>,
    pub delta: Vec<TranscriptLine>,
    pub pack: ContextPack,
    pub first_turn: bool,
    pub cite_docs: Vec<(RefKind, Ulid)>,
    pub folder: FolderRef,
    pub folder_allows_cloud: bool,
    pub call: Option<CallId>,
    pub cancelled: Arc<AtomicBool>,
    pub my_answer: Option<String>,
    pub images: Vec<QueuedImage>,
    pub vision_template: bool,
    pub phases: AskPhases,
}

#[derive(Clone, Debug, Default)]
pub struct HintOutcome {
    pub answer: String,
    pub cite_docs: Vec<(RefKind, Ulid)>,
    pub truncated: bool,
    pub usage: Option<LlmUsage>,
    pub images: Vec<SentImage>,
}

pub trait ShotSource: Send + Sync {
    fn peek(&self) -> Vec<QueuedImage>;
    fn capture_if_empty(&self) -> Vec<QueuedImage> {
        vec![]
    }
    fn consume(&self, ids: &[u64]);
    fn clear(&self);
}

#[derive(Default)]
pub struct NoShots;
impl ShotSource for NoShots {
    fn peek(&self) -> Vec<QueuedImage> {
        vec![]
    }
    fn consume(&self, _ids: &[u64]) {}
    fn clear(&self) {}
}

pub trait HintGenerator: Send + Sync {
    fn generate(&self, req: &HintRequest, on_delta: &mut dyn FnMut(&str)) -> Result<String>;
    fn generate_ex(
        &self,
        req: &HintRequest,
        _on_sources: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        let answer = self.generate(req, on_delta)?;
        Ok(HintOutcome {
            answer,
            ..HintOutcome::default()
        })
    }
    fn preflight(&self, _folder: &FolderRef) -> Result<Preflight> {
        Ok(Preflight::default())
    }
    fn model(&self) -> String {
        "stub".into()
    }
    fn sent_ids(
        &self,
        _folder: &FolderRef,
        _folder_allows_cloud: bool,
        _call: Option<CallId>,
        _screenshots: bool,
        _first_turn: bool,
    ) -> Vec<String> {
        vec![]
    }
    fn warm(&self, _folder: &FolderRef) {}
    fn keep_warm(&self, _folder: &FolderRef) {}
    fn presend(&self, _req: &PresendRequest, _commit: &dyn Fn() -> bool) -> Result<bool> {
        Ok(false)
    }
}

#[derive(Clone, Debug)]
pub struct PresendRequest {
    pub call: CallId,
    pub folder: FolderRef,
    pub lines: Vec<TranscriptLine>,
    pub cancelled: Arc<AtomicBool>,
}

pub struct StubHints(pub String);
impl Default for StubHints {
    fn default() -> Self {
        Self("Это подсказка-заглушка: подключите LLM-провайдера.".into())
    }
}
impl HintGenerator for StubHints {
    fn generate(&self, _req: &HintRequest, on_delta: &mut dyn FnMut(&str)) -> Result<String> {
        for w in self.0.split_inclusive(' ') {
            on_delta(w);
        }
        Ok(self.0.clone())
    }
}

pub struct SessionDeps {
    pub main_thread: Arc<dyn MainThread>,
    pub retriever: Arc<dyn Retriever>,
    pub settings: Arc<dyn SettingsStore>,
    pub store: Arc<dyn CallStore>,
    pub audio: Arc<Mutex<dyn AudioBackend>>,
    pub stt: Arc<EngineRegistry>,
    pub corrector: Option<Arc<dyn Corrector>>,
    pub default_engine: Option<String>,
    pub hints: Arc<dyn HintGenerator>,
    pub shots: Arc<dyn ShotSource>,
    pub demo_pace: DemoPace,
    pub record_demo: bool,
    pub folder_mic: Arc<dyn Fn(&FolderRef) -> MicPreset + Send + Sync>,
    pub mic_probe: Arc<dyn lowk_audio::mic_use::MicUseProbe>,
    pub mic_auto: MicAutoCfg,
    pub keep_warm_every: std::time::Duration,
    pub presend_every: std::time::Duration,
    pub lost_stop_unit: std::time::Duration,
    pub presend_max_wait: std::time::Duration,
    pub stuck_after: fn(u32) -> std::time::Duration,
    pub on_stop_step: Arc<dyn Fn(&'static str) + Send + Sync>,
}

pub fn stuck_deadline(backlog_ms: u32) -> std::time::Duration {
    (lowk_stt::sidecar::stop_grace(backlog_ms) + std::time::Duration::from_secs(15))
        .min(std::time::Duration::from_secs(135))
}

#[derive(Clone, Copy, Debug)]
pub struct MicAutoCfg {
    pub poll_ms: u64,
    pub on_after_ms: u64,
    pub off_after_ms: u64,
}

impl Default for MicAutoCfg {
    fn default() -> Self {
        Self {
            poll_ms: 1000,
            on_after_ms: 1000,
            off_after_ms: 3000,
        }
    }
}

impl SessionDeps {
    pub fn new(
        main_thread: Arc<dyn MainThread>,
        retriever: Arc<dyn Retriever>,
        settings: Arc<dyn SettingsStore>,
    ) -> Self {
        let mut reg = EngineRegistry::default();
        reg.register(Box::new(FakeEngineFactory));
        Self {
            main_thread,
            retriever,
            settings,
            store: Arc::new(NullCallStore),
            audio: Arc::new(Mutex::new(NoopAudioBackend)),
            stt: Arc::new(reg),
            corrector: None,
            default_engine: None,
            hints: Arc::new(StubHints::default()),
            shots: Arc::new(NoShots),
            demo_pace: DemoPace::Realtime(1.0),
            record_demo: false,
            folder_mic: Arc::new(|_| MicPreset::Inherit),
            mic_probe: Arc::new(lowk_audio::mic_use::NoMicUseProbe),
            mic_auto: MicAutoCfg::default(),
            keep_warm_every: std::time::Duration::from_secs(10),
            presend_every: std::time::Duration::from_secs(120),
            lost_stop_unit: std::time::Duration::from_secs(60),
            presend_max_wait: std::time::Duration::from_secs(15 * 60),
            stuck_after: stuck_deadline,
            on_stop_step: Arc::new(|_| {}),
        }
    }
}
