//! The `Session` coordinator and its state machine
//! (Idle -> Starting -> Recording <-> Paused -> Stopping -> Idle).
use crate::bus::EventBus;
use crate::deps::{AskPhases, CallRecorder, HintRequest, SessionDeps};
use crate::echo::EchoGuard;
use crate::lazy_engine::LazyEngine;
use crate::qa::{ClosedAnswer, QaOutput, QaTracker};
use crate::replay::{rebase, Pacer, ReplayItem, ReplayKind, ReplaySource};
use crate::transcript::{Applied, TranscriptBuf};
use lowk_audio::{AudioEvent, CaptureConfig, CaptureHandle, FrameSink};
use lowk_stt::ring::PcmRing;
use lowk_stt::{CorrectionJob, CorrectionSink, Corrector, SttConfig, SttEngine};
use lowk_types::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const NS_PER_MS: u64 = 1_000_000;
/// Journal -> `.md` cadence (call time).
const MATERIALIZE_EVERY_NS: u64 = 20_000_000_000;

const BEHIND_POLL: Duration = Duration::from_secs(1);
const BEHIND_SHOW_MS: u32 = 3_000;
const BEHIND_HIDE_MS: u32 = 2_000;

pub(crate) fn behind_state(prev: SttBehind, backlog_ms: u32, dropped: bool) -> SttBehind {
    let limit = if prev.seconds > 0 {
        BEHIND_HIDE_MS
    } else {
        BEHIND_SHOW_MS
    };
    SttBehind {
        seconds: if backlog_ms >= limit {
            (backlog_ms + 500) / 1000
        } else {
            0
        },
        dropped: prev.dropped || dropped,
    }
}

/// How much of the transcript «Зафиксировать» keeps.
pub const PIN_WINDOW_S: u32 = 60;

/// The transcript marker for a microphone switch, in the UI language (Russian unless English is chosen).
pub fn mic_marker(on: bool, lang: UiLanguage) -> &'static str {
    match (lang, on) {
        (UiLanguage::En, true) => "Microphone on",
        (UiLanguage::En, false) => "Microphone off",
        (_, true) => "Микрофон включён",
        (_, false) => "Микрофон выключен",
    }
}

/// A request to change the microphone of the running call.
#[derive(Clone, Copy)]
enum MicReq {
    /// The user's choice (button, bind, settings).
    Mode(MicMode),
    /// The auto poller saw the call app start / stop holding the microphone.
    Detected { on: bool, gen: u64 },
}

/// Allowed phase transitions.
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

type SharedEngine = Arc<Mutex<Box<dyn SttEngine>>>;
type Engines = Arc<HashMap<Stream, SharedEngine>>;
type Rings = Arc<HashMap<Stream, Mutex<PcmRing>>>;

/// Seconds of audio kept per stream for background correction.
const RING_SECONDS: u32 = 90;
/// How long `stop` waits for outstanding corrections before keeping the live text.
const CORRECTION_GRACE: std::time::Duration = std::time::Duration::from_secs(4);

