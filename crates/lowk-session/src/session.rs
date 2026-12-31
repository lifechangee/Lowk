use crate::bus::EventBus;
use crate::deps::{AskPhases, CallRecorder, HintRequest, PresendRequest, SessionDeps};
use crate::echo::EchoGuard;
use crate::lazy_engine::LazyEngine;
use crate::qa::{ClosedAnswer, QaOutput, QaTracker};
use crate::replay::{rebase, Pacer, ReplayItem, ReplayKind, ReplaySource};
use crate::transcript::{latest_question, Applied, TranscriptBuf};
use lowk_audio::{AudioEvent, CaptureConfig, CaptureHandle, FrameSink};
use lowk_stt::ring::PcmRing;
use lowk_stt::{CorrectionJob, CorrectionSink, Corrector, SttConfig, SttEngine};
use lowk_types::text::closing_fence;
use lowk_types::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NS_PER_MS: u64 = 1_000_000;
const MATERIALIZE_EVERY_NS: u64 = 20_000_000_000;

pub const PIN_WINDOW_S: u32 = 60;

fn cut_off(mut written: String, lang: UiLanguage) -> String {
    written.truncate(written.trim_end().len());
    if let Some(fence) = closing_fence(&written) {
        written.push('\n');
        written.push_str(&fence);
    }
    written.push_str(match lang {
        UiLanguage::En => "\n\n(answer cut off)",
        _ => "\n\n(ответ оборван)",
    });
    written
}

const UNREADABLE_CHECKS_BEFORE_CUT: u8 = 3;

pub fn mic_marker(on: bool, lang: UiLanguage) -> &'static str {
    match (lang, on) {
        (UiLanguage::En, true) => "Microphone on",
        (UiLanguage::En, false) => "Microphone off",
        (_, true) => "Микрофон включён",
        (_, false) => "Микрофон выключен",
    }
}

fn cut_off_marker(stream: Stream, lang: UiLanguage) -> &'static str {
    match (lang, stream) {
        (UiLanguage::En, Stream::Me) => "The end of what you said is not in the transcript",
        (UiLanguage::En, _) => "The end of what the others said is not in the transcript",
        (_, Stream::Me) => "Конец вашей речи не распознан",
        (_, _) => "Конец речи собеседника не распознан",
    }
}

#[derive(Clone, Copy)]
enum MicReq {
    Mode(MicMode),
    Detected { on: bool, gen: u64 },
}

pub fn phase_allowed(from: SessionPhase, to: SessionPhase) -> bool {
    use SessionPhase::*;
    matches!(
        (from, to),
        (Idle, Starting)
            | (Starting, Recording)
            | (Starting, Idle)
            | (Recording, Paused)
            | (Paused, Recording)
            | (Recording, Stopping)
            | (Paused, Stopping)
            | (Stopping, Idle)
    )
}

mod ai_health;
pub(crate) mod engine_watch;

type SharedEngine = Arc<Mutex<Box<dyn SttEngine>>>;
type Engines = Arc<HashMap<Stream, SharedEngine>>;
type Rings = Arc<HashMap<Stream, Mutex<PcmRing>>>;

const RING_SECONDS: u32 = 90;
const CORRECTION_GRACE: std::time::Duration = std::time::Duration::from_secs(4);

struct Core {
    state: SessionState,
    clock: Option<SessionClock>,
    transcript: TranscriptBuf,
    qa: QaTracker,
    echo: EchoGuard,
    recorder: Option<Box<dyn CallRecorder>>,
    saved_shots: HashMap<u64, String>,
    capture: Option<Box<dyn CaptureHandle>>,
    engines: Option<Engines>,
    cloud_cut: Option<Arc<AtomicBool>>,
    unreadable_checks: u8,
    rings: Option<Rings>,
    corrector: Option<Arc<dyn Corrector>>,
    corr_lang: Option<String>,
    allowed_langs: Vec<String>,
    pending_journal: HashMap<(Stream, UttId), SttEvent>,
    last_diag: Option<SttDiagnostics>,
    threads: Vec<JoinHandle<()>>,
    demo_thread: Option<JoinHandle<()>>,
    llm_cursor: u64,
    ask_prev: Option<u64>,
    ask_gen: u64,
    early_sent: Option<EarlySent>,
    ai: ai_health::AiHealth,
    range_from: MonoNs,
    last_materialize: MonoNs,
    materialize_failing: bool,
    pending_q: HashMap<QaId, String>,
    pending_origin: HashMap<QaId, QaOrigin>,
    held_answers: HashMap<QaId, CallEntry>,
    label_lang: UiLanguage,
    folder: FolderRef,
    cite_docs: Vec<(RefKind, Ulid)>,
    asked: bool,
    last_meta: Option<CallMeta>,
    stt_errors: Vec<SttError>,
    stt_loading: bool,
    mic_target: Option<Target>,
    lost_since: Option<Instant>,
    paused_at: Option<MonoNs>,
    lost_lines: Arc<AtomicBool>,
    cut_off: Vec<Stream>,
}

struct EarlySent {
    from: u64,
    fixed: Vec<u64>,
}

struct QaOutcome<'a> {
    template: &'a str,
    model: &'a str,
    answer: String,
    truncated: bool,
    usage: Option<LlmUsage>,
    images: Vec<SentImage>,
}

impl Core {
    fn new() -> Self {
        Self {
            state: SessionState {
                phase: SessionPhase::Idle,
                scenario: None,
                call: None,
                demo: false,
                mic_on: true,
                mic_mode: MicMode::On,
                mic_auto_unsupported: false,
                mic_issue: None,
                system_issue: None,
                audio_lost: false,
                cloud_cut: false,
                cloud_folder: None,
                auto_stop: None,
                stuck: None,
            },
            clock: None,
            transcript: TranscriptBuf::default(),
            qa: QaTracker::default(),
            echo: EchoGuard::default(),
            recorder: None,
            saved_shots: HashMap::new(),
            capture: None,
            engines: None,
            cloud_cut: None,
            unreadable_checks: 0,
            rings: None,
            corrector: None,
            corr_lang: None,
            allowed_langs: vec![],
            pending_journal: HashMap::new(),
            last_diag: None,
            threads: vec![],
            demo_thread: None,
            llm_cursor: 0,
            ask_prev: None,
            ask_gen: 0,
            early_sent: None,
            ai: Default::default(),
            range_from: 0,
            last_materialize: 0,
            materialize_failing: false,
            pending_q: HashMap::new(),
            pending_origin: HashMap::new(),
            held_answers: HashMap::new(),
            label_lang: UiLanguage::Ru,
            folder: FolderRef::Unsorted,
            cite_docs: vec![],
            asked: false,
            last_meta: None,
            stt_errors: vec![],
            stt_loading: false,
            mic_target: None,
            lost_since: None,
            paused_at: None,
            lost_lines: Arc::default(),
            cut_off: Vec::new(),
        }
    }

    fn begin_stop(&mut self, out: &mut Out) -> Result<()> {
        match self.state.phase {
            SessionPhase::Idle => Err(AppError::new(ErrorCode::SessionIdle)),
            SessionPhase::Starting | SessionPhase::Stopping => Err(AppError::new(ErrorCode::SessionBusy)),
            _ => {
                self.state.audio_lost = false;
                self.state.mic_issue = None;
                self.state.system_issue = None;
                self.state.cloud_folder = None;
                self.set_phase(SessionPhase::Stopping, out);
                Ok(())
            }
        }
    }

    fn set_phase(&mut self, to: SessionPhase, out: &mut Out) {
        debug_assert!(
            phase_allowed(self.state.phase, to),
            "illegal transition {:?} -> {:?}",
            self.state.phase,
            to
        );
        self.state.phase = to;
        out.events.push(AppEvent::Session(self.state.clone()));
    }

    fn record_images(&mut self, qa_id: &QaId, at_s: u32, question: &str, images: &[SentImage]) {
        let caption: String = question.chars().take(200).collect();
        for im in images {
            if let Some(rel_path) = self.saved_shots.get(&im.id).cloned() {
                self.push_entry(CallEntry::Image {
                    at_s,
                    rel_path,
                    source: format!("ask:{qa_id}"),
                    caption: caption.clone(),
                });
            } else if let Some(r) = self.recorder.as_mut() {
                let name = format!("{:06}-ask-{}.{}", at_s, im.id, im.ext);
                if let Ok(rel_path) = r.save_image(&name, &im.bytes) {
                    self.push_entry(CallEntry::Image {
                        at_s,
                        rel_path,
                        source: format!("ask:{qa_id}"),
                        caption: caption.clone(),
                    });
                }
            }
        }
    }

    fn push_entry(&mut self, e: CallEntry) {
        if let Some(r) = self.recorder.as_mut() {
            if let Err(err) = r.push(e) {
                self.lost_lines.store(true, Ordering::SeqCst);
                tracing::warn!(?err, "call journal write failed");
            }
        }
    }

    fn absorb_qa(&mut self, o: QaOutput, out: &mut Out) {
        let clock = self.clock;
        for ClosedAnswer {
            qa_id,
            text,
            first_at,
            ..
        } in o.closed
        {
            let at_s = match (clock, first_at) {
                (Some(c), Some(t)) => (c.offset_ns(t) / 1_000_000_000) as u32,
                _ => 0,
            };
            let entry = CallEntry::MyAnswer { qa_id, at_s, text };
            if self.pending_q.contains_key(&qa_id) {
                self.held_answers.insert(qa_id, entry);
            } else {
                self.push_entry(entry);
            }
        }
        out.qa.extend(o.updates);
    }
}

#[derive(Default)]
struct Out {
    events: Vec<AppEvent>,
    qa: Vec<QaUpdate>,
}

struct Inner {
    weak: Weak<Inner>,
    deps: SessionDeps,
    bus: EventBus,
    core: Mutex<Core>,
    qa_subs: Mutex<Vec<Sender<QaUpdate>>>,
    cancel: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    mic_on: Arc<AtomicBool>,
    mic_gen: AtomicU64,
    demo_done: AtomicBool,
    ask_cancel: Mutex<Option<Arc<AtomicBool>>>,
    ask_gate: Mutex<()>,
    presend_cancel: Mutex<Option<Arc<AtomicBool>>>,
    watch: Mutex<Watch>,
    announce: Mutex<()>,
    seen: Mutex<SessionState>,
    peek: Mutex<Weak<HashMap<Stream, SharedEngine>>>,
    lost_lines: Arc<AtomicBool>,
    capture_gen: AtomicU64,
}

