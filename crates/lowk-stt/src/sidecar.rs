use crate::diag::StreamStats;
use crate::{SttConfig, SttEngine};
use lowk_types::*;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const KIND_AUDIO: u8 = 1;
pub const KIND_CONTROL: u8 = 2;
pub const KIND_UTTERANCE: u8 = 3;

const UTTERANCE_IDS_PER_WORKER_RUN: u64 = 1_000_000;

const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(600);
const QUEUE_FRAMES: usize = 1000;
const KEEP_FRAMES: usize = 6000;
const ACK_SLACK_NS: u64 = 2_000_000_000;
const SAME_PLACE_NS: u64 = 1_000_000_000;
const MAX_STOP_GRACE: Duration = Duration::from_secs(120);
const STOP_SLACK: Duration = Duration::from_secs(3);

pub fn stop_grace(backlog_ms: u32) -> Duration {
    (Duration::from_millis(u64::from(backlog_ms) * 3 / 2) + Duration::from_secs(5)).min(MAX_STOP_GRACE)
}

#[derive(Clone, Debug)]
pub struct SidecarSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub nice: i32,
}

pub fn frame_bytes(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + payload.len());
    v.push(kind);
    v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    v.extend_from_slice(payload);
    v
}

pub fn pcm_i16(pcm: &[f32], out: &mut Vec<u8>) {
    for s in pcm {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
}

pub fn spawn_worker(spec: &SidecarSpec) -> std::io::Result<Child> {
    let mut cmd = if spec.nice > 0 {
        lowk_platform::process::background_command(&spec.exe)
    } else {
        lowk_platform::process::command(&spec.exe)
    };
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    if spec.nice != 0 {
        use std::os::unix::process::CommandExt;
        let n = spec.nice;
        // SAFETY: nice(2) / setpriority(2) are async-signal-safe; they run between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                extern "C" {
                    fn nice(inc: i32) -> i32;
                    fn setpriority(which: i32, who: u32, prio: i32) -> i32;
                }
                nice(n);
                #[cfg(target_os = "macos")]
                {
                    setpriority(4, 0, 0x1000);
                }
                #[cfg(not(target_os = "macos"))]
                let _ = setpriority;
                Ok(())
            });
        }
    }
    cmd.spawn()
}

fn log_backend(stream: Stream, backend: &str) {
    if !backend_is_cpu(backend) {
        tracing::info!(?stream, backend, "STT worker runs on the GPU");
    } else if cfg!(windows) {
        tracing::warn!(
            ?stream,
            backend,
            "STT worker runs on the CPU: no GPU backend available"
        );
    } else {
        tracing::info!(
            ?stream,
            backend,
            "STT worker runs on the CPU: no GPU backend available"
        );
    }
}

const STDERR_TAIL_LINES: usize = 20;
pub use lowk_platform::process::{tail_text, StderrTail};

pub fn drain_stderr(child: &mut Child, tag: &'static str) -> StderrTail {
    match child.stderr.take() {
        Some(e) => lowk_platform::process::tail_stderr(
            LogLines {
                inner: BufReader::new(e),
                tag,
            },
            STDERR_TAIL_LINES,
        ),
        None => Default::default(),
    }
}

struct LogLines<R: BufRead> {
    inner: R,
    tag: &'static str,
}
impl<R: BufRead> std::io::Read for LogLines<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            for l in String::from_utf8_lossy(&buf[..n]).lines() {
                tracing::debug!(target: "lowk_stt::worker", worker = self.tag, line = %l, "worker stderr");
            }
        }
        Ok(n)
    }
}

enum Out {
    Audio(MonoNs, Vec<f32>),
    Flush,
    Stop,
}

#[derive(Clone, Copy)]
struct Open {
    utt: u64,
    rev: u32,
    t_start_ns: u64,
}

#[derive(Default)]
struct Progress {
    open: Option<Open>,
    final_end_ns: u64,
    resume: Option<(u64, u32)>,
}

impl Progress {
    fn note(&mut self, ev: &SttEvent) {
        if ev.kind == SttKind::Final {
            self.open = None;
            self.final_end_ns = ev.t_audio_end_ns;
        } else {
            self.open = Some(Open {
                utt: ev.utt,
                rev: ev.rev,
                t_start_ns: ev.t_start_ns,
            });
        }
    }

    fn done_ns(&self, acked_ns: u64) -> u64 {
        match self.open {
            Some(o) => o.t_start_ns.saturating_sub(1),
            None => self.final_end_ns.max(acked_ns.saturating_sub(ACK_SLACK_NS)),
        }
    }
}

#[derive(Default)]
struct Unheard {
    frames: VecDeque<(u64, Vec<u8>)>,
    evicted_end_ns: u64,
}

impl Unheard {
    fn prune(&mut self, done_ns: u64) {
        while self.frames.front().is_some_and(|f| f.0 <= done_ns) {
            self.frames.pop_front();
        }
    }