struct Core {
    state: SessionState,
    clock: Option<SessionClock>,
    transcript: TranscriptBuf,
    qa: QaTracker,
    /// S4: drops Me speech that is only the speakers' echo of System speech.
    echo: EchoGuard,
    recorder: Option<Box<dyn CallRecorder>>,
    saved_shots: HashMap<u64, String>,
    capture: Option<Box<dyn CaptureHandle>>,
    engines: Option<Engines>,
    /// Background correction (local engines): audio rings, the worker, and finals whose
    /// journal write waits for the corrected text.
    rings: Option<Rings>,
    corrector: Option<Arc<dyn Corrector>>,
    corr_lang: Option<String>,
    allowed_langs: Vec<String>,
    pending_journal: HashMap<(Stream, UttId), SttEvent>,
    last_diag: Option<SttDiagnostics>,
    threads: Vec<JoinHandle<()>>,
    demo_thread: Option<JoinHandle<()>>,
    /// First transcript seq not yet sent to the LLM.
    llm_cursor: u64,
    /// Start of the transcript range the next Q&A covers (call-relative ns base).
    range_from: MonoNs,
    last_materialize: MonoNs,
    materialize_failing: bool,
    pending_q: HashMap<QaId, String>,
    pending_origin: HashMap<QaId, QaOrigin>,
    /// Folder of the call being recorded (retrieval scope, local-only policy).
    folder: FolderRef,
    /// Chunk ids already sent to the model in this call, and whether a first Ask succeeded.
    sent_chunks: Vec<String>,
    /// Documents numbered for citations in this call, in order of first appearance (number = index + 1).
    cite_docs: Vec<(RefKind, Ulid)>,
    asked: bool,
    last_meta: Option<CallMeta>,
    stt_errors: Vec<SttError>,
    /// A local engine is still loading its model (mirrors `AppEvent::SttLoading`).
    stt_loading: bool,
    /// The system source of this call (what «auto» watches for microphone use).
    mic_target: Option<Target>,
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
            },
            clock: None,
            transcript: TranscriptBuf::default(),
            qa: QaTracker::default(),
            echo: EchoGuard::default(),
            recorder: None,
            saved_shots: HashMap::new(),
            capture: None,
            engines: None,
            rings: None,
            corrector: None,
            corr_lang: None,
            allowed_langs: vec![],
            pending_journal: HashMap::new(),
            last_diag: None,
            threads: vec![],
            demo_thread: None,
            llm_cursor: 0,
            range_from: 0,
            last_materialize: 0,
            materialize_failing: false,
            pending_q: HashMap::new(),
            pending_origin: HashMap::new(),
            folder: FolderRef::Unsorted,
            sent_chunks: vec![],
            cite_docs: vec![],
            asked: false,
            last_meta: None,
            stt_errors: vec![],
            stt_loading: false,
            mic_target: None,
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

    /// Stores the screenshots an answer was asked about next to the call and links them to the Q&A
    /// (`source=ask:<qa id>`, the question as caption). A failed write is logged, never fatal.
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
                tracing::warn!(?err, "call journal write failed");
            }
        }
    }

    /// Journals closed answers and returns the updates to publish.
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
            self.push_entry(CallEntry::MyAnswer { qa_id, at_s, text });
        }
        out.qa.extend(o.updates);
    }
}