struct Watch {
    stops: u32,
    stuck: Option<Stuck>,
    step: &'static str,
}

struct StopGuard {
    inner: Arc<Inner>,
    done: Sender<()>,
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        let _announce = self.inner.announce.lock().unwrap();
        let _ = self.done.send(());
        let mut w = self.inner.watch.lock().unwrap();
        w.stops -= 1;
        if w.stops == 0 {
            w.stuck = None;
        }
    }
}

pub struct Session {
    inner: Arc<Inner>,
}

struct SessionSink(Weak<Inner>);
impl SttSink for SessionSink {
    fn emit(&self, ev: SttEvent) {
        if let Some(i) = self.0.upgrade() {
            i.ingest_inner(ev, true);
        }
    }
    fn error(&self, e: SttError) {
        if let Some(i) = self.0.upgrade() {
            tracing::warn!(?e, "stt error");
            {
                let lang = i.deps.settings.get().ui.language;
                let mut c = i.core();
                if !e.recoverable && !c.cut_off.contains(&e.stream) {
                    c.cut_off.push(e.stream);
                    let at_s = if matches!(e.code, Some(ErrorCode::SttBacklog | ErrorCode::SttCloudLate)) {
                        let lines = c.transcript.lines();
                        let last = lines.iter().rev().find(|l| l.stream == e.stream);
                        last.map_or(0, |l| l.offset_s)
                    } else {
                        c.clock
                            .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32)
                    };
                    c.push_entry(CallEntry::Marker {
                        at_s,
                        text: cut_off_marker(e.stream, lang).into(),
                    });
                }
                c.stt_errors.push(e.clone());
            }
            i.bus.emit(AppEvent::SttError(e));
        }
    }
    fn recovered(&self, stream: Stream) {
        if let Some(i) = self.0.upgrade() {
            i.bus.emit(AppEvent::SttRecovered(stream));
        }
    }
}

fn language_outside(lang: Option<&str>, chosen: &[String]) -> bool {
    lang.is_some_and(|l| !chosen.iter().any(|c| c == l))
}

impl CorrectionSink for SessionSink {
    fn done(&self, stream: Stream, utt: UttId, result: Option<SttEvent>) {
        if let Some(i) = self.0.upgrade() {
            let lang = result.as_ref().and_then(|ev| ev.lang.clone());
            let reason = if result.is_some() {
                "accepted"
            } else {
                "unavailable"
            };
            i.apply_correction(stream, utt, None, lang, reason, result);
        }
    }
    fn decision(
        &self,
        stream: Stream,
        utt: UttId,
        rev: u32,
        lang: Option<String>,
        reason: &'static str,
        result: Option<SttEvent>,
    ) {
        if let Some(i) = self.0.upgrade() {
            i.apply_correction(stream, utt, Some(rev), lang, reason, result);
        }
    }
}

impl Session {
    pub fn new(deps: SessionDeps) -> Self {
        let core = Core::new();
        let seen = Mutex::new(core.state.clone());
        let lost_lines = core.lost_lines.clone();
        Self {
            inner: Arc::new_cyclic(|weak| Inner {
                weak: weak.clone(),
                deps,
                bus: EventBus::default(),
                core: Mutex::new(core),
                qa_subs: Mutex::new(vec![]),
                cancel: Arc::new(AtomicBool::new(false)),
                paused: Arc::new(AtomicBool::new(false)),
                mic_on: Arc::new(AtomicBool::new(true)),
                mic_gen: AtomicU64::new(0),
                demo_done: AtomicBool::new(false),
                ask_cancel: Mutex::new(None),
                ask_gate: Mutex::new(()),
                presend_cancel: Mutex::new(None),
                watch: Mutex::new(Watch {
                    stops: 0,
                    stuck: None,
                    step: "begin",
                }),
                announce: Mutex::new(()),
                seen,
                peek: Mutex::new(Weak::new()),
                lost_lines,
                capture_gen: AtomicU64::new(0),
            }),
        }
    }

    pub fn subscribe(&self) -> Receiver<AppEvent> {
        self.inner.bus.subscribe()
    }
    pub fn add_sink(&self, sink: Arc<dyn EventSink>) {
        self.inner.bus.add_sink(sink)
    }
    pub fn subscribe_qa(&self) -> Receiver<QaUpdate> {
        let (tx, rx) = channel();
        self.inner.qa_subs.lock().unwrap().push(tx);
        rx
    }

    pub fn warm_hints(&self, folder: &FolderRef) {
        self.inner.deps.hints.warm(folder);
    }

    pub fn state(&self) -> SessionState {
        {
            let w = self.inner.watch.lock().unwrap();
            if w.stops > 0 {
                let mut s = self.inner.seen.lock().unwrap().clone();
                if w.stuck.is_some() {
                    s.phase = SessionPhase::Stopping;
                    s.stuck = w.stuck;
                }
                return s;
            }
        }
        self.inner.core().state.clone()
    }

    pub fn phase(&self) -> SessionPhase {
        if self.stuck().is_some() {
            return SessionPhase::Stopping;
        }
        match self.inner.core.try_lock() {
            Ok(c) => c.state.phase,
            Err(_) => self.inner.seen.lock().unwrap().phase,
        }
    }

    pub fn all_heard(&self) -> bool {
        self.inner.watch.lock().unwrap().step == "store"
    }

    pub fn stuck(&self) -> Option<Stuck> {
        self.inner.watch.lock().unwrap().stuck
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        if self.stuck().is_some() && self.inner.core.try_lock().is_err() {
            return SessionSnapshot {
                state: self.state(),
                clock: None,
                transcript: vec![],
                queue: QueueState::default(),
            };
        }
        let c = self.inner.core();
        SessionSnapshot {
            state: c.state.clone(),
            clock: c.clock,
            transcript: c.transcript.lines(),
            queue: QueueState::default(),
        }
    }

    #[doc(hidden)]
    pub fn inject_stt(&self, ev: SttEvent) {
        self.inner.ingest(ev);
    }

    #[doc(hidden)]
    pub fn inject_engine_stt(&self, ev: SttEvent) {
        self.inner.ingest_inner(ev, true);
    }

    pub fn qa_records(&self) -> Vec<QaRecord> {
        self.inner.core().qa.records().to_vec()
    }
    pub fn my_answer(&self, qa: &QaId) -> Option<String> {
        self.inner.core().qa.my_answer(qa).map(str::to_owned)
    }
    pub fn last_call_meta(&self) -> Option<CallMeta> {
        self.inner.core().last_meta.clone()
    }
    pub fn stt_diagnostics(&self) -> Option<SttDiagnostics> {
        let engines = self.inner.core().engines.clone();
        if let Some(e) = engines {
            self.inner.snapshot_diag(&e);
        }
        self.inner.core().last_diag.clone()
    }
    pub fn stt_loading(&self) -> bool {
        self.inner.core().stt_loading
    }
    pub fn stt_errors(&self) -> Vec<SttError> {
        self.inner.core().stt_errors.clone()
    }

    pub fn wait_demo(&self) {
        let h = self.inner.core().demo_thread.take();
        if let Some(h) = h {
            let _ = h.join();
        }
    }
    pub fn demo_finished(&self) -> bool {
        self.inner.demo_done.load(Ordering::SeqCst)
    }