    fn start_ns(&self) -> Option<u64> {
        let (_, frame) = self.frames.front()?;
        Some(u64::from_le_bytes(frame.get(5..13)?.try_into().ok()?))
    }

    fn keep(&mut self, end_ns: u64, frame: Vec<u8>, done_ns: u64) {
        self.frames.push_back((end_ns, frame));
        self.prune(done_ns);
        while self.frames.len() > KEEP_FRAMES {
            self.evicted_end_ns = self.frames.pop_front().map_or(0, |f| f.0);
        }
    }
}

struct Shared {
    stats: Arc<StreamStats>,
    utt_base: AtomicU64,
    ready: AtomicBool,
    alive: AtomicBool,
    backend: Mutex<Option<String>>,
    child: Mutex<Option<Child>>,
    stop_requested: AtomicBool,
    cut: AtomicBool,
    progress: Mutex<Progress>,
}

fn kill_child(sh: &Shared) -> Option<ExitStatus> {
    let mut g = sh.child.lock().unwrap();
    let c = g.as_mut()?;
    let _ = c.kill();
    c.wait().ok()
}

fn child_exited(sh: &Shared) -> Option<ExitStatus> {
    sh.child.lock().unwrap().as_mut()?.try_wait().ok().flatten()
}

pub struct SidecarEngine {
    desc: EngineDescriptor,
    stream: Stream,
    spec: SidecarSpec,
    lookahead_ms: u32,
    shared: Arc<Shared>,
    tx: Option<SyncSender<Out>>,
    sup: Option<JoinHandle<()>>,
    sink: Option<Arc<dyn SttSink>>,
    ready_timeout: Duration,
    stop_deadline: Option<Duration>,
    restart_window: Duration,
    lang_arg: Mutex<Option<String>>,
}

impl SidecarEngine {
    pub fn new(desc: EngineDescriptor, stream: Stream, spec: SidecarSpec, lookahead_ms: u32) -> Self {
        Self {
            desc,
            stream,
            spec,
            lookahead_ms,
            shared: Arc::new(Shared {
                stats: Arc::new(StreamStats::default()),
                utt_base: AtomicU64::new(0),
                ready: AtomicBool::new(false),
                alive: AtomicBool::new(false),
                backend: Mutex::new(None),
                child: Mutex::new(None),
                stop_requested: AtomicBool::new(false),
                cut: AtomicBool::new(false),
                progress: Mutex::default(),
            }),
            tx: None,
            sup: None,
            sink: None,
            ready_timeout: READY_TIMEOUT,
            stop_deadline: None,
            restart_window: RESTART_WINDOW,
            lang_arg: Mutex::new(None),
        }
    }
}

pub const READY_TIMEOUT: Duration = Duration::from_secs(60);

impl SidecarEngine {
    pub fn with_ready_timeout(mut self, d: Duration) -> Self {
        self.ready_timeout = d;
        self
    }

    #[cfg(test)]
    pub fn with_restart_window(mut self, d: Duration) -> Self {
        self.restart_window = d;
        self
    }

    #[cfg(test)]
    pub fn with_stop_deadline(mut self, d: Duration) -> Self {
        self.stop_deadline = Some(d);
        self
    }
}

pub fn worker_lang(langs: &[LangTag]) -> String {
    lowk_types::langselect::decoder_lang(langs)
}