/// Things to publish after the core lock is released.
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
    /// Microphone gate: while false, Me frames are dropped before STT and correction (system audio is untouched).
    mic_on: Arc<AtomicBool>,
    /// Generation of the auto-microphone poller: bumped on every call start and mode change, which retires
    /// the previous poller thread.
    mic_gen: AtomicU64,
    demo_done: AtomicBool,
    /// Cancel flag of the Ask being generated.
    ask_cancel: Mutex<Option<Arc<AtomicBool>>>,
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
            i.core().stt_errors.push(e.clone());
            i.bus.emit(AppEvent::SttError(e));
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
        Self {
            inner: Arc::new_cyclic(|weak| Inner {
                weak: weak.clone(),
                deps,
                bus: EventBus::default(),
                core: Mutex::new(Core::new()),
                qa_subs: Mutex::new(vec![]),
                cancel: Arc::new(AtomicBool::new(false)),
                paused: Arc::new(AtomicBool::new(false)),
                mic_on: Arc::new(AtomicBool::new(true)),
                mic_gen: AtomicU64::new(0),
                demo_done: AtomicBool::new(false),
                ask_cancel: Mutex::new(None),
            }),
        }
    }

    /// Bus events (state, stt segments, llm stream, levels).
    pub fn subscribe(&self) -> Receiver<AppEvent> {
        self.inner.bus.subscribe()
    }
    pub fn add_sink(&self, sink: Arc<dyn EventSink>) {
        self.inner.bus.add_sink(sink)
    }
    /// «Мой ответ» updates (text so far / closed); also published as `AppEvent::MyAnswer`.
    pub fn subscribe_qa(&self) -> Receiver<QaUpdate> {
        let (tx, rx) = channel();
        self.inner.qa_subs.lock().unwrap().push(tx);
        rx
    }

    /// Pre-connects the LLM provider (TLS) for Asks in `folder`. Blocking; call from a thread.
    pub fn warm_hints(&self, folder: &FolderRef) {
        self.inner.deps.hints.warm(folder);
    }

    pub fn state(&self) -> SessionState {
        self.inner.core().state.clone()
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        let c = self.inner.core();
        SessionSnapshot {
            state: c.state.clone(),
            clock: c.clock,
            transcript: c.transcript.lines(),
            queue: QueueState::default(),
        }
    }

    /// Feeds an STT event as if an engine emitted it (tests, dev tools).
    #[doc(hidden)]
    pub fn inject_stt(&self, ev: SttEvent) {
        self.inner.ingest(ev);
    }

    /// Like [`Session::inject_stt`] but through the live-engine path (echo guard, correction).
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
    /// Latency percentiles per stream (live while recording, last values afterwards).
    pub fn stt_diagnostics(&self) -> Option<SttDiagnostics> {
        let engines = self.inner.core().engines.clone();
        if let Some(e) = engines {
            self.inner.snapshot_diag(&e);
        }
        self.inner.core().last_diag.clone()
    }
    /// True while a local engine is still loading its model.
    pub fn stt_loading(&self) -> bool {
        self.inner.core().stt_loading
    }
    pub fn stt_errors(&self) -> Vec<SttError> {
        self.inner.core().stt_errors.clone()
    }

    /// Blocks until the demo script has played to the end (or was cancelled).
    pub fn wait_demo(&self) {
        let h = self.inner.core().demo_thread.take();
        if let Some(h) = h {
            let _ = h.join();
        }
    }
    pub fn demo_finished(&self) -> bool {
        self.inner.demo_done.load(Ordering::SeqCst)
    }

    /// Save newly captured screenshots immediately while keeping them queued for Ask.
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

    /// Mark the current call position. Returns false when no call is active.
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

    /// «Зафиксировать»: keeps the last [`PIN_WINDOW_S`] seconds of the transcript in the call (no LLM here; the
    /// result after Stop classifies it). Returns false when no call is active.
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
            *c = Core {
                last_meta: None,
                last_materialize: t0_mono,
                range_from: t0_mono,
                clock: Some(clock),
                folder: o.folder.clone().unwrap_or(FolderRef::Unsorted),
                state: c.state.clone(),
                ..Core::new()
            };
            c.state.demo = o.demo;
            c.state.scenario = o.scenario;
            c.state.call = None;
            // New call: the folder preset (inherit = the global setting) decides whether the microphone starts on.
            let folder = o.folder.clone().unwrap_or(FolderRef::Unsorted);
            let mode = (inner.deps.folder_mic)(&folder).resolve(settings.audio.record_mic);
            let target = settings.audio.start_source(o.system.as_ref());
            // auto starts with the microphone closed; without detection it records like "on"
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
                    let _ = r.finish();
                }
                inner.core().set_phase(SessionPhase::Idle, &mut out);
                inner.flush(out);
                return Err(e);
            }
        };
        let mut out = Out::default();
        {
            let mut c = inner.core();
            c.state.call = Some(call_id);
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
                    }
                    if inner.cancel.load(Ordering::SeqCst) {
                        return;
                    }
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

    /// Turns the microphone on/off during a recording without stopping it: the capture backend releases (or
    /// reopens) the input device, Me frames are dropped before STT meanwhile, the system stream keeps running,
    /// AEC is bypassed while off, the open Me utterance is flushed, and a marker line
    /// («Микрофон выключен/включён») lands in the call at the current call time. A no-op when already in that state.
    /// A manual switch leaves «auto» (the choice becomes plain on / off).
    pub fn set_mic_enabled(&self, on: bool) -> Result<()> {
        self.set_mic_mode(if on { MicMode::On } else { MicMode::Off })
    }

    /// Chooses the microphone mode of the running call. `Auto` records the microphone only while the selected
    /// call app holds an input stream (polled ~1 Hz with hysteresis); with a whole-system source or without OS
    /// support it behaves like `On` and `SessionState::mic_auto_unsupported` says so.
    pub fn set_mic_mode(&self, mode: MicMode) -> Result<()> {
        self.inner.change_mic(MicReq::Mode(mode))
    }

    pub fn pause(&self) -> Result<()> {
        self.inner.pause_resume(true)
    }
    pub fn resume(&self) -> Result<()> {
        self.inner.pause_resume(false)
    }

    pub fn stop(&self) -> Result<()> {
        let inner = &self.inner;
        let t0 = std::time::Instant::now();
        let ms = |t: std::time::Instant| t.elapsed().as_millis() as u64;
        tracing::info!("call stop: pressed");
        let mut out = Out::default();
        {
            let mut c = inner.core();
            match c.state.phase {
                SessionPhase::Idle => return Err(AppError::new(ErrorCode::SessionIdle)),
                SessionPhase::Starting | SessionPhase::Stopping => {
                    return Err(AppError::new(ErrorCode::SessionBusy))
                }
                _ => c.set_phase(SessionPhase::Stopping, &mut out),
            }
        }
        inner.flush(out);
        // The Stopping event is what hides the overlay (see `visibility::apply`): everything below is
        // finalization that must never keep the window on screen.
        tracing::info!(
            ms = ms(t0),
            "call stop: Stopping announced (the overlay hides now)"
        );

        // Stop sources first (engines flush their open utterance -> finals).
        inner.cancel.store(true, Ordering::SeqCst);
        inner.teardown(t0);
        let (demo, threads) = {
            let mut c = inner.core();
            (c.demo_thread.take(), std::mem::take(&mut c.threads))
        };
        for h in demo.into_iter().chain(threads) {
            let _ = h.join();
        }
        tracing::info!(ms = ms(t0), "call stop: worker threads joined");
        // Screenshots queued during this call must not leak into the next one.
        inner.deps.shots.clear();
        inner.core().saved_shots.clear();

        let mut out = Out::default();
        let recorder = {
            let mut c = inner.core();
            let o = c.qa.close(CloseReason::SessionEnd);
            c.absorb_qa(o, &mut out);
            c.recorder.take()
        };
        let res = match recorder {
            Some(r) => r.finish(),
            None => Ok(None),
        };
        tracing::info!(ms = ms(t0), ok = res.is_ok(), "call stop: call file written");
        {
            let mut c = inner.core();
            if let Ok(m) = &res {
                c.last_meta = m.clone();
            }
            c.state.call = None;
            c.state.demo = false;
            c.set_phase(SessionPhase::Idle, &mut out);
        }
        inner.flush(out);
        tracing::info!(ms = ms(t0), "call stop: done (Idle)");
        res.map(|_| ())
    }

    /// Stops the Ask being generated (the overlay shows no error for a cancel).
    pub fn cancel_ask(&self) {
        if let Some(f) = self.inner.ask_cancel.lock().unwrap().as_ref() {
            f.store(true, Ordering::SeqCst);
        }
    }

    /// Explicitly finishes the current «Мой ответ» collection.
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

    /// Ask the AI. Returns the new Q&A id at once; the answer streams as
    /// `AppEvent::Llm` events from a worker thread.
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
        let (delta, prev_cursor, question, origin, my_answer, folder, call, first_turn, sent, cite_docs) = {
            let mut c = inner.core();
            match c.state.phase {
                SessionPhase::Recording | SessionPhase::Paused => {}
                SessionPhase::Idle => return Err(AppError::new(ErrorCode::SessionIdle)),
                _ => return Err(AppError::new(ErrorCode::SessionBusy)),
            }
            let delta = if template.id == "recap" {
                let now_s = c
                    .clock
                    .map_or(0, |k| (k.offset_ns(now_mono_ns()) / 1_000_000_000) as u32);
                c.transcript.recap(now_s)
            } else {
                c.transcript.snapshot_for_ask(c.llm_cursor)
            };
            let prev = c.llm_cursor;
            if template.id != "recap" {
                c.llm_cursor = c.transcript.next_seq();
            }
            let typed = req.typed_text.clone().filter(|t| !t.trim().is_empty());
            let (question, origin) = match typed {
                Some(t) => (Some(t), Some(QaOrigin::Typed)),
                None => {
                    let pick = |sys_only: bool| {
                        delta
                            .iter()
                            .rev()
                            // the line still being spoken counts: Ask never waits for a final
                            .find(|l| !sys_only || l.stream == Stream::System)
                            .map(|l| l.text.clone())
                    };
                    match pick(true) {
                        Some(t) => (Some(t), Some(QaOrigin::System)),
                        None => (pick(false), Some(QaOrigin::Me)),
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
                question.unwrap_or_default(),
                origin,
                my,
                c.folder.clone(),
                c.state.call,
                !c.asked,
                c.sent_chunks.clone(),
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
                let fail = |error: AppError| {
                    let mut c = me.core();
                    c.llm_cursor = prev_cursor;
                    c.pending_q.remove(&qa_id);
                    c.pending_origin.remove(&qa_id);
                    c.qa.discard(&qa_id);
                    drop(c);
                    me.bus.emit(AppEvent::Llm(LlmEvent::Error { req_id, error }));
                };
                // Local-only policy and key checks come first: a refused Ask retrieves and sends nothing.
                let t_pre = Instant::now();
                let cloud = match me.deps.hints.preflight(&folder) {
                    Ok(c) => c,
                    Err(e) => return fail(e),
                };
                let preflight_ms = t_pre.elapsed().as_millis() as u64;
                let t_shots = Instant::now();
                // Screenshots of the queue go with this Ask (after the policy checks: a refused Ask leaves
                // the queue untouched). A vision template with an empty queue grabs the active display once.
                let mut images = me.deps.shots.peek();
                if images.is_empty() && template.vision {
                    images = me.deps.shots.capture_if_empty();
                }
                let shots_ms = t_shots.elapsed().as_millis() as u64;
                // Nothing typed and nothing said since the last Ask: the Q&A (and the image caption) still
                // records what was asked, so the callout is never an empty question.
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
                let pack = match &folder {
                    _ if template.id == "recap" => ContextPack::default(),
                    FolderRef::User(fid) => me
                        .deps
                        .retriever
                        .retrieve_pack(&RetrievalQuery {
                            text: question.clone(),
                            scope: RetrievalScope {
                                folder: Some(*fid),
                                call,
                                all_folders: false,
                            },
                            budget_tokens: settings.docs.retrieved_budget_tokens,
                            exclude: sent.clone(),
                            cloud_provider: cloud,
                            pinned_budget_tokens: settings.docs.pinned_budget_tokens,
                            include_folder_context: first_turn,
                            include_previous_calls: true,
                        })
                        .unwrap_or_else(|e| {
                            tracing::warn!(?e, "retrieval failed; asking without context");
                            ContextPack::default()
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
                    sent_chunk_ids: sent,
                    cite_docs,
                    folder: folder.clone(),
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
                let mut sources = |s: Vec<SourceRef>, withheld: u32| {
                    me.bus.emit(AppEvent::Llm(LlmEvent::Meta {
                        req_id,
                        model: me.deps.hints.model(),
                        images: n_images,
                    }));
                    me.bus.emit(AppEvent::Llm(LlmEvent::Sources {
                        req_id,
                        sources: s,
                        withheld,
                    }));
                };
                let mut deltas = |t: &str| {
                    me.bus.emit(AppEvent::Llm(LlmEvent::Delta {
                        req_id,
                        text: t.to_owned(),
                    }));
                };
                match me.deps.hints.generate_ex(&hint_req, &mut sources, &mut deltas) {
                    Ok(out) => {
                        {
                            let mut c = me.core();
                            c.asked = true;
                            c.sent_chunks.extend(out.sent_chunk_ids.iter().cloned());
                            c.cite_docs = out.cite_docs.clone();
                        }
                        // A cancelled Ask keeps the queue (nothing was really asked).
                        let images = if hint_req.cancelled.load(Ordering::SeqCst) {
                            vec![]
                        } else {
                            out.images.clone()
                        };
                        if !images.is_empty() {
                            let ids: Vec<u64> = images.iter().map(|i| i.id).collect();
                            me.deps.shots.consume(&ids);
                        }
                        me.qa_finish(
                            qa_id,
                            req_id,
                            &template.id,
                            &me.deps.hints.model(),
                            out.answer,
                            out.truncated,
                            out.usage,
                            images,
                            now_mono_ns(),
                            hint_req.cancelled.load(Ordering::SeqCst),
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

impl Inner {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap()
    }

    fn flush(&self, out: Out) {
        self.bus.emit_all(out.events);
        if !out.qa.is_empty() {
            let mut subs = self.qa_subs.lock().unwrap();
            for u in out.qa {
                subs.retain(|s| s.send(u.clone()).is_ok());
                self.bus.emit(AppEvent::MyAnswer(u));
            }
        }
    }

    fn pause_resume(&self, pause: bool) -> Result<()> {
        let mut out = Out::default();
        {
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
            c.set_phase(to, &mut out);
        }
        self.flush(out);
        Ok(())
    }

    /// Persists the source of this call so the next «new call» preselects it.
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

    /// Opens the call, engines and capture (or just the call for demo).
    fn setup(self: &Arc<Self>, o: &StartOpts, settings: &Settings) -> Result<CallId> {
        let clock = self.core().clock.expect("clock set in start");
        let wall = clock.t0_wall_ms;
        let (me_label, sys_label) = match settings.ui.language {
            UiLanguage::En => ("Me", "System"),
            _ => ("Я", "Система"),
        };
        let system = settings.audio.start_source(o.system.as_ref());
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
        // Languages of this call: the picked set (or the remembered / default one), limited to what the
        // engine decodes. Drives decoder hints, the foreign-letter guard, Whisper correction and the frontmatter.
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
        let langs = lowk_types::langpolicy::resolve(requested, &settings.stt.languages, &engine_langs);
        self.core().allowed_langs = langs.clone();
        let new_call = NewCall {
            title: o.title.clone().unwrap_or_else(|| default_title(wall, o.demo)),
            folder: o.folder.clone().unwrap_or(FolderRef::Unsorted),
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
        // `audio.keep_audio`: the call's frames are saved next to the transcript (re-transcription input).
        let keep: Option<crate::deps::AudioTap> = if settings.audio.keep_audio {
            self.core().recorder.as_mut().and_then(|r| r.keep_audio(clock))
        } else {
            None
        };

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
        self.watch_engines(&engines);

        // Background correction (engine #2): local engines only, never required.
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
            // Microphone off: the Me stream goes nowhere (no STT, no correction ring); System is untouched.
            if f.stream == Stream::Me && !mic_on.load(Ordering::Relaxed) {
                return;
            }
            if let Some(k) = &keep {
                k(&f);
            }
            if let Some(r) = rings.as_ref().and_then(|r| r.get(&f.stream)) {
                r.lock().unwrap().push(&f);
            }
            if let Some(e) = engines.get(&f.stream) {
                if let Err(err) = e.lock().unwrap().push(&f) {
                    tracing::warn!(?err, "stt push failed");
                }
            }
        });
        let weak = Arc::downgrade(self);
        let ev_sink = Arc::new(move |e: AudioEvent| match e {
            AudioEvent::Level { me, sys } => {
                if let Some(i) = weak.upgrade() {
                    i.bus.emit(AppEvent::Level(AudioLevel { me, sys }));
                }
            }
            AudioEvent::TargetLost => {
                tracing::warn!("audio target lost and not re-acquired within 3 s");
                if let Some(i) = weak.upgrade() {
                    i.bus.emit(AppEvent::AudioNotice(AudioNotice::TargetLost));
                }
            }
            AudioEvent::TargetRestored => {
                tracing::info!("audio target restored");
                if let Some(i) = weak.upgrade() {
                    i.bus.emit(AppEvent::AudioNotice(AudioNotice::TargetRestored));
                }
            }
            other => tracing::warn!(?other, "audio event"),
        });
        let handle = self.deps.audio.lock().unwrap().start(
            &CaptureConfig {
                system,
                mic,
                aec: settings.audio.aec,
                // mic off at call start: the backend never opens the input device
                mic_on: self.mic_on.load(Ordering::SeqCst),
            },
            frame_sink,
            ev_sink,
        )?;
        self.core().capture = Some(handle);
        Ok(id)
    }

    /// Publishes `AppEvent::SttLoading` while a local engine is still loading its model (a cold
    /// start takes seconds) and `AppEvent::SttBehind` while the transcript trails the speech. Captured
    /// audio is queued by the engine meanwhile, so nothing is lost. Ends with the session.
    fn watch_engines(self: &Arc<Self>, engines: &Engines) {
        let me = Arc::downgrade(self);
        let engines = Arc::downgrade(engines);
        let spawned = std::thread::Builder::new()
            .name("lowk-stt-loading".into())
            .spawn(move || {
                let mut shown = false;
                let mut behind = SttBehind::default();
                let mut checked: Option<Instant> = None;
                loop {
                    let (Some(i), Some(es)) = (me.upgrade(), engines.upgrade()) else {
                        break;
                    };
                    let alive = i.core().engines.as_ref().is_some_and(|c| Arc::ptr_eq(c, &es));
                    let loading = alive && !es.values().all(|e| e.lock().unwrap().is_ready());
                    if loading != shown {
                        shown = loading;
                        i.core().stt_loading = loading;
                        i.bus.emit(AppEvent::SttLoading(loading));
                    }
                    if alive && checked.is_none_or(|t| t.elapsed() >= BEHIND_POLL) {
                        checked = Some(Instant::now());
                        let (backlog_ms, dropped) = es.values().fold((0, false), |(b, d), e| {
                            let e = e.lock().unwrap();
                            let lost = e.stats().is_some_and(|s| s.dropped_frames > 0);
                            (b.max(e.backlog_ms()), d || lost)
                        });
                        let next = behind_state(behind, backlog_ms, dropped);
                        if next != behind {
                            behind = next;
                            i.bus.emit(AppEvent::SttBehind(next));
                        }
                    }
                    if !alive {
                        break;
                    }
                    drop((i, es));
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(?e, "cannot watch the speech engines");
        }
    }

    /// Stops capture, then flushes and stops the engines. The recorder stays
    /// in place so the final utterances they emit are still journaled.
    /// Auto needs an app target and OS support (demo / replay calls have no capture to watch).
    fn auto_supported(&self, target: &Option<Target>, demo: bool) -> bool {
        !demo && matches!(target, Some(Target::App(_))) && self.deps.mic_probe.supported()
    }

    /// Applies a microphone request (manual mode or an auto-poller reading) to the running call.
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
                    // Open / release the input device itself (OS mic indicator) before the state flips; a
                    // failed open leaves everything as it was. Demo / replay calls have no capture handle.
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
                // every manual choice retires the previous poller; a supported auto starts a new one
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
            // the half-spoken Me utterance ends here instead of waiting for audio that will not come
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

    /// Polls whether the call app holds an input stream and follows it with hysteresis. Ends when the
    /// generation changes (a manual choice, a new call) or the call is over.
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
                    // a failed reading keeps the last state
                    let Some(raw) = inner.deps.mic_probe.app_holds_input(&target) else {
                        continue;
                    };
                    let now = t0.elapsed().as_millis() as u64;
                    if let Some(on) = deb.update(now, raw) {
                        if let Err(e) = inner.change_mic(MicReq::Detected { on, gen }) {
                            tracing::warn!(?e, on, "auto microphone switch failed");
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
        drop(capture);
        tracing::info!(ms = ms(), "call stop: audio capture stopped");
        if let Some(engines) = &engines {
            self.snapshot_diag(engines);
            for (stream, e) in engines.iter() {
                let mut e = e.lock().unwrap();
                let _ = e.flush();
                tracing::info!(ms = ms(), ?stream, "call stop: STT stream flushed");
                let _ = e.stop();
                tracing::info!(ms = ms(), ?stream, "call stop: STT worker stopped");
            }
        }
        // Give outstanding corrections a moment, then keep whatever live text is left.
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

    /// Latency counters of the engines, kept after the session ends.
    fn snapshot_diag(&self, engines: &Engines) {
        let mut streams = vec![];
        let (mut id, mut look) = (String::new(), 0);
        let mut backend: Option<String> = None;
        for (s, e) in engines.iter() {
            let e = e.lock().unwrap();
            id = e.descriptor().id.clone();
            look = look.max(e.lookahead_ms());
            // A CPU stream wins: it is the one that explains lag.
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

    /// An STT event from the demo feed (rebased) or a test.
    fn ingest(&self, ev: SttEvent) {
        self.ingest_inner(ev, false);
    }

    /// An STT event; `from_engine` finals of local engines are journaled immediately
    /// and also queued for optional background correction.
    fn ingest_inner(&self, mut ev: SttEvent, from_engine: bool) {
        // S1: one choke point for every engine (and the demo feed): no «�», no control characters.
        ev.text = lowk_types::text::clean_speech(&ev.text);
        if ev.text.is_empty() {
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
            if from_engine && !echo_guard_off() {
                c.echo.note_system(&ev);
                match c.echo.filter_me(&ev) {
                    Some(kept) => {
                        if kept.text != ev.text {
                            tracing::info!(utt = ev.utt, kind = ?ev.kind, "echo guard trimmed Me speech");
                        }
                        ev = kept;
                    }
                    None => {
                        tracing::info!(utt = ev.utt, kind = ?ev.kind, chars = ev.text.chars().count(), "echo guard dropped Me speech");
                        return;
                    }
                }
            }
            if c.transcript.apply(&ev, &clock) == Applied::Stale {
                return;
            }
            out.events.push(AppEvent::Stt(ev.clone()));
            let qa = c.qa.on_stt(&ev);
            c.absorb_qa(qa, &mut out);
            corr = c.corrector.clone();
            if ev.kind == SttKind::Final {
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
                // skipped under load: the live text is final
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

    /// A corrected text for an already-final utterance (or `None`: keep the live text).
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
            // The link opens at Ask time, not when the hint finishes: the user starts answering
            // while the hint streams, and that speech belongs to «Мой ответ».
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

    #[allow(clippy::too_many_arguments)]
    fn qa_finish(
        &self,
        qa_id: QaId,
        req_id: ReqId,
        template: &str,
        model: &str,
        answer: String,
        truncated: bool,
        usage: Option<LlmUsage>,
        images: Vec<SentImage>,
        armed_at: MonoNs,
        cancelled: bool,
    ) {
        // Stored answers (call file, search, Q&A journal) carry no `[n]` markers: they only mean something live.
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
            }
            c.qa.set_hint(&qa_id, answer);
        }
        if cancelled {
            out.events.push(AppEvent::Llm(LlmEvent::Error {
                req_id,
                error: AppError::new(ErrorCode::LlmCancelled),
            }));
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
                    "brief",
                    "demo",
                    answer.clone(),
                    false,
                    None,
                    vec![],
                    t0 + item.at_ms * NS_PER_MS,
                    false,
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
        // Merge-patch treats null as deletion, preventing a former App id
        // from surviving when the selected source is WholeSystem.
        value
            .as_object_mut()?
            .insert("id".into(), serde_json::Value::Null);
    }
    Some(SettingsPatch(
        serde_json::json!({ "audio": { "last_source": value } }),
    ))
}

/// Diagnostics for measuring AEC alone: `LOWK_ECHO_GUARD=off` bypasses the transcript-level guard.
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
    // the offset measured at startup: macOS/Linux refuse to report it once the process has threads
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
        let wall_ms = 1_793_730_180_000; // 2026-11-03 18:23 UTC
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