    pub fn record_screenshots(&self, images: &[QueuedImage]) {
        let mut c = self.inner.core();
        if !matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
            return;
        }
        let at_s = c
            .clock
            .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
        for im in images {
            if c.saved_shots.contains_key(&im.id) {
                continue;
            }
            let name = format!("{:06}-screenshot-{}.png", at_s, im.id);
            if let Some(r) = c.recorder.as_mut() {
                match r.save_image(&name, &im.png) {
                    Ok(rel_path) => {
                        c.push_entry(CallEntry::Image {
                            at_s,
                            rel_path: rel_path.clone(),
                            source: "screenshot".into(),
                            caption: String::new(),
                        });
                        c.saved_shots.insert(im.id, rel_path);
                    }
                    Err(err) => tracing::warn!(?err, "cannot store screenshot"),
                }
            }
        }
    }

    pub fn mark_moment(&self) -> bool {
        let mut c = self.inner.core();
        if !matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
            return false;
        }
        let at_s = c
            .clock
            .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
        c.push_entry(CallEntry::Marker {
            at_s,
            text: "Важный момент".into(),
        });
        true
    }

    pub fn pin_moment(&self) -> bool {
        let mut c = self.inner.core();
        if !matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
            return false;
        }
        let at_s = c
            .clock
            .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
        let lines = c.transcript.last_secs(at_s, PIN_WINDOW_S);
        c.push_entry(CallEntry::Pin { at_s, lines });
        true
    }

    pub fn set_scenario(&self, scenario: Scenario) -> Result<()> {
        let mut out = Out::default();
        {
            let mut c = self.inner.core();
            if !matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
                return Err(AppError::new(ErrorCode::SessionIdle));
            }
            if c.state.scenario == Some(scenario) {
                return Ok(());
            }
            if c.state.scenario == Some(Scenario::Assist) {
                let o = c.qa.close(CloseReason::ScenarioChanged);
                c.absorb_qa(o, &mut out);
            }
            c.state.scenario = Some(scenario);
            let at_s = c
                .clock
                .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
            c.push_entry(CallEntry::Marker {
                at_s,
                text: format!("Сценарий: {}", scenario.name_ru()),
            });
            out.events.push(AppEvent::Session(c.state.clone()));
        }
        self.inner.flush(out);
        Ok(())
    }

    pub fn start(&self, o: StartOpts) -> Result<CallId> {
        let inner = &self.inner;
        let settings = inner.deps.settings.get();
        let t0_mono = now_mono_ns();
        let t0_wall_ms = wall_ms();
        let clock = SessionClock { t0_mono, t0_wall_ms };
        let mut out = Out::default();
        {
            let mut c = inner.core();
            if c.state.phase != SessionPhase::Idle {
                return Err(AppError::new(ErrorCode::SessionBusy));
            }
            if !o.demo && settings.audio.start_source(o.system.as_ref()) == no_source() {
                return Err(AppError::new(ErrorCode::NoAudioSource));
            }
            *c = Core {
                last_meta: None,
                last_materialize: t0_mono,
                range_from: t0_mono,
                clock: Some(clock),
                folder: o.folder.clone().unwrap_or(FolderRef::Unsorted),
                state: c.state.clone(),
                lost_lines: c.lost_lines.clone(),
                ..Core::new()
            };
            c.state.demo = o.demo;
            c.state.audio_lost = false;
            c.state.mic_issue = None;
            c.state.system_issue = None;
            c.state.auto_stop = None;
            c.state.scenario = o.scenario;
            c.state.call = None;
            let folder = o.folder.clone().unwrap_or(FolderRef::Unsorted);
            let usual = if o.scenario == Some(Scenario::Listen) {
                MicMode::Off
            } else {
                settings.audio.record_mic
            };
            let mode = (inner.deps.folder_mic)(&folder).resolve(usual);
            let target = Some(settings.audio.start_source(o.system.as_ref()));
            let unsupported = mode == MicMode::Auto && !inner.auto_supported(&target, o.demo);
            let mic_on = match mode {
                MicMode::On => true,
                MicMode::Off => false,
                MicMode::Auto => unsupported,
            };
            c.state.mic_on = mic_on;
            let _ = c.qa.set_mic(mic_on, t0_mono);
            c.state.mic_mode = mode;
            c.state.mic_auto_unsupported = unsupported;
            c.mic_target = target;
            inner.mic_on.store(mic_on, Ordering::SeqCst);
            inner.mic_gen.fetch_add(1, Ordering::SeqCst);
            c.set_phase(SessionPhase::Starting, &mut out);
        }
        inner.cancel.store(false, Ordering::SeqCst);
        inner.paused.store(false, Ordering::SeqCst);
        inner.demo_done.store(false, Ordering::SeqCst);
        inner.flush(out);

        let call_id = match inner.setup(&o, &settings) {
            Ok(id) => id,
            Err(e) => {
                let mut out = Out::default();
                inner.teardown(std::time::Instant::now());
                let rec = inner.core().recorder.take();
                if let Some(r) = rec {
                    r.discard();
                }
                {
                    let mut c = inner.core();
                    c.state.cloud_folder = None;
                    c.state.cloud_cut = false;
                    c.set_phase(SessionPhase::Idle, &mut out);
                }
                inner.flush(out);
                return Err(e);
            }
        };
        let mut out = Out::default();
        {
            let mut c = inner.core();
            c.state.call = Some(call_id);
            c.ai = Default::default();
            if let Some(scenario) = o.scenario {
                c.push_entry(CallEntry::Marker {
                    at_s: 0,
                    text: format!("Сценарий: {}", scenario.name_ru()),
                });
            }
            c.set_phase(SessionPhase::Recording, &mut out);
            out.qa.push(c.qa.initial_state(t0_mono));
        }
        inner.flush(out);
        let weak = Arc::downgrade(inner);
        let heartbeat = std::thread::Builder::new()
            .name("lowk-call-heartbeat".into())
            .spawn(move || {
                while let Some(inner) = weak.upgrade() {
                    for _ in 0..20 {
                        if inner.cancel.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                        if inner.auto_stop_if_due() {
                            return;
                        }
                    }
                    if inner.cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    inner.cut_cloud_if_local_only(true);
                    let mut c = inner.core();
                    if matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
                        if let (Some(clock), Some(recorder)) = (c.clock, c.recorder.as_mut()) {
                            let offset_s = (clock.offset_ns(now_mono_ns()) / 1_000_000_000)
                                .min(u64::from(u32::MAX)) as u32;
                            if let Err(error) = recorder.heartbeat(offset_s) {
                                tracing::warn!(?error, "call journal heartbeat failed");
                            }
                        }
                    }
                }
            })
            .expect("spawn call heartbeat");
        inner.core().threads.push(heartbeat);
        inner.spawn_keep_warm(call_id, o.folder.clone().unwrap_or(FolderRef::Unsorted));
        inner.spawn_presend(call_id, o.folder.clone().unwrap_or(FolderRef::Unsorted));
        {
            let (mode, unsupported) = {
                let c = inner.core();
                (c.state.mic_mode, c.state.mic_auto_unsupported)
            };
            if mode == MicMode::Auto && !unsupported {
                inner.spawn_mic_auto(inner.mic_gen.load(Ordering::SeqCst), false);
            }
        }
        if o.demo {
            let me = inner.clone();
            let h = std::thread::Builder::new()
                .name("lowk-demo".into())
                .spawn(move || me.run_demo(t0_mono, t0_wall_ms))
                .expect("spawn demo thread");
            inner.core().demo_thread = Some(h);
        }
        Ok(call_id)
    }

    pub fn folder_privacy_changed(&self) {
        self.inner.cut_cloud_if_local_only(false);
    }

    #[cfg(test)]
    pub(crate) fn watch_cloud(&self) {
        self.inner.cut_cloud_if_local_only(true);
    }

    pub fn set_mic_enabled(&self, on: bool) -> Result<()> {
        self.set_mic_mode(if on { MicMode::On } else { MicMode::Off })
    }

    pub fn set_mic_mode(&self, mode: MicMode) -> Result<()> {
        self.inner.change_mic(MicReq::Mode(mode))
    }

    pub fn pause(&self) -> Result<()> {
        self.inner.pause_resume(true)
    }
    pub fn resume(&self) -> Result<()> {
        self.inner.pause_resume(false)
    }

    pub fn toggle_pause(&self) -> Result<()> {
        match self.phase() {
            SessionPhase::Recording => self.pause(),
            SessionPhase::Paused => self.resume(),
            _ => Ok(()),
        }
    }

    pub fn stop(&self) -> Result<()> {
        let inner = &self.inner;
        let t0 = std::time::Instant::now();
        tracing::info!("call stop: pressed");
        let guard = inner.arm_stop_guard();
        let mut out = Out::default();
        inner.core().begin_stop(&mut out)?;
        inner.flush(out);
        inner.finish_stop(t0, false, guard)
    }

    pub fn cancel_ask(&self) {
        if let Some(f) = self.inner.ask_cancel.lock().unwrap().as_ref() {
            f.store(true, Ordering::SeqCst);
        }
    }

    pub fn qa_done(&self) -> Result<()> {
        let mut out = Out::default();
        {
            let mut c = self.inner.core();
            if !matches!(c.state.phase, SessionPhase::Recording | SessionPhase::Paused) {
                return Err(AppError::new(ErrorCode::SessionIdle));
            }
            let qa = c.qa.close(CloseReason::QaDone);
            c.absorb_qa(qa, &mut out);
        }
        self.inner.flush(out);
        Ok(())
    }

    pub fn ask(&self, req: AskRequest) -> Result<QaId> {
        let asked_at = Instant::now();
        let inner = self.inner.clone();
        let settings = inner.deps.settings.get();
        let template = settings
            .templates
            .iter()
            .find(|t| t.id == req.template_id)
            .cloned()
            .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail("template"))?;
        if template.needs_my_answer && inner.core().qa.current_answer().is_none_or(str::is_empty) {
            inner.bus.emit(AppEvent::Llm(LlmEvent::Error {
                req_id: Ulid::new(),
                error: AppError::new(ErrorCode::MyAnswerEmpty),
            }));
            return Err(AppError::new(ErrorCode::MyAnswerEmpty));
        }
        let qa_id = Ulid::new();
        let req_id = Ulid::new();
        let joins = joins_conversation(&template.id);
        let (
            delta,
            prev_cursor,
            my_gen,
            question,
            search_text,
            origin,
            my_answer,
            folder,
            call,
            first_turn,
            cite_docs,
        ) = {
            let mut c = inner.core();
            match c.state.phase {
                SessionPhase::Recording | SessionPhase::Paused => {}
                SessionPhase::Idle => return Err(AppError::new(ErrorCode::SessionIdle)),
                _ => return Err(AppError::new(ErrorCode::SessionBusy)),
            }
            if let Some(unseen_from) = c.ask_prev.take() {
                c.llm_cursor = unseen_from;
                if let Some(f) = inner.ask_cancel.lock().unwrap().as_ref() {
                    f.store(true, Ordering::SeqCst);
                }
            }
            c.ask_gen += 1;
            let my_gen = c.ask_gen;
            if let Some(f) = inner.presend_cancel.lock().unwrap().as_ref() {
                f.store(true, Ordering::SeqCst);
            }
            let delta = if !joins {
                let now_s = c
                    .clock
                    .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
                c.transcript.recap(now_s)
            } else {
                c.transcript.snapshot_for_ask(c.llm_cursor)
            };
            let prev = c.llm_cursor;
            c.ask_prev = Some(prev);
            if joins {
                c.llm_cursor = c.transcript.next_seq();
            }
            let typed = req.typed_text.clone().filter(|t| !t.trim().is_empty());
            let mut search_text = None;
            let (question, origin) = match typed {
                Some(t) => (Some(t), Some(QaOrigin::Typed)),
                None => {
                    let line = if joins {
                        let (new_from, fixed) = c
                            .early_sent
                            .as_ref()
                            .map_or((prev, &[][..]), |e| (e.from, e.fixed.as_slice()));
                        c.transcript.question(new_from, fixed)
                    } else {
                        latest_question(delta.iter())
                    };
                    search_text = line.map(|l| c.transcript.search_text(l));
                    match line {
                        Some(l) if l.stream == Stream::System => {
                            (Some(l.text.clone()), Some(QaOrigin::System))
                        }
                        l => (l.map(|l| l.text.clone()), Some(QaOrigin::Me)),
                    }
                }
            };
            let my = if template.needs_my_answer {
                c.qa.current_answer().map(str::to_owned)
            } else {
                None
            };
            if template.needs_my_answer && my.as_deref().is_none_or(str::is_empty) {
                inner.bus.emit(AppEvent::Llm(LlmEvent::Error {
                    req_id: Ulid::new(),
                    error: AppError::new(ErrorCode::MyAnswerEmpty),
                }));
                return Err(AppError::new(ErrorCode::MyAnswerEmpty));
            }
            (
                delta,
                prev,
                my_gen,
                question.unwrap_or_default(),
                search_text,
                origin,
                my,
                c.folder.clone(),
                c.state.call,
                !c.asked,
                c.cite_docs.clone(),
            )
        };
        let origin = origin.filter(|_| !question.trim().is_empty());
        inner.qa_begin(qa_id, req_id, &question, origin, now_mono_ns());
        let cancelled = Arc::new(AtomicBool::new(false));
        *inner.ask_cancel.lock().unwrap() = Some(cancelled.clone());
        let typed_text = req.typed_text;
        let me = inner.clone();
        let h = std::thread::Builder::new()
            .name("lowk-ask".into())
            .spawn(move || {
                let _gate = me.ask_gate.lock().unwrap_or_else(|e| e.into_inner());
                let _end = AskEnd(me.clone(), my_gen);
                let fail = |error: AppError| {
                    me.rewind(my_gen, prev_cursor);
                    let mut c = me.core();
                    c.pending_q.remove(&qa_id);
                    c.pending_origin.remove(&qa_id);
                    c.held_answers.remove(&qa_id);
                    c.qa.discard(&qa_id);
                    drop(c);
                    me.bus.emit(AppEvent::Llm(LlmEvent::Error { req_id, error }));
                };
                let t_pre = Instant::now();
                let (cloud, folder_allows_cloud) = match me.deps.hints.preflight(&folder) {
                    Ok(p) => (p.cloud, p.folder_allows_cloud),
                    Err(e) => return fail(e),
                };
                let preflight_ms = t_pre.elapsed().as_millis() as u64;
                let t_shots = Instant::now();
                let mut images = me.deps.shots.peek();
                if images.is_empty() && template.vision {
                    images = me.deps.shots.capture_if_empty();
                }
                let shots_ms = t_shots.elapsed().as_millis() as u64;
                if question.trim().is_empty() && !images.is_empty() {
                    let label = match settings.ui.language {
                        UiLanguage::En => "(screenshot)",
                        _ => "(скриншот)",
                    };
                    let mut c = me.core();
                    c.pending_q.insert(qa_id, label.to_owned());
                    c.pending_origin.insert(qa_id, QaOrigin::Screenshot);
                }
                let t_retrieval = Instant::now();
                let sent = if joins {
                    me.deps
                        .hints
                        .sent_ids(&folder, folder_allows_cloud, call, !images.is_empty(), first_turn)
                } else {
                    vec![]
                };
                let pack = match &folder {
                    _ if !joins => ContextPack::default(),
                    FolderRef::User(fid) => me
                        .deps
                        .retriever
                        .retrieve_pack(&RetrievalQuery {
                            text: search_text.unwrap_or_else(|| question.clone()),
                            scope: RetrievalScope {
                                folder: Some(*fid),
                                call,
                                all_folders: false,
                            },
                            budget_tokens: settings.docs.retrieved_budget_tokens,
                            exclude: sent,
                            cloud_provider: cloud,
                            pinned_budget_tokens: settings.docs.pinned_budget_tokens,
                            include_folder_context: true,
                            include_previous_calls: true,
                        })
                        .unwrap_or_else(|e| {
                            tracing::warn!(?e, "retrieval failed; asking without context");
                            ContextPack {
                                unsearched: true,
                                ..ContextPack::default()
                            }
                        }),
                    _ => ContextPack::default(),
                };
                let retrieval_ms = t_retrieval.elapsed().as_millis() as u64;
                let hint_req = HintRequest {
                    qa_id,
                    template_id: template.id.clone(),
                    question: question.clone(),
                    typed_text,
                    delta,
                    pack,
                    first_turn,
                    cite_docs,
                    folder: folder.clone(),
                    folder_allows_cloud,
                    call,
                    cancelled,
                    my_answer,
                    images,
                    vision_template: template.vision,
                    phases: AskPhases {
                        asked_at: Some(asked_at),
                        preflight_ms,
                        shots_ms,
                        retrieval_ms,
                    },
                };
                let n_images = hint_req.images.len() as u32;
                let mut sources = |s: Vec<SourceRef>, withheld: u32, unsearched: bool| {
                    me.bus.emit(AppEvent::Llm(LlmEvent::Meta {
                        req_id,
                        model: me.deps.hints.model(),
                        images: n_images,
                        template_id: hint_req.template_id.clone(),
                    }));
                    me.bus.emit(AppEvent::Llm(LlmEvent::Sources {
                        req_id,
                        sources: s,
                        withheld,
                        unsearched,
                    }));
                };
                let mut written = String::new();
                let mut deltas = |t: &str| {
                    written.push_str(t);
                    me.bus.emit(AppEvent::Llm(LlmEvent::Delta {
                        req_id,
                        text: t.to_owned(),
                    }));
                };
                let answered = me.deps.hints.generate_ex(&hint_req, &mut sources, &mut deltas);
                if hint_req.folder_allows_cloud {
                    me.ai_result(call, answered.as_ref().map(drop));
                }
                match answered {
                    Ok(out) => {
                        if joins {
                            let mut c = me.core();
                            c.asked = true;
                            c.early_sent = None;
                            if c.ask_gen == my_gen {
                                c.transcript.mark_sent(&hint_req.delta);
                            }
                            c.cite_docs = out.cite_docs.clone();
                        }
                        let images = if hint_req.cancelled.load(Ordering::SeqCst) {
                            vec![]
                        } else {
                            out.images.clone()
                        };
                        if joins && !images.is_empty() {
                            let ids: Vec<u64> = images.iter().map(|i| i.id).collect();
                            me.deps.shots.consume(&ids);
                        }
                        let answer = if out.truncated {
                            cut_off(out.answer, me.core().label_lang)
                        } else {
                            out.answer
                        };
                        me.qa_finish(
                            qa_id,
                            req_id,
                            QaOutcome {
                                template: &template.id,
                                model: &me.deps.hints.model(),
                                answer,
                                truncated: out.truncated,
                                usage: out.usage,
                                images,
                            },
                            now_mono_ns(),
                            hint_req
                                .cancelled
                                .load(Ordering::SeqCst)
                                .then(|| AppError::new(ErrorCode::LlmCancelled)),
                        )
                    }
                    Err(error) if !written.trim().is_empty() => {
                        me.rewind(my_gen, prev_cursor);
                        let lang = me.core().label_lang;
                        me.qa_finish(
                            qa_id,
                            req_id,
                            QaOutcome {
                                template: &template.id,
                                model: &me.deps.hints.model(),
                                answer: cut_off(written, lang),
                                truncated: true,
                                usage: None,
                                images: vec![],
                            },
                            now_mono_ns(),
                            Some(error),
                        )
                    }
                    Err(error) => fail(error),
                }
            })
            .expect("spawn ask thread");
        inner.core().threads.push(h);
        Ok(qa_id)
    }
}