impl SttEngine for SidecarEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }

    fn start(&mut self, cfg: &SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        if self.tx.is_some() {
            return Err(AppError::new(ErrorCode::SessionBusy));
        }
        *self.lang_arg.lock().unwrap() = Some(worker_lang(&cfg.langs));
        let mut spec = self.spec.clone();
        if !spec.args.iter().any(|a| a == "--lang") {
            spec.args.push("--lang".into());
            spec.args.push(worker_lang(&cfg.langs));
        }
        if !spec.args.iter().any(|a| a == "--allowed") {
            spec.args.push("--allowed".into());
            spec.args.push(cfg.langs.join(","));
        }
        if !spec.exe.exists() {
            return Err(
                AppError::new(ErrorCode::NotFound).with_detail(format!("worker {}", spec.exe.display()))
            );
        }
        let (tx, rx) = sync_channel(QUEUE_FRAMES);
        self.tx = Some(tx);
        self.sink = Some(sink.clone());
        let shared = self.shared.clone();
        let stream = self.stream;
        let ready_timeout = self.ready_timeout;
        let restart_window = self.restart_window;
        self.sup = Some(
            std::thread::Builder::new()
                .name(format!("lowk-stt-{stream:?}"))
                .spawn(move || supervise(spec, stream, sink, rx, shared, ready_timeout, restart_window))
                .map_err(|e| AppError::new(ErrorCode::SttEngine).with_detail(e.to_string()))?,
        );
        Ok(())
    }

    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        let Some(tx) = &self.tx else { return Ok(()) };
        let end = frame.t_mono_ns + (frame.pcm.len() as u64) * 1_000_000_000 / 16_000;
        self.shared.stats.note_pushed(end);
        match tx.try_send(Out::Audio(frame.t_mono_ns, frame.pcm.clone())) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.shared.stats.dropped_frames.fetch_add(1, Ordering::Relaxed);
                Err(AppError::new(ErrorCode::SttBacklog))
            }
        }
    }

    fn flush(&mut self) -> Result<()> {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(Out::Flush);
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(Out::Stop);
        }
        if let Some(h) = self.sup.take() {
            let deadline = Instant::now()
                + self
                    .stop_deadline
                    .unwrap_or_else(|| stop_grace(self.backlog_ms()) + STOP_SLACK);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !h.is_finished() {
                tracing::warn!(stream = ?self.stream, "stt worker did not stop in time: killing it");
                self.shared.stop_requested.store(true, Ordering::SeqCst);
                self.shared.cut.store(true, Ordering::SeqCst);
                kill_child(&self.shared);
            }
            let _ = h.join();
        }
        if self.shared.cut.swap(false, Ordering::SeqCst) && self.backlog_ms() > 0 {
            if let Some(sink) = &self.sink {
                sink.error(SttError {
                    stream: self.stream,
                    message: "stt worker stopped before the end of the audio".into(),
                    recoverable: false,
                    code: Some(ErrorCode::SttBacklog),
                    service: None,
                });
            }
        }
        self.sink = None;
        Ok(())
    }

    fn backlog_ms(&self) -> u32 {
        self.shared.stats.backlog_ms()
    }

    fn lookahead_ms(&self) -> u32 {
        self.lookahead_ms
    }

    fn stats(&self) -> Option<StreamDiag> {
        Some(self.shared.stats.diag(self.stream))
    }

    fn is_ready(&self) -> bool {
        self.shared.ready.load(Ordering::Relaxed)
    }

    fn backend(&self) -> Option<String> {
        self.shared.backend.lock().unwrap().clone()
    }
}