struct AskEnd(Arc<Inner>, u64);
impl Drop for AskEnd {
    fn drop(&mut self) {
        let mut c = self.0.core();
        if c.ask_gen == self.1 {
            c.ask_prev = None;
        }
    }
}

impl Inner {
    fn spawn_presend(self: &Arc<Self>, call: CallId, folder: FolderRef) {
        let weak = Arc::downgrade(self);
        let every = self.deps.presend_every;
        let spawned = std::thread::Builder::new()
            .name("lowk-call-presend".into())
            .spawn(move || loop {
                let until = Instant::now() + every;
                while Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20).min(every));
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.cancel.load(Ordering::SeqCst) {
                        return;
                    }
                }
                let Some(inner) = weak.upgrade() else { return };
                if inner.core().state.call != Some(call) {
                    return;
                }
                inner.presend_once(call, &folder);
            });
        if let Err(e) = spawned {
            tracing::warn!(%e, "could not start the early send");
        }
    }

    fn presend_once(&self, call: CallId, folder: &FolderRef) {
        if !self.deps.settings.get().llm.presend || self.core().ai.waiting() {
            return;
        }
        let _gate = match self.ask_gate.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        *self.presend_cancel.lock().unwrap() = Some(cancelled.clone());
        let (lines, from, to, gen) = {
            let c = self.core();
            if c.state.phase != SessionPhase::Recording || c.state.call != Some(call) || c.ask_prev.is_some()
            {
                return;
            }
            let (lines, to) = c.transcript.final_prefix(c.llm_cursor);
            (lines, c.llm_cursor, to, c.ask_gen)
        };
        if lines.is_empty() {
            return;
        }
        let req = PresendRequest {
            call,
            folder: folder.clone(),
            lines,
            cancelled,
        };
        let commit = || {
            let mut c = self.core();
            let ok = c.state.call == Some(call)
                && c.state.phase == SessionPhase::Recording
                && c.ask_gen == gen
                && c.ask_prev.is_none()
                && c.llm_cursor == from;
            if ok {
                c.llm_cursor = to;
                c.transcript.mark_sent(&req.lines);
                let early = c.early_sent.get_or_insert(EarlySent {
                    from,
                    fixed: Vec::new(),
                });
                early
                    .fixed
                    .extend(req.lines.iter().map(|l| l.seq).filter(|&seq| seq < early.from));
            }
            ok
        };
        match self.deps.hints.presend(&req, &commit) {
            Ok(true) => self.ai_result(Some(call), Ok(())),
            Ok(false) => {}
            Err(e) => {
                tracing::debug!(code = ?e.code, "early send failed");
                self.ai_result(Some(call), Err(&e));
            }
        }
    }

    fn spawn_keep_warm(self: &Arc<Self>, call: CallId, folder: FolderRef) {
        let weak = Arc::downgrade(self);
        let every = self.deps.keep_warm_every;
        let spawned = std::thread::Builder::new()
            .name("lowk-call-warm".into())
            .spawn(move || loop {
                let until = Instant::now() + every;
                while Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20).min(every));
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.cancel.load(Ordering::SeqCst) {
                        return;
                    }
                }
                let Some(inner) = weak.upgrade() else { return };
                if inner.core().state.call != Some(call) {
                    return;
                }
                inner.deps.hints.keep_warm(&folder);
            });
        if let Err(e) = spawned {
            tracing::warn!(%e, "could not start the connection keep-alive");
        }
    }

    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap()
    }

    fn flush(&self, mut out: Out) {
        for ev in &mut out.events {
            if let AppEvent::Session(s) = ev {
                let (stopping, stuck) = {
                    let w = self.watch.lock().unwrap();
                    (w.stops > 0, w.stuck)
                };
                let mut seen = self.seen.lock().unwrap();
                let stale = stopping
                    && seen.phase == SessionPhase::Stopping
                    && matches!(s.phase, SessionPhase::Recording | SessionPhase::Paused);
                if stale {
                    s.clone_from(&seen);
                } else {
                    seen.clone_from(s);
                }
                s.stuck = stuck;
            }
        }
        self.bus.emit_all(out.events);
        if !out.qa.is_empty() {
            let mut subs = self.qa_subs.lock().unwrap();
            for u in out.qa {
                subs.retain(|s| s.send(u.clone()).is_ok());
                self.bus.emit(AppEvent::MyAnswer(u));
            }
        }
    }

    fn arm_stop_guard(self: &Arc<Self>) -> StopGuard {
        {
            let mut w = self.watch.lock().unwrap();
            if w.stops == 0 {
                w.step = "begin";
            }
            w.stops += 1;
        }
        let (done, ended) = channel();
        let inner = self.clone();
        std::thread::Builder::new()
            .name("lowk-stop-guard".into())
            .spawn(move || {
                let t0 = Instant::now();
                let mut backlog = 0;
                loop {
                    backlog = inner.peek_backlog_ms().max(backlog);
                    let left = (inner.deps.stuck_after)(backlog).saturating_sub(t0.elapsed());
                    if left.is_zero() {
                        break;
                    }
                    let tick = left.min(Duration::from_millis(200));
                    if ended.recv_timeout(tick) != Err(RecvTimeoutError::Timeout) {
                        return;
                    }
                }
                inner.report_stuck(&ended);
            })
            .expect("spawn stop guard");
        StopGuard {
            inner: self.clone(),
            done,
        }
    }

    fn peek_backlog_ms(&self) -> u32 {
        let Some(engines) = self.peek.lock().unwrap().upgrade() else {
            return 0;
        };
        engines
            .values()
            .filter_map(|e| e.try_lock().ok().map(|e| e.backlog_ms()))
            .max()
            .unwrap_or(0)
    }

    fn report_stuck(&self, ended: &Receiver<()>) {
        let _announce = self.announce.lock().unwrap();
        if ended.try_recv() != Err(TryRecvError::Empty) {
            return;
        }
        let stuck = Stuck {
            lost_lines: self.lost_lines.load(Ordering::SeqCst),
        };
        let step = {
            let mut w = self.watch.lock().unwrap();
            w.stuck = Some(stuck);
            w.step
        };
        tracing::error!(step, lost_lines = stuck.lost_lines, "call stop: stuck");
        let mut state = {
            let mut seen = self.seen.lock().unwrap();
            seen.phase = SessionPhase::Stopping;
            seen.clone()
        };
        state.stuck = Some(stuck);
        self.bus.emit(AppEvent::Session(state));
    }

    fn step(&self, step: &'static str) {
        self.watch.lock().unwrap().step = step;
        (self.deps.on_stop_step)(step);
    }

    fn auto_stop_if_due(self: &Arc<Self>) -> bool {
        if self.core().lost_since.is_none() {
            return false;
        }
        let minutes = self.deps.settings.get().audio.stop_after_lost_min;
        if minutes == 0 {
            return false;
        }
        let limit = self.deps.lost_stop_unit * minutes;
        let due = |c: &Core| c.lost_since.is_some_and(|t| t.elapsed() >= limit);
        if !due(&self.core()) {
            return false;
        }
        let guard = self.arm_stop_guard();
        let mut out = Out::default();
        {
            let mut c = self.core();
            if !due(&c) || c.begin_stop(&mut out).is_err() {
                return false;
            }
        }
        tracing::info!(minutes, "call stop: the call app is gone and nobody is speaking");
        let me = self.clone();
        std::thread::Builder::new()
            .name("lowk-call-auto-stop".into())
            .spawn(move || {
                me.flush(out);
                if let Err(e) = me.finish_stop(Instant::now(), true, guard) {
                    tracing::error!(?e, "could not save the call after the automatic stop");
                }
            })
            .expect("spawn auto stop");
        true
    }

    fn finish_stop(&self, t0: Instant, auto: bool, guard: StopGuard) -> Result<()> {
        let ms = |t: std::time::Instant| t.elapsed().as_millis() as u64;
        tracing::info!(
            ms = ms(t0),
            "call stop: Stopping announced (the overlay hides now)"
        );

        self.cancel.store(true, Ordering::SeqCst);
        if let Some(f) = self.presend_cancel.lock().unwrap().as_ref() {
            f.store(true, Ordering::SeqCst);
        }
        self.teardown(t0);
        if let Some(f) = self.ask_cancel.lock().unwrap().as_ref() {
            f.store(true, Ordering::SeqCst);
        }
        self.step("threads");
        let (demo, threads) = {
            let mut c = self.core();
            (c.demo_thread.take(), std::mem::take(&mut c.threads))
        };
        for h in demo.into_iter().chain(threads) {
            let _ = h.join();
        }
        tracing::info!(ms = ms(t0), "call stop: worker threads joined");
        self.deps.shots.clear();
        self.core().saved_shots.clear();

        let mut out = Out::default();
        let recorder = {
            let mut c = self.core();
            let o = c.qa.close(CloseReason::SessionEnd);
            c.absorb_qa(o, &mut out);
            c.recorder.take()
        };
        self.step("store");
        let res = match recorder {
            Some(r) => r.finish(),
            None => Ok(None),
        };
        tracing::info!(ms = ms(t0), ok = res.is_ok(), "call stop: call file written");
        {
            let mut c = self.core();
            if let Ok(m) = &res {
                c.last_meta = m.clone();
            }
            c.state.call = None;
            c.state.demo = false;
            c.state.cloud_cut = false;
            if std::mem::take(&mut c.ai).shown.is_some() {
                out.events.push(AppEvent::AiHealth {
                    issue: None,
                    service: None,
                });
            }
            if auto {
                c.state.auto_stop = Some(if res.is_ok() {
                    AutoStop::Saved
                } else {
                    AutoStop::SaveFailed
                });
            }
            c.set_phase(SessionPhase::Idle, &mut out);
        }
        drop(guard);
        self.flush(out);
        tracing::info!(ms = ms(t0), "call stop: done (Idle)");
        res.map(|_| ())
    }

    fn cut_cloud_if_local_only(&self, watching: bool) {
        let (folder, engines, cut) = {
            let c = self.core();
            let (Some(engines), Some(cut)) = (c.engines.clone(), c.cloud_cut.clone()) else {
                return;
            };
            (c.folder.clone(), engines, cut)
        };
        match self.deps.store.folder_allows_cloud(&folder) {
            Some(true) => {
                self.core().unreadable_checks = 0;
                return;
            }
            Some(false) => {}
            None if !watching => return,
            None => {
                let mut c = self.core();
                c.unreadable_checks = c.unreadable_checks.saturating_add(1);
                if c.unreadable_checks < UNREADABLE_CHECKS_BEFORE_CUT {
                    return;
                }
            }
        }
        if cut.swap(true, Ordering::SeqCst) {
            return;
        }
        for e in engines.values() {
            if let Err(err) = e.lock().unwrap().abort() {
                tracing::warn!(?err, "could not stop the cloud speech stream");
            }
        }
        let mut out = Out::default();
        {
            let mut c = self.core();
            if matches!(c.state.phase, SessionPhase::Idle | SessionPhase::Stopping) {
                return;
            }
            c.state.cloud_cut = true;
            c.state.cloud_folder = None;
            out.events.push(AppEvent::Session(c.state.clone()));
        }
        self.flush(out);
    }

    fn set_audio_lost(&self, lost: bool) {
        let mut out = Out::default();
        {
            let mut c = self.core();
            if matches!(c.state.phase, SessionPhase::Idle | SessionPhase::Stopping) {
                return;
            }
            c.lost_since = lost.then(Instant::now);
            c.state.audio_lost = lost;
            out.events.push(AppEvent::Session(c.state.clone()));
        }
        self.flush(out);
    }

    fn set_mic_issue(&self, issue: Option<MicIssue>) {
        let mut out = Out::default();
        {
            let mut c = self.core();
            if matches!(c.state.phase, SessionPhase::Idle | SessionPhase::Stopping)
                || c.state.mic_issue == issue
            {
                return;
            }
            c.state.mic_issue = issue;
            out.events.push(AppEvent::Session(c.state.clone()));
        }
        self.flush(out);
    }

    fn set_system_issue(&self, issue: Option<SystemIssue>) {
        let mut out = Out::default();
        {
            let mut c = self.core();
            if matches!(c.state.phase, SessionPhase::Idle | SessionPhase::Stopping)
                || c.state.system_issue == issue
            {
                return;
            }
            c.state.system_issue = issue;
            out.events.push(AppEvent::Session(c.state.clone()));
        }
        self.flush(out);
    }

    fn pause_resume(&self, pause: bool) -> Result<()> {
        let mut out = Out::default();
        let engines = {
            let mut c = self.core();
            let (from, to) = if pause {
                (SessionPhase::Recording, SessionPhase::Paused)
            } else {
                (SessionPhase::Paused, SessionPhase::Recording)
            };
            match c.state.phase {
                p if p == from => {}
                SessionPhase::Idle => return Err(AppError::new(ErrorCode::SessionIdle)),
                _ => return Err(AppError::new(ErrorCode::SessionBusy)),
            }
            self.paused.store(pause, Ordering::SeqCst);
            let now = now_mono_ns();
            if pause {
                c.paused_at = Some(now);
            } else if let Some(at) = c.paused_at.take() {
                c.qa.skip(now.saturating_sub(at), now);
            }
            c.set_phase(to, &mut out);
            c.engines.clone().filter(|_| pause)
        };
        self.flush(out);
        for e in engines.iter().flat_map(|e| e.values()) {
            let _ = e.lock().unwrap().flush();
        }
        Ok(())
    }

    fn remember_source(&self, settings: &Settings, used: Option<&Target>) {
        let Some(used) = used else { return };
        if settings.audio.last_source.as_ref() == Some(used) {
            return;
        }
        let Some(patch) = last_source_patch(used) else {
            return;
        };
        if let Err(e) = self.deps.settings.patch(patch) {
            tracing::warn!(%e, "could not remember the last call source");
        }
    }

    fn setup(self: &Arc<Self>, o: &StartOpts, settings: &Settings) -> Result<CallId> {
        let clock = self.core().clock.expect("clock set in start");
        self.lost_lines.store(false, Ordering::SeqCst);
        let wall = clock.t0_wall_ms;
        let (me_label, sys_label) = match settings.ui.language {
            UiLanguage::En => ("Me", "System"),
            _ => ("Я", "Система"),
        };
        let system = Some(settings.audio.start_source(o.system.as_ref()));
        if !o.demo {
            self.remember_source(settings, system.as_ref());
        }
        let mic = o.mic.clone().or_else(|| settings.audio.mic_device.clone());
        let engine_id = if o.demo {
            "demo".to_string()
        } else if settings.stt.engine.is_empty() {
            match &self.deps.default_engine {
                Some(id) => id.clone(),
                None => self
                    .deps
                    .stt
                    .available()
                    .first()
                    .map(|d| d.id.clone())
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail("no stt engine"))?,
            }
        } else {
            settings.stt.engine.clone()
        };
        let folder = o.folder.clone().unwrap_or(FolderRef::Unsorted);
        let engine_id = if o.demo || self.deps.store.folder_allows_cloud(&folder) == Some(true) {
            engine_id
        } else {
            self.deps
                .stt
                .usable_local(&engine_id)
                .ok_or_else(|| AppError::new(ErrorCode::LocalSpeechNeeded))?
        };
        let engine_langs: Vec<String> = if o.demo {
            vec![]
        } else {
            self.deps
                .stt
                .factory(&engine_id)
                .map(|f| f.descriptor().languages)
                .unwrap_or_default()
        };
        let remembered = &settings.stt.last_languages;
        let requested: Option<&[String]> = o
            .languages
            .as_deref()
            .or((!remembered.is_empty()).then_some(remembered.as_slice()));
        let langs = lowk_types::langselect::resolve(requested, &settings.stt.languages, &engine_langs);
        {
            let mut c = self.core();
            c.allowed_langs = langs.clone();
            c.label_lang = settings.ui.language;
        }
        let new_call = NewCall {
            title: o.title.clone().unwrap_or_else(|| default_title(wall, o.demo)),
            folder,
            started: rfc3339(wall),
            sources: CallSources {
                me: mic.clone(),
                system: system.as_ref().map(|t| match t {
                    Target::App(id) => id.clone(),
                    Target::WholeSystem => "system".into(),
                }),
            },
            stt_engine: Some(engine_id.clone()),
            languages: langs.clone(),
            speaker_me: me_label.into(),
            speaker_system: sys_label.into(),
            clock: Some(clock),
        };

        if o.demo {
            if self.deps.record_demo {
                let (id, rec) = self.deps.store.begin_call(new_call)?;
                self.core().recorder = Some(rec);
                return Ok(id);
            }
            return Ok(Ulid::from_parts(wall as u64, 0));
        }

        let (id, rec) = self.deps.store.begin_call(new_call)?;
        self.core().recorder = Some(rec);
        let keep: Option<crate::deps::AudioTap> = if settings.audio.keep_audio {
            self.core().recorder.as_mut().and_then(|r| r.keep_audio(clock))
        } else {
            None
        };

        let cloud_cut = self
            .deps
            .stt
            .factory(&engine_id)
            .is_some_and(|f| f.descriptor().kind != EngineKind::Local)
            .then(|| Arc::new(AtomicBool::new(false)));
        {
            let mut c = self.core();
            c.cloud_cut = cloud_cut.clone();
            c.state.cloud_folder = cloud_cut.is_some().then(|| c.folder.clone());
        }
        let mut engines = HashMap::new();
        for stream in [Stream::Me, Stream::System] {
            let mut eng = if stream == Stream::Me && !self.mic_on.load(Ordering::SeqCst) {
                let registry = self.deps.stt.clone();
                let id = engine_id.clone();
                let desc = registry
                    .factory(&engine_id)
                    .map(|f| f.descriptor())
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound).with_detail("no stt engine"))?;
                Box::new(LazyEngine::new(
                    desc,
                    stream,
                    Box::new(move || registry.create(&id, stream)),
                )) as Box<dyn SttEngine>
            } else {
                self.deps.stt.create(&engine_id, stream)?
            };
            eng.start(
                &SttConfig {
                    stream,
                    langs: langs.clone(),
                    vocab_hints: settings.stt.vocab_hints.clone(),
                },
                Arc::new(SessionSink(Arc::downgrade(self))),
            )?;
            engines.insert(stream, Arc::new(Mutex::new(eng)));
        }
        let engines: Engines = Arc::new(engines);
        self.core().engines = Some(engines.clone());
        *self.peek.lock().unwrap() = Arc::downgrade(&engines);
        self.cut_cloud_if_local_only(false);
        engine_watch::spawn(self, &engines);

        let local = self
            .deps
            .stt
            .factory(&engine_id)
            .is_some_and(|f| f.descriptor().kind == EngineKind::Local);
        let mut rings: Option<Rings> = None;
        if local && settings.stt.background_correction {
            if let Some(corr) = self.deps.corrector.clone() {
                match corr.start() {
                    Ok(()) => {
                        rings = Some(Arc::new(
                            [Stream::Me, Stream::System]
                                .into_iter()
                                .map(|s| (s, Mutex::new(PcmRing::new(RING_SECONDS))))
                                .collect(),
                        ));
                        let mut c = self.core();
                        c.rings = rings.clone();
                        c.corrector = Some(corr);
                        c.allowed_langs = langs.clone();
                        c.corr_lang = match langs.as_slice() {
                            [one] => Some(one.clone()),
                            _ => None,
                        };
                    }
                    Err(e) => tracing::warn!(?e, "background correction unavailable"),
                }
            }
        }

        let paused = self.paused.clone();
        let mic_on = self.mic_on.clone();
        let frame_sink: FrameSink = Arc::new(move |f: Frame16k| {
            if paused.load(Ordering::Relaxed) {
                return;
            }
            if f.stream == Stream::Me && !mic_on.load(Ordering::Relaxed) {
                return;
            }
            if let Some(k) = &keep {
                k(&f);
            }
            if let Some(r) = rings.as_ref().and_then(|r| r.get(&f.stream)) {
                r.lock().unwrap().push(&f);
            }
            if cloud_cut.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
                return;
            }
            if let Some(e) = engines.get(&f.stream) {
                if let Err(err) = e.lock().unwrap().push(&f) {
                    tracing::warn!(?err, "stt push failed");
                }
            }
        });
        let weak = Arc::downgrade(self);
        let gen = self.capture_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.weak.clone();
        let ev_sink = Arc::new(move |e: AudioEvent| match e {
            _ if current
                .upgrade()
                .is_none_or(|i| i.capture_gen.load(Ordering::SeqCst) != gen) => {}
            AudioEvent::Level { me, sys } => {
                if let Some(i) = weak.upgrade() {
                    i.bus.emit(AppEvent::Level(AudioLevel { me, sys }));
                }
            }
            AudioEvent::TargetLost => {
                tracing::warn!("audio target lost and not re-acquired within 3 s");
                if let Some(i) = weak.upgrade() {
                    i.set_audio_lost(true);
                }
            }
            AudioEvent::TargetRestored => {
                tracing::info!("audio target restored");
                if let Some(i) = weak.upgrade() {
                    i.set_audio_lost(false);
                }
            }
            AudioEvent::Mic(issue) => {
                tracing::info!(?issue, "microphone");
                if let Some(i) = weak.upgrade() {
                    i.set_mic_issue(issue);
                }
            }
            AudioEvent::System(issue) => {
                tracing::warn!(?issue, "system sound");
                if let Some(i) = weak.upgrade() {
                    i.set_system_issue(issue);
                }
            }
            AudioEvent::Dropped { stream, samples } => {
                tracing::warn!(?stream, samples, "audio dropped")
            }
            AudioEvent::TapRebuilt { reason } => tracing::info!(reason, "tap rebuilt"),
            AudioEvent::DeviceChanged => tracing::info!("audio device changed"),
        });
        let handle = self.deps.audio.lock().unwrap().start(
            &CaptureConfig {
                system,
                mic,
                aec: settings.audio.aec,
                mic_on: self.mic_on.load(Ordering::SeqCst),
            },
            frame_sink,
            ev_sink,
        );
        self.core().capture = Some(handle?);
        Ok(id)
    }

    fn auto_supported(&self, target: &Option<Target>, demo: bool) -> bool {
        !demo && matches!(target, Some(Target::App(_))) && self.deps.mic_probe.supported()
    }

    fn change_mic(self: &Arc<Self>, req: MicReq) -> Result<()> {
        let lang = self.deps.settings.get().ui.language;
        let mut out = Out::default();
        let mut spawn_auto: Option<(u64, bool)> = None;
        let (engines, flush_me) = {
            let mut c = self.core();
            match c.state.phase {
                SessionPhase::Recording | SessionPhase::Paused => {}
                _ if matches!(req, MicReq::Detected { .. }) => return Ok(()),
                SessionPhase::Idle => return Err(AppError::new(ErrorCode::SessionIdle)),
                _ => return Err(AppError::new(ErrorCode::SessionBusy)),
            }
            let (mode, want_on, unsupported) = match req {
                MicReq::Mode(MicMode::On) => (MicMode::On, Some(true), false),
                MicReq::Mode(MicMode::Off) => (MicMode::Off, Some(false), false),
                MicReq::Mode(MicMode::Auto) => {
                    let demo = c.state.demo;
                    if self.auto_supported(&c.mic_target, demo) {
                        (MicMode::Auto, None, false)
                    } else {
                        (MicMode::Auto, Some(true), true)
                    }
                }
                MicReq::Detected { on, gen } => {
                    if self.mic_gen.load(Ordering::SeqCst) != gen || c.state.mic_mode != MicMode::Auto {
                        return Ok(());
                    }
                    (MicMode::Auto, Some(on), false)
                }
            };
            let mut flush_me = false;
            if let Some(on) = want_on {
                if c.state.mic_on != on {
                    if let Some(cap) = c.capture.as_ref() {
                        cap.set_mic(on)?;
                    }
                    c.state.mic_on = on;
                    self.mic_on.store(on, Ordering::SeqCst);
                    let qa_out = c.qa.set_mic(on, now_mono_ns());
                    c.absorb_qa(qa_out, &mut out);
                    let at_s = c
                        .clock
                        .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
                    c.push_entry(CallEntry::Marker {
                        at_s,
                        text: mic_marker(on, lang).into(),
                    });
                    flush_me = !on;
                    out.events.push(AppEvent::Session(c.state.clone()));
                }
            }
            if !matches!(req, MicReq::Detected { .. }) {
                let gen = self.mic_gen.fetch_add(1, Ordering::SeqCst) + 1;
                if mode == MicMode::Auto && !unsupported {
                    spawn_auto = Some((gen, c.state.mic_on));
                }
                if c.state.mic_mode != mode || c.state.mic_auto_unsupported != unsupported {
                    c.state.mic_mode = mode;
                    c.state.mic_auto_unsupported = unsupported;
                    out.events.push(AppEvent::Session(c.state.clone()));
                }
            }
            (c.engines.clone(), flush_me)
        };
        if flush_me {
            if let Some(e) = engines.as_ref().and_then(|e| e.get(&Stream::Me)) {
                let _ = e.lock().unwrap().flush();
            }
        }
        self.flush(out);
        if let Some((gen, initial)) = spawn_auto {
            self.spawn_mic_auto(gen, initial);
        }
        Ok(())
    }

    fn spawn_mic_auto(self: &Arc<Self>, gen: u64, initial: bool) {
        let weak = self.weak.clone();
        let cfg = self.deps.mic_auto;
        let Some(target) = self.core().mic_target.clone() else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("lowk-mic-auto".into())
            .spawn(move || {
                let t0 = std::time::Instant::now();
                let mut deb = lowk_audio::mic_use::Debounce::new(initial, cfg.on_after_ms, cfg.off_after_ms);
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(cfg.poll_ms));
                    let Some(inner) = weak.upgrade() else { break };
                    if inner.mic_gen.load(Ordering::SeqCst) != gen
                        || matches!(
                            inner.core().state.phase,
                            SessionPhase::Idle | SessionPhase::Stopping
                        )
                    {
                        break;
                    }
                    let Some(raw) = inner.deps.mic_probe.app_holds_input(&target) else {
                        continue;
                    };
                    let now = t0.elapsed().as_millis() as u64;
                    if let Some(on) = deb.update(now, raw) {
                        if let Err(e) = inner.change_mic(MicReq::Detected { on, gen }) {
                            tracing::warn!(on, ?e, "auto microphone switch failed");
                            let actual = inner.core().state.mic_on;
                            deb =
                                lowk_audio::mic_use::Debounce::new(actual, cfg.on_after_ms, cfg.off_after_ms);
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(?e, "auto microphone poller not started");
        }
    }

    fn teardown(&self, t0: std::time::Instant) {
        let ms = || t0.elapsed().as_millis() as u64;
        let (capture, engines) = {
            let mut c = self.core();
            (c.capture.take(), c.engines.take())
        };
        self.step("audio");
        drop(capture);
        self.capture_gen.fetch_add(1, Ordering::SeqCst);
        tracing::info!(ms = ms(), "call stop: audio capture stopped");
        self.step("engine");
        if let Some(engines) = &engines {
            std::thread::scope(|sc| {
                for (stream, e) in engines.iter() {
                    sc.spawn(move || {
                        let mut e = e.lock().unwrap();
                        let _ = e.flush();
                        tracing::info!(ms = ms(), ?stream, "call stop: STT stream flushed");
                        let _ = e.stop();
                        tracing::info!(ms = ms(), ?stream, "call stop: STT worker stopped");
                    });
                }
            });
            self.snapshot_diag(engines);
        }
        self.step("corrector");
        let corr = self.core().corrector.take();
        if let Some(corr) = corr {
            corr.stop(CORRECTION_GRACE);
            tracing::info!(ms = ms(), "call stop: background corrections settled");
            let (corrected, skipped, lag) = corr.stats();
            if let Some(d) = self.core().last_diag.as_mut() {
                d.corrected = corrected;
                d.correction_skipped = skipped;
                d.correction_lag = lag;
            }
        }
        let mut c = self.core();
        c.rings = None;
        let left: Vec<SttEvent> = c.pending_journal.drain().map(|(_, v)| v).collect();
        for ev in left {
            c.push_entry(CallEntry::Final { event: ev });
        }
    }

    fn snapshot_diag(&self, engines: &Engines) {
        let mut streams = vec![];
        let (mut id, mut look) = (String::new(), 0);
        let mut backend: Option<String> = None;
        for (s, e) in engines.iter() {
            let e = e.lock().unwrap();
            id = e.descriptor().id.clone();
            look = look.max(e.lookahead_ms());
            if let Some(b) = e.backend() {
                if backend
                    .as_deref()
                    .is_none_or(|o| !lowk_types::stt::backend_is_cpu(o))
                {
                    backend = Some(b);
                }
            }
            if let Some(d) = e.stats() {
                streams.push(StreamDiag { stream: *s, ..d });
            }
        }
        streams.sort_by_key(|d| d.stream as u8);
        let (corrected, skipped, lag) = self
            .core()
            .corrector
            .as_ref()
            .map_or((0, 0, Percentiles::default()), |c| c.stats());
        self.core().last_diag = Some(SttDiagnostics {
            engine: id,
            lookahead_ms: look,
            streams,
            corrected,
            correction_skipped: skipped,
            correction_lag: lag,
            cpu_fallback: backend.as_deref().is_some_and(lowk_types::stt::backend_is_cpu),
            backend,
        });
    }

    fn ingest(&self, ev: SttEvent) {
        self.ingest_inner(ev, false);
    }

    fn ingest_inner(&self, mut ev: SttEvent, from_engine: bool) {
        ev.text = lowk_types::text::clean_speech(&ev.text);
        if ev.text.is_empty() && ev.kind != SttKind::Final {
            return;
        }
        let mut out = Out::default();
        let mut job = None;
        let corr;
        {
            let mut c = self.core();
            if c.state.phase == SessionPhase::Idle {
                return;
            }
            let Some(clock) = c.clock else { return };
            if ev.kind == SttKind::Final {
                tracing::info!(target: "lowk_session::lang", stream = ?ev.stream, utt = ev.utt, rev = ev.rev,
                    lang = ev.lang.as_deref().unwrap_or("none"), lang_src = ev.lang_src.as_deref().unwrap_or("none"),
                    chosen = %c.allowed_langs.join(","), outside = language_outside(ev.lang.as_deref(), &c.allowed_langs), "live final");
            }
            if from_engine && !echo_guard_off() && !ev.text.is_empty() {
                c.echo.note_system(&ev);
                match c.echo.screen(ev.clone()) {
                    Some(kept) => ev = kept,
                    None => ev.text.clear(),
                }
            }
            if ev.text.is_empty() && c.transcript.get(ev.stream, ev.utt).is_none() {
                return;
            }
            if c.transcript.apply(&ev, &clock) == Applied::Stale {
                return;
            }
            if c.lost_since.is_some() {
                c.lost_since = Some(Instant::now());
            }
            out.events.push(AppEvent::Stt(ev.clone()));
            let qa = c.qa.on_stt(&ev);
            c.absorb_qa(qa, &mut out);
            corr = c.corrector.clone();
            if ev.kind == SttKind::Final && !ev.text.is_empty() {
                let cut = if from_engine && corr.is_some() {
                    c.rings
                        .as_ref()
                        .and_then(|r| r.get(&ev.stream))
                        .and_then(|r| r.lock().unwrap().cut(ev.t_start_ns, ev.t_audio_end_ns))
                } else {
                    None
                };
                if let Some(pcm) = cut {
                    c.pending_journal.insert((ev.stream, ev.utt), ev.clone());
                    c.push_entry(CallEntry::Final { event: ev.clone() });
                    job = Some(CorrectionJob {
                        stream: ev.stream,
                        utt: ev.utt,
                        rev: ev.rev,
                        t_start_ns: ev.t_start_ns,
                        t_audio_end_ns: ev.t_audio_end_ns,
                        pcm,
                        original: ev.text.clone(),
                        lang: c.corr_lang.clone(),
                        allowed: c.allowed_langs.clone(),
                    });
                } else {
                    c.push_entry(CallEntry::Final { event: ev.clone() });
                }
                if ev.t_emit_ns >= c.last_materialize + MATERIALIZE_EVERY_NS {
                    c.last_materialize = ev.t_emit_ns;
                    let failed = c.recorder.as_mut().and_then(|r| r.materialize().err());
                    if let Some(err) = &failed {
                        tracing::warn!(?err, "call file write failed");
                    }
                    if failed.is_some() && !c.materialize_failing {
                        out.events.push(AppEvent::Notice(ErrorCode::Io));
                    }
                    c.materialize_failing = failed.is_some();
                }
            }
        }
        self.flush(out);
        if let (Some(job), Some(corr)) = (job, corr) {
            let backlog = self.backlog_ms(job.stream);
            let (stream, utt) = (job.stream, job.utt);
            let sink: Arc<dyn CorrectionSink> = Arc::new(SessionSink(self.weak.clone()));
            if !corr.submit(job, sink, backlog) {
                self.apply_correction(stream, utt, None, None, "skipped", None);
            }
        }
    }

    fn backlog_ms(&self, stream: Stream) -> u32 {
        let engines = self.core().engines.clone();
        engines
            .and_then(|e| e.get(&stream).map(|e| e.lock().unwrap().backlog_ms()))
            .unwrap_or(0)
    }

    fn apply_correction(
        &self,
        stream: Stream,
        utt: UttId,
        rev: Option<u32>,
        lang: Option<String>,
        reason: &str,
        result: Option<SttEvent>,
    ) {
        let mut out = Out::default();
        {
            let mut c = self.core();
            let orig = c.pending_journal.remove(&(stream, utt));
            let (result, reason) = match result {
                Some(ev) if !echo_guard_off() => match c.echo.screen(ev) {
                    Some(kept) => (Some(kept), reason),
                    None => (None, "echo"),
                },
                other => (other, reason),
            };
            let clock = c.clock;
            let applied = match (&result, clock) {
                (Some(ev), Some(clock)) => c.transcript.apply(ev, &clock) != Applied::Stale,
                _ => false,
            };
            let rev = rev.or_else(|| orig.as_ref().map(|o| o.rev + 1)).unwrap_or(0);
            tracing::info!(target: "lowk_session::lang", ?stream, utt, rev,
                lang = lang.as_deref().unwrap_or("none"), lang_src = if lang.is_some() { "whisper" } else { "none" },
                chosen = %c.allowed_langs.join(","), outside = language_outside(lang.as_deref(), &c.allowed_langs),
                accepted = applied, reason = if result.is_some() && !applied { "stale" } else { reason }, "correction decision");
            if stream == Stream::Me {
                if let Some(ev) = result.as_ref().filter(|_| applied) {
                    let qa = c.qa.correct(ev);
                    c.absorb_qa(qa, &mut out);
                }
            }
            match (applied, result, orig) {
                (true, Some(ev), _) => {
                    out.events.push(AppEvent::Stt(ev.clone()));
                    c.push_entry(CallEntry::Final { event: ev });
                }
                (_, _, Some(o)) => c.push_entry(CallEntry::Final { event: o }),
                _ => {}
            }
        }
        self.flush(out);
    }

    fn rewind(&self, ask_gen: u64, cursor: u64) {
        let mut c = self.core();
        if c.ask_gen == ask_gen {
            c.llm_cursor = cursor;
        }
    }

    fn qa_begin(
        &self,
        qa_id: QaId,
        req_id: ReqId,
        question: &str,
        origin: Option<QaOrigin>,
        armed_at: MonoNs,
    ) {
        let mut out = Out::default();
        {
            let mut c = self.core();
            if c.state.scenario == Some(Scenario::Assist) {
                let o = c.qa.arm(qa_id, question.to_owned(), String::new(), armed_at);
                c.absorb_qa(o, &mut out);
            }
            c.pending_q.insert(qa_id, question.to_owned());
            if let Some(o) = origin {
                c.pending_origin.insert(qa_id, o);
            }
        }
        out.events.push(AppEvent::Llm(LlmEvent::Start { req_id, qa_id }));
        self.flush(out);
    }

    fn qa_finish(
        &self,
        qa_id: QaId,
        req_id: ReqId,
        outcome: QaOutcome<'_>,
        armed_at: MonoNs,
        error: Option<AppError>,
    ) {
        let QaOutcome {
            template,
            model,
            answer,
            truncated,
            usage,
            images,
        } = outcome;
        let answer = lowk_types::text::strip_citations(&answer);
        let mut out = Out::default();
        {
            let mut c = self.core();
            let question = c.pending_q.remove(&qa_id).unwrap_or_default();
            let origin = c.pending_origin.remove(&qa_id);
            if let Some(clock) = c.clock {
                let range = format!(
                    "{}-{}",
                    clock.offset_label(c.range_from),
                    clock.offset_label(armed_at)
                );
                c.range_from = armed_at;
                let at_s = (clock.offset_ns(armed_at) / 1_000_000_000) as u32;
                c.record_images(&qa_id, at_s, &question, &images);
                c.push_entry(CallEntry::Qa {
                    id: qa_id,
                    at_s,
                    template: template.into(),
                    model: model.into(),
                    range,
                    question: question.clone(),
                    answer: answer.clone(),
                    origin,
                });
                if let Some(mine) = c.held_answers.remove(&qa_id) {
                    c.push_entry(mine);
                }
            }
            c.qa.set_hint(&qa_id, answer);
        }
        if let Some(error) = error {
            out.events.push(AppEvent::Llm(LlmEvent::Error { req_id, error }));
        } else {
            out.events.push(AppEvent::Llm(LlmEvent::Done {
                req_id,
                truncated,
                usage,
            }));
        }
        self.flush(out);
    }

    fn run_demo(self: Arc<Self>, t0: MonoNs, wall: i64) {
        let pacer = Pacer {
            cancel: self.cancel.clone(),
            paused: self.paused.clone(),
            pace: self.deps.demo_pace,
        };
        let ids = |qa: u32| {
            (
                Ulid::from_parts(wall as u64, u128::from(qa)),
                Ulid::from_parts(wall as u64, 1000 + u128::from(qa)),
            )
        };
        let finished = ReplaySource::demo().run(&pacer, &mut |item: &ReplayItem| match &item.kind {
            ReplayKind::Stt(ev) => self.ingest(rebase(ev, t0)),
            ReplayKind::HintStart { qa, question } => {
                let (q, r) = ids(*qa);
                self.qa_begin(
                    q,
                    r,
                    question,
                    Some(QaOrigin::System),
                    t0 + item.at_ms * NS_PER_MS,
                );
            }
            ReplayKind::HintDelta { qa, text } => {
                self.bus.emit(AppEvent::Llm(LlmEvent::Delta {
                    req_id: ids(*qa).1,
                    text: text.clone(),
                }));
            }
            ReplayKind::HintDone { qa, answer } => {
                let (q, r) = ids(*qa);
                self.qa_finish(
                    q,
                    r,
                    QaOutcome {
                        template: "brief",
                        model: "demo",
                        answer: answer.clone(),
                        truncated: false,
                        usage: None,
                        images: vec![],
                    },
                    t0 + item.at_ms * NS_PER_MS,
                    None,
                );
            }
        });
        if finished {
            self.demo_done.store(true, Ordering::SeqCst);
        }
    }
}

fn last_source_patch(used: &Target) -> Option<SettingsPatch> {
    let mut value = serde_json::to_value(used).ok()?;
    if matches!(used, Target::WholeSystem) {
        value
            .as_object_mut()?
            .insert("id".into(), serde_json::Value::Null);
    }
    Some(SettingsPatch(
        serde_json::json!({ "audio": { "last_source": value } }),
    ))
}

fn echo_guard_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOWK_ECHO_GUARD").is_ok_and(|v| v == "off"))
}

fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn rfc3339(wall_ms: i64) -> String {
    use ::time::format_description::well_known::Rfc3339;
    ::time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(wall_ms) * 1_000_000)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".into())
}

fn default_title(wall_ms: i64, demo: bool) -> String {
    let utc = ::time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(wall_ms) * 1_000_000)
        .unwrap_or(::time::OffsetDateTime::UNIX_EPOCH);
    let offset = lowk_types::clock::local_offset_secs()
        .and_then(|s| ::time::UtcOffset::from_whole_seconds(s).ok())
        .or_else(|| ::time::UtcOffset::local_offset_at(utc).ok())
        .unwrap_or(::time::UtcOffset::UTC);
    default_title_at(wall_ms, demo, offset)
}

fn default_title_at(wall_ms: i64, demo: bool, offset: ::time::UtcOffset) -> String {
    let format = ::time::format_description::parse_borrowed::<2>("[year]-[month]-[day] [hour]:[minute]")
        .expect("valid title format");
    let d = ::time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(wall_ms) * 1_000_000)
        .unwrap_or(::time::OffsetDateTime::UNIX_EPOCH)
        .to_offset(offset)
        .format(&format)
        .unwrap_or_else(|_| "1970-01-01 00:00".into());
    if demo {
        format!("Demo {d}")
    } else {
        format!("Call {d}")
    }
}