impl Drop for SidecarEngine {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn parse_event(v: &serde_json::Value, stream: Stream, base: u64) -> Option<SttEvent> {
    if v["ev"] != "stt" {
        return None;
    }
    let text = lowk_types::text::clean_speech(v["text"].as_str()?);
    if text.is_empty() && v["kind"] != "final" {
        return None;
    }
    Some(SttEvent {
        stream,
        utt: base + v["utt"].as_u64()?,
        rev: v["rev"].as_u64()? as u32,
        kind: if v["kind"] == "final" {
            SttKind::Final
        } else {
            SttKind::Partial
        },
        text,
        lang: v["lang"].as_str().map(str::to_owned),
        lang_src: v["lang_src"].as_str().map(str::to_owned),
        t_start_ns: v["t_start_ns"].as_u64()?,
        t_audio_end_ns: v["t_audio_end_ns"].as_u64()?,
        t_emit_ns: now_mono_ns(),
    })
}

fn supervise(
    spec: SidecarSpec,
    stream: Stream,
    sink: Arc<dyn SttSink>,
    rx: Receiver<Out>,
    sh: Arc<Shared>,
    ready_timeout: Duration,
    restart_window: Duration,
) {
    let mut restarts = 0u32;
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    let mut unheard = Unheard::default();
    let mut last_place: Option<u64> = None;
    loop {
        if sh.stop_requested.load(Ordering::SeqCst) {
            return;
        }
        let mut child = match spawn_worker(&spec) {
            Ok(c) => c,
            Err(e) => {
                sink.error(SttError {
                    stream,
                    message: format!("cannot start stt worker: {e}"),
                    recoverable: false,
                    code: None,
                    service: None,
                });
                return;
            }
        };
        sh.alive.store(true, Ordering::SeqCst);
        sh.ready.store(false, Ordering::SeqCst);
        let tail = drain_stderr(&mut child, "stt");
        let started = Instant::now();
        let mut timed_out = false;
        let mut stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        *sh.child.lock().unwrap() = Some(child);
        if sh.stop_requested.load(Ordering::SeqCst) {
            kill_child(&sh);
        }
        let reader = {
            let sh = sh.clone();
            let sink = sink.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    match v["ev"].as_str() {
                        Some("ready") => {
                            let backend = v["backend"].as_str().unwrap_or("");
                            log_backend(stream, backend);
                            *sh.backend.lock().unwrap() = Some(backend.to_owned());
                            sh.ready.store(true, Ordering::SeqCst);
                            sink.recovered(stream);
                        }
                        Some("ack") => {
                            if let Some(t) = v["t_ns"].as_u64() {
                                sh.stats.note_acked(t);
                            }
                        }
                        Some("stt") => {
                            if let Some(mut ev) = parse_event(&v, stream, sh.utt_base.load(Ordering::Relaxed))
                            {
                                {
                                    let mut p = sh.progress.lock().unwrap();
                                    if let Some((_, rev)) = p.resume.filter(|r| r.0 == ev.utt) {
                                        ev.rev += rev;
                                    }
                                    p.note(&ev);
                                }
                                sh.stats.note_event(&ev);
                                sink.emit(ev);
                            }
                        }
                        Some("error") => sink.error(SttError {
                            stream,
                            message: v["message"].as_str().unwrap_or("worker error").to_owned(),
                            recoverable: true,
                            code: None,
                            service: None,
                        }),
                        _ => {}
                    }
                }
                sh.alive.store(false, Ordering::SeqCst);
            })
        };

        let replayed = !unheard.frames.is_empty();
        if let Some(start) = unheard.start_ns() {
            sh.stats.acked_ns.fetch_min(start, Ordering::Relaxed);
        }
        for (_, frame) in &unheard.frames {
            if stdin.write_all(frame).is_err() {
                break;
            }
        }
        let mut stopping = false;
        let mut buf = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Out::Audio(t, pcm)) => {
                    buf.clear();
                    buf.extend_from_slice(&t.to_le_bytes());
                    pcm_i16(&pcm, &mut buf);
                    let frame = frame_bytes(KIND_AUDIO, &buf);
                    let sent = stdin.write_all(&frame).is_ok();
                    let end = t + (pcm.len() as u64) * 1_000_000_000 / 16_000;
                    let acked = sh.stats.acked_ns.load(Ordering::Relaxed);
                    let done = sh.progress.lock().unwrap().done_ns(acked);
                    unheard.keep(end, frame, done);
                    if !sent {
                        break;
                    }
                }
                Ok(Out::Flush) => {
                    if stdin
                        .write_all(&frame_bytes(KIND_CONTROL, br#"{"op":"flush"}"#))
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(Out::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    let _ = stdin.write_all(&frame_bytes(KIND_CONTROL, br#"{"op":"stop"}"#));
                    stopping = true;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !sh.alive.load(Ordering::SeqCst) {
                break;
            }
            if !sh.ready.load(Ordering::SeqCst) && started.elapsed() > ready_timeout {
                timed_out = true;
                break;
            }
        }
        drop(stdin);
        if stopping || sh.stop_requested.load(Ordering::SeqCst) {
            let grace = stop_grace(sh.stats.backlog_ms());
            let t0 = Instant::now();
            while (sh.alive.load(Ordering::SeqCst) || child_exited(&sh).is_none()) && t0.elapsed() < grace {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !kill_child(&sh).is_some_and(|st| st.success()) {
                sh.cut.store(true, Ordering::SeqCst);
            }
            let _ = reader.join();
            return;
        }
        let exit = if timed_out {
            kill_child(&sh)
        } else {
            child_exited(&sh).or_else(|| kill_child(&sh))
        };
        let _ = reader.join();
        restarts += 1;
        sh.stats.restarts.store(restarts, Ordering::Relaxed);
        let cause = if timed_out {
            Some(ErrorCode::EngineLoadTimeout)
        } else {
            exit.and_then(|st| lowk_platform::process::exit_cause(&st))
        };
        crashes.push_back(Instant::now());
        crashes.retain(|t| t.elapsed() <= restart_window);
        let recoverable = cause.is_none() && crashes.len() <= MAX_RESTARTS;
        tracing::warn!(
            ?stream,
            ?cause,
            exit_code = ?exit.and_then(|s| s.code()), exit = ?exit.map(|s| s.to_string()),
            stderr_tail = %tail_text(&tail),
            "stt worker failed"
        );
        sink.error(SttError {
            stream,
            message: match cause {
                Some(ErrorCode::EngineLoadTimeout) => {
                    format!("stt worker not ready after {} s", ready_timeout.as_secs())
                }
                Some(_) => "stt worker crashed: unsupported processor (illegal instruction)".into(),
                None => "stt worker exited unexpectedly".into(),
            },
            recoverable,
            code: cause,
            service: None,
        });
        if !recoverable {
            sh.stats.note_acked(u64::MAX);
            while let Ok(m) = rx.recv() {
                if matches!(m, Out::Stop) {
                    break;
                }
            }
            return;
        }
        let place = sh.stats.acked_ns.load(Ordering::Relaxed);
        let ready = sh.ready.load(Ordering::SeqCst);
        let poisoned = replayed && ready && last_place.is_some_and(|l| l.abs_diff(place) <= SAME_PLACE_NS);
        last_place = (ready && !poisoned).then_some(place);
        if poisoned || unheard.evicted_end_ns > place {
            sh.stats.dropped_frames.fetch_add(1, Ordering::Relaxed);
        }
        {
            let mut p = sh.progress.lock().unwrap();
            let done = if poisoned {
                place + ACK_SLACK_NS
            } else {
                p.done_ns(place)
            };
            unheard.prune(done);
            if poisoned && p.open.is_some_and(|o| o.t_start_ns <= done) {
                p.open = None;
            }
            p.resume = p.open.map(|o| (o.utt, o.rev + 1));
            match p.open {
                Some(o) => sh.utt_base.store(o.utt - 1, Ordering::Relaxed),
                None => {
                    sh.utt_base
                        .fetch_add(UTTERANCE_IDS_PER_WORKER_RUN, Ordering::Relaxed);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use lowk_types::test_support::arc_sink;

    #[test]
    fn framing_roundtrip() {
        let f = frame_bytes(KIND_CONTROL, b"hi");
        assert_eq!(f, vec![2, 2, 0, 0, 0, b'h', b'i']);
        let mut v = vec![];
        pcm_i16(&[0.0, 1.0, -1.0, 2.0], &mut v);
        assert_eq!(v, vec![0, 0, 0xff, 0x7f, 0x01, 0x80, 0xff, 0x7f]);
    }

    #[test]
    fn lang_mapping() {
        assert_eq!(worker_lang(&["ru".into()]), "ru-RU");
        assert_eq!(worker_lang(&["ru".into(), "en".into()]), "auto");
        assert_eq!(worker_lang(&[]), "auto");
    }

    #[cfg(unix)]
    #[test]
    fn fake_worker_events_and_restart() {
        let dir = std::env::temp_dir().join(format!("lowk-sidecar-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("ran");
        let script = dir.join("w.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 echo '{{\"ev\":\"ready\"}}'\n\
                 if [ ! -f {m} ]; then touch {m}; exit 3; fi\n\
                 echo '{{\"ev\":\"stt\",\"kind\":\"partial\",\"utt\":1,\"rev\":0,\"text\":\"при\",\"t_start_ns\":1,\"t_audio_end_ns\":2}}'\n\
                 echo '{{\"ev\":\"stt\",\"kind\":\"final\",\"utt\":1,\"rev\":1,\"text\":\"привет\",\"t_start_ns\":1,\"t_audio_end_ns\":3}}'\n\
                 cat >/dev/null\n",
                m = marker.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desc = EngineDescriptor {
            id: "t".into(),
            name: "t".into(),
            kind: EngineKind::Local,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: "".into(),
        };
        let mut e = SidecarEngine::new(
            desc,
            Stream::Me,
            SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            },
            0,
        );
        let sink = arc_sink();
        e.start(
            &SttConfig {
                stream: Stream::Me,
                langs: vec![],
                vocab_hints: vec![],
            },
            sink.clone(),
        )
        .unwrap();
        let t0 = Instant::now();
        while sink.events.lock().unwrap().len() < 2 && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        e.stop().unwrap();
        let evs = sink.events.lock().unwrap().clone();
        assert_eq!(evs.len(), 2, "events: {evs:?}");
        assert_eq!(evs[1].kind, SttKind::Final);
        assert!(evs[0].utt >= 1_000_000);
        assert_eq!(sink.errors.lock().unwrap().len(), 1);
        assert!(sink.errors.lock().unwrap()[0].recoverable);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn not_ready_while_the_worker_loads_and_audio_is_queued() {
        let dir = std::env::temp_dir().join(format!("lowk-sidecar-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("w.sh");
        let got = dir.join("got");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 1.2\necho '{{\"ev\":\"ready\"}}'\ncat > {}; true\n",
                got.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desc = EngineDescriptor {
            id: "t".into(),
            name: "t".into(),
            kind: EngineKind::Local,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: "".into(),
        };
        let mut e = SidecarEngine::new(
            desc,
            Stream::Me,
            SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            },
            0,
        );
        let cfg = SttConfig {
            stream: Stream::Me,
            langs: vec![],
            vocab_hints: vec![],
        };
        let sink = arc_sink();
        e.start(&cfg, sink.clone()).unwrap();
        assert!(!e.is_ready());
        e.push(&Frame16k {
            stream: Stream::Me,
            t_mono_ns: 1,
            pcm: vec![0.1; 320],
        })
        .unwrap();
        let t0 = Instant::now();
        while !e.is_ready() && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(e.is_ready());
        assert!(t0.elapsed() > Duration::from_millis(500), "was ready too early");
        e.stop().unwrap();
        let n = std::fs::metadata(&got).map(|m| m.len()).unwrap_or(0);
        assert!(n > 320 * 2, "queued audio reached the worker: {n} bytes");
        assert!(sink.errors.lock().unwrap().is_empty(), "a normal stop is silent");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn worker_that_never_reports_ready_times_out_with_a_code() {
        let dir = std::env::temp_dir().join(format!("lowk-sidecar-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("w.sh");
        std::fs::write(&script, "#!/bin/sh\necho loading model >&2\nexec sleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desc = EngineDescriptor {
            id: "t".into(),
            name: "t".into(),
            kind: EngineKind::Local,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: "".into(),
        };
        let mut e = SidecarEngine::new(
            desc,
            Stream::Me,
            SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            },
            0,
        )
        .with_ready_timeout(Duration::from_millis(600));
        let sink = arc_sink();
        e.start(
            &SttConfig {
                stream: Stream::Me,
                langs: vec![],
                vocab_hints: vec![],
            },
            sink.clone(),
        )
        .unwrap();
        let t0 = Instant::now();
        while sink.errors.lock().unwrap().is_empty() && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let errs = sink.errors.lock().unwrap().clone();
        assert_eq!(
            errs.first().and_then(|e| e.code),
            Some(ErrorCode::EngineLoadTimeout),
            "{errs:?}"
        );
        assert!(!errs[0].recoverable);
        e.stop().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stop_grace_follows_the_backlog_with_a_ceiling() {
        assert_eq!(stop_grace(0), Duration::from_secs(5));
        assert_eq!(stop_grace(60_000), Duration::from_secs(95));
        assert_eq!(stop_grace(u32::MAX), MAX_STOP_GRACE);
    }

    #[cfg(unix)]
    #[test]
    fn stop_returns_in_time_when_the_worker_never_reads_its_input() {
        let dir = std::env::temp_dir().join(format!("lowk-sidecar-stuck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("w.sh");
        std::fs::write(&script, "#!/bin/sh\necho '{\"ev\":\"ready\"}'\nexec sleep 60\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desc = EngineDescriptor {
            id: "t".into(),
            name: "t".into(),
            kind: EngineKind::Local,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: "".into(),
        };
        let mut e = SidecarEngine::new(
            desc,
            Stream::Me,
            SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            },
            0,
        )
        .with_stop_deadline(Duration::from_millis(500));
        let sink = arc_sink();
        e.start(
            &SttConfig {
                stream: Stream::Me,
                langs: vec![],
                vocab_hints: vec![],
            },
            sink.clone(),
        )
        .unwrap();
        for i in 0..(QUEUE_FRAMES as u64 + 50) {
            let _ = e.push(&Frame16k {
                stream: Stream::Me,
                t_mono_ns: i * 20_000_000,
                pcm: vec![0.1; 320],
            });
        }
        std::thread::sleep(Duration::from_millis(300));
        let t0 = Instant::now();
        e.flush().unwrap();
        e.stop().unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(4),
            "stop took {:?}",
            t0.elapsed()
        );
        let errs = sink.errors.lock().unwrap().clone();
        assert_eq!(errs.len(), 1, "a forced stop is not a worker failure: {errs:?}");
        assert_eq!(errs[0].code, Some(ErrorCode::SttBacklog));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn worker_killed_by_sigill_reports_cpu_unsupported() {
        let dir = std::env::temp_dir().join(format!("lowk-sidecar-ill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("w.sh");
        std::fs::write(&script, "#!/bin/sh\nkill -ILL $$\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let desc = EngineDescriptor {
            id: "t".into(),
            name: "t".into(),
            kind: EngineKind::Local,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: "".into(),
        };
        let mut e = SidecarEngine::new(
            desc,
            Stream::Me,
            SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            },
            0,
        );
        let sink = arc_sink();
        e.start(
            &SttConfig {
                stream: Stream::Me,
                langs: vec![],
                vocab_hints: vec![],
            },
            sink.clone(),
        )
        .unwrap();
        let t0 = Instant::now();
        while sink.errors.lock().unwrap().is_empty() && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let errs = sink.errors.lock().unwrap().clone();
        assert_eq!(
            errs.first().and_then(|e| e.code),
            Some(ErrorCode::CpuUnsupported),
            "{errs:?}"
        );
        assert!(
            !errs[0].recoverable,
            "no restart loop on a missing instruction set"
        );
        e.stop().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    struct Fake {
        dir: PathBuf,
        engine: SidecarEngine,
        sink: Arc<lowk_types::test_support::CollectSttSink>,
    }

    #[cfg(unix)]
    impl Fake {
        fn new(name: &str, body: &str, tune: impl FnOnce(SidecarEngine) -> SidecarEngine) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("lowk-sidecar-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("w.sh");
            std::fs::write(&script, format!("#!/bin/sh\ncd '{}'\n{body}\n", dir.display())).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let desc = EngineDescriptor {
                id: "t".into(),
                name: "t".into(),
                kind: EngineKind::Local,
                languages: vec![],
                streaming: StreamingMode::Native,
                size_mb: 0,
                license: "".into(),
            };
            let spec = SidecarSpec {
                exe: script,
                args: vec![],
                nice: 0,
            };
            let mut engine = tune(SidecarEngine::new(desc, Stream::Me, spec, 0));
            let sink = arc_sink();
            engine
                .start(
                    &SttConfig {
                        stream: Stream::Me,
                        langs: vec![],
                        vocab_hints: vec![],
                    },
                    sink.clone(),
                )
                .unwrap();
            Self { dir, engine, sink }
        }

        fn push(&mut self, frames: u64) {
            for i in 0..frames {
                self.engine
                    .push(&Frame16k {
                        stream: Stream::Me,
                        t_mono_ns: 1 + i * 20_000_000,
                        pcm: vec![0.1; 320],
                    })
                    .unwrap();
            }
        }

        fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let t0 = Instant::now();
            while !done(self) {
                assert!(t0.elapsed() < Duration::from_secs(20), "timed out: {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn len(&self, file: &str) -> u64 {
            std::fs::metadata(self.dir.join(file))
                .map(|m| m.len())
                .unwrap_or(0)
        }

        fn errors(&self) -> Vec<SttError> {
            self.sink.errors.lock().unwrap().clone()
        }
    }

    #[cfg(unix)]
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.engine.stop();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    const AUDIO_FRAME_BYTES: u64 = 5 + 8 + 640;

    #[cfg(unix)]
    #[test]
    fn audio_given_to_a_crashed_worker_reaches_the_restarted_one() {
        let mut f = Fake::new(
            "replay",
            "echo '{\"ev\":\"ready\"}'\n\
             if [ ! -f ran ]; then touch ran; head -c 32650 >/dev/null; exit 3; fi\n\
             cat > got; true",
            |e| e,
        );
        f.push(50);
        f.wait("the whole audio", |f| f.len("got") >= 50 * AUDIO_FRAME_BYTES);
    }

    #[cfg(unix)]
    impl Fake {
        fn wait_for_worker(&self, run: u64) {
            self.wait("the restarted worker", |f| {
                f.len("runs") >= 2 * run && f.engine.is_ready()
            });
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_restarted_worker_reports_recovery_without_any_words() {
        let f = Fake::new(
            "recovered",
            "echo '{\"ev\":\"ready\"}'\n\
             if [ ! -f ran ]; then touch ran; exit 3; fi\n\
             cat > got; true",
            |e| e,
        );
        f.wait("the second ready", |f| {
            f.sink.recovered.lock().unwrap().len() == 2
        });
        assert_eq!(f.errors().len(), 1);
        assert!(f.errors()[0].recoverable);
        assert!(f.sink.events.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn audio_that_crashes_the_worker_twice_is_given_up() {
        let mut f = Fake::new(
            "poison",
            "echo x >> runs\necho '{\"ev\":\"ready\"}'\n\
             if [ $(wc -c < runs) -le 4 ]; then head -c 653 >/dev/null; exit 3; fi\n\
             cat > got; true",
            |e| e,
        );
        f.push(1);
        f.wait_for_worker(3);
        f.engine.stop().unwrap();
        assert!(f.len("got") < AUDIO_FRAME_BYTES, "{} bytes", f.len("got"));
        assert!(f.errors().iter().all(|e| e.recoverable), "{:?}", f.errors());
        assert!(f.engine.stats().unwrap().dropped_frames > 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_second_crash_elsewhere_during_the_replay_keeps_the_audio() {
        let mut f = Fake::new(
            "unrelated",
            "echo x >> runs\necho '{\"ev\":\"ready\"}'\n\
             case $(wc -c < runs) in\n\
             *2) head -c 97950 >/dev/null; echo '{\"ev\":\"ack\",\"t_ns\":3000000001}'; exit 3;;\n\
             *4) head -c 653 >/dev/null; exit 3;;\n\
             esac\n\
             cat > got; true",
            |e| e,
        );
        f.push(150);
        f.wait("the rest of the audio", |f| {
            f.len("got") >= 100 * AUDIO_FRAME_BYTES
        });
    }

    #[cfg(unix)]
    #[test]
    fn audio_already_turned_into_text_is_not_sent_again() {
        let mut f = Fake::new(
            "done",
            "echo x >> runs\necho '{\"ev\":\"ready\"}'\n\
             if [ $(wc -c < runs) -le 2 ]; then head -c 1306 >/dev/null\n\
             echo '{\"ev\":\"stt\",\"kind\":\"final\",\"utt\":1,\"rev\":0,\"text\":\"да\",\"t_start_ns\":1,\"t_audio_end_ns\":40000001}'\n\
             exit 3; fi\n\
             cat > got; true",
            |e| e,
        );
        f.push(2);
        f.wait_for_worker(2);
        f.engine.stop().unwrap();
        assert!(f.len("got") < AUDIO_FRAME_BYTES, "{} bytes", f.len("got"));
    }

    #[cfg(unix)]
    #[test]
    fn an_empty_final_closes_the_line_and_its_audio_is_not_sent_again() {
        let mut f = Fake::new(
            "empty",
            "echo x >> runs\necho '{\"ev\":\"ready\"}'\n\
             if [ $(wc -c < runs) -le 2 ]; then head -c 1306 >/dev/null\n\
             echo '{\"ev\":\"stt\",\"kind\":\"partial\",\"utt\":1,\"rev\":0,\"text\":\"эм\",\"t_start_ns\":1,\"t_audio_end_ns\":2}'\n\
             echo '{\"ev\":\"stt\",\"kind\":\"final\",\"utt\":1,\"rev\":1,\"text\":\"\",\"t_start_ns\":1,\"t_audio_end_ns\":40000001}'\n\
             exit 3; fi\n\
             cat > got; true",
            |e| e,
        );
        f.push(2);
        f.wait_for_worker(2);
        f.engine.stop().unwrap();
        let last = f
            .sink
            .events
            .lock()
            .unwrap()
            .last()
            .map(|e| (e.kind, e.text.clone()));
        assert_eq!(last, Some((SttKind::Final, String::new())));
        assert!(f.len("got") < AUDIO_FRAME_BYTES, "{} bytes", f.len("got"));
    }

    #[cfg(unix)]
    #[test]
    fn audio_sent_again_counts_as_backlog() {
        let mut f = Fake::new(
            "lag",
            "echo x >> runs\necho '{\"ev\":\"ready\"}'\n\
             if [ $(wc -c < runs) -le 2 ]; then head -c 97950 >/dev/null\n\
             echo '{\"ev\":\"ack\",\"t_ns\":3000000001}'; exit 3; fi\n\
             cat >/dev/null; true",
            |e| e,
        );
        f.push(150);
        f.wait("the replayed audio in the backlog", |f| {
            f.len("runs") >= 4 && f.engine.backlog_ms() >= 1_900
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_that_crashes_while_stop_drains_says_the_end_is_missing() {
        let mut f = Fake::new(
            "drain",
            "echo '{\"ev\":\"ready\"}'\nhead -c 671 >/dev/null\nexit 3",
            |e| e,
        );
        f.push(1);
        f.engine.stop().unwrap();
        let codes: Vec<_> = f.errors().iter().map(|e| e.code).collect();
        assert_eq!(codes, [Some(ErrorCode::SttBacklog)]);
    }

    #[test]
    fn audio_is_kept_up_to_a_limit() {
        let mut u = Unheard::default();
        for end in 1..=KEEP_FRAMES as u64 + 1 {
            u.keep(end, Vec::new(), 0);
        }
        assert_eq!((u.frames.len(), u.evicted_end_ns), (KEEP_FRAMES, 1));
    }

    #[test]
    fn audio_just_acknowledged_is_still_kept() {
        let mut p = Progress::default();
        assert_eq!(p.done_ns(5_000_000_000), 3_000_000_000);
        p.final_end_ns = 4_000_000_000;
        assert_eq!(p.done_ns(5_000_000_000), 4_000_000_000);
        p.open = Some(Open {
            utt: 1,
            rev: 0,
            t_start_ns: 2_000_000_000,
        });
        assert_eq!(p.done_ns(9_000_000_000), 1_999_999_999);
    }

    #[cfg(unix)]
    #[test]
    fn the_line_open_at_a_crash_is_continued_not_repeated() {
        let mut f = Fake::new(
            "resume",
            "echo '{\"ev\":\"ready\"}'\nhead -c 653 >/dev/null\n\
             if [ ! -f ran ]; then touch ran\n\
             echo '{\"ev\":\"stt\",\"kind\":\"partial\",\"utt\":1,\"rev\":3,\"text\":\"при\",\"t_start_ns\":1,\"t_audio_end_ns\":2}'\n\
             exit 3; fi\n\
             echo '{\"ev\":\"stt\",\"kind\":\"final\",\"utt\":1,\"rev\":0,\"text\":\"привет\",\"t_start_ns\":1,\"t_audio_end_ns\":3}'\n\
             cat >/dev/null; true",
            |e| e,
        );
        f.push(1);
        f.wait("the final", |f| f.sink.events.lock().unwrap().len() == 2);
        let evs = f.sink.events.lock().unwrap().clone();
        assert_eq!(evs[1].utt, evs[0].utt);
        assert!(evs[1].rev > evs[0].rev);
    }

    #[cfg(unix)]
    #[test]
    fn crashes_spread_over_a_long_call_do_not_end_transcription() {
        let f = Fake::new(
            "spread",
            "echo x >> runs\nif [ $(wc -c < runs) -le 12 ]; then exit 3; fi\n\
             echo '{\"ev\":\"ready\"}'\ncat >/dev/null; true",
            |e| e.with_restart_window(Duration::ZERO),
        );
        f.wait("the seventh worker", |f| {
            f.engine.is_ready() || f.errors().iter().any(|e| !e.recoverable)
        });
        assert!(f.engine.is_ready(), "{:?}", f.errors());
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_that_always_crashes_ends_with_a_final_error() {
        let mut f = Fake::new("always", "echo x >> runs\nexit 3", |e| e);
        f.wait("the final error", |f| f.errors().iter().any(|e| !e.recoverable));
        f.push(100);
        assert_eq!(f.engine.backlog_ms(), 0);
        f.engine.stop().unwrap();
        assert_eq!((f.errors().len(), f.len("runs")), (4, 8));
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_cut_off_at_stop_says_the_end_is_missing() {
        let mut f = Fake::new(
            "cut",
            "echo '{\"ev\":\"ready\"}'\ncat >/dev/null\nexec sleep 30",
            |e| e,
        );
        f.push(5);
        f.engine.stop().unwrap();
        let errs = f.errors();
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(
            (errs[0].code, errs[0].recoverable),
            (Some(ErrorCode::SttBacklog), false)
        );
    }
}