#[cfg(test)]
mod targeted_tests {
    use super::*;

    #[test]
    fn a_state_built_before_stop_does_not_come_back_after_stopping() {
        let session = Session::new(SessionDeps::new(
            Arc::new(lowk_types::fakes::InlineMainThread),
            Arc::new(lowk_types::fakes::NoopRetriever),
            Arc::new(lowk_types::fakes::MemSettingsStore::default()),
        ));
        let send = |phase| {
            let mut state = session.inner.core().state.clone();
            state.phase = phase;
            session.inner.flush(Out {
                events: vec![AppEvent::Session(state)],
                qa: vec![],
            });
        };
        let rx = session.subscribe();
        let _stopping = session.inner.arm_stop_guard();
        send(SessionPhase::Stopping);
        send(SessionPhase::Recording);
        assert_eq!(session.state().phase, SessionPhase::Stopping);
        assert!(rx
            .try_iter()
            .all(|e| matches!(e, AppEvent::Session(s) if s.phase == SessionPhase::Stopping)));
    }

    #[test]
    fn no_stop_guard_is_armed_while_an_automatic_stop_is_not_due() {
        let settings = lowk_types::fakes::MemSettingsStore::default();
        let mut s = settings.get();
        s.audio.stop_after_lost_min = 1;
        let session = Session::new(SessionDeps::new(
            Arc::new(lowk_types::fakes::InlineMainThread),
            Arc::new(lowk_types::fakes::NoopRetriever),
            Arc::new(lowk_types::fakes::MemSettingsStore::new(s)),
        ));
        session.inner.core().lost_since = Some(Instant::now());
        session.inner.watch.lock().unwrap().step = "untouched";
        assert!(!session.inner.auto_stop_if_due());
        assert_eq!(session.inner.watch.lock().unwrap().step, "untouched");
    }

    #[test]
    fn remembering_whole_system_removes_a_previous_app_id() {
        let settings = Settings::default();
        let app = settings
            .apply_patch(&last_source_patch(&Target::App("com.google.Chrome".into())).unwrap())
            .unwrap();
        let system = app
            .apply_patch(&last_source_patch(&Target::WholeSystem).unwrap())
            .unwrap();
        assert_eq!(system.audio.last_source, Some(Target::WholeSystem));
    }

    #[test]
    fn default_title_uses_the_supplied_local_offset() {
        let wall_ms = 1_793_730_180_000;
        let offset = ::time::UtcOffset::from_hms(3, 0, 0).unwrap();
        assert_eq!(default_title_at(wall_ms, false, offset), "Call 2026-11-03 21:23");
        assert_eq!(default_title_at(wall_ms, true, offset), "Demo 2026-11-03 21:23");
    }
}

#[cfg(test)]
mod language_measurement_tests {
    use super::language_outside;
    #[test]
    fn outside_uses_only_known_languages() {
        let chosen = vec!["ru".into(), "en".into()];
        assert!(language_outside(Some("uk"), &chosen));
        assert!(!language_outside(Some("en"), &chosen));
        assert!(!language_outside(None, &chosen));
    }
}
