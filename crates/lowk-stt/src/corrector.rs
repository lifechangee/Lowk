use crate::diag::Window;
use crate::sidecar::{
    drain_stderr, frame_bytes, pcm_i16, spawn_worker, SidecarSpec, KIND_CONTROL, KIND_UTTERANCE,
};
use lowk_types::*;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, SendError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_PENDING: usize = 4;
pub const BUSY_BACKLOG_MS: u32 = 1000;
const MIN_AUDIO_MS: usize = 700;
const MAX_AUDIO_MS: usize = 29_000;
const JOB_TIMEOUT: Duration = Duration::from_secs(30);
const CANCEL_POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
pub struct CorrectionJob {
    pub stream: Stream,
    pub utt: UttId,
    pub rev: u32,
    pub t_start_ns: MonoNs,
    pub t_audio_end_ns: MonoNs,
    pub pcm: Vec<f32>,
    pub original: String,
    pub lang: Option<String>,
    pub allowed: Vec<String>,
}

pub trait CorrectionSink: Send + Sync {
    fn done(&self, stream: Stream, utt: UttId, result: Option<SttEvent>);
    fn decision(
        &self,
        stream: Stream,
        utt: UttId,
        _rev: u32,
        _lang: Option<String>,
        _reason: &'static str,
        result: Option<SttEvent>,
    ) {
        self.done(stream, utt, result);
    }
}

pub trait Corrector: Send + Sync {
    fn start(&self) -> Result<()>;
    fn submit(&self, job: CorrectionJob, sink: Arc<dyn CorrectionSink>, live_backlog_ms: u32) -> bool;
    fn pending(&self) -> usize;
    fn stop(&self, wait: Duration);
    fn stats(&self) -> (u32, u32, Percentiles);
}

pub fn accept_correction(original: &str, raw: &str, allowed: &[String]) -> Option<String> {
    if lowk_types::text::has_replacement(raw) {
        return None;
    }
    let text = lowk_types::text::clean_speech(raw);
    let ok = lowk_types::text::foreign_letter_count(&text, allowed) == 0
        && text != original.trim()
        && plausible(original, &text);
    ok.then_some(text)
}

fn correction_decision(
    original: &str,
    raw: &str,
    allowed: &[String],
    lang: Option<&str>,
) -> (Option<String>, &'static str) {
    if !allowed.is_empty()
        && lang
            .filter(|l| !l.trim().is_empty())
            .is_some_and(|l| !allowed.iter().any(|a| a == &lowk_types::langpolicy::primary(l)))
    {
        return (None, "lang_outside");
    }
    let accepted = accept_correction(original, raw, allowed);
    let reason = if accepted.is_some() {
        "accepted"
    } else {
        "rejected"
    };
    (accepted, reason)
}

pub fn plausible(original: &str, new: &str) -> bool {
    let (o, n) = (original.trim().chars().count(), new.trim().chars().count());
    if n == 0 {
        return false;
    }
    if o < 12 {
        return n < 200;
    }
    let r = n as f32 / o as f32;
    (0.45..=2.2).contains(&r)
}

#[derive(Default)]
struct Counters {
    corrected: AtomicU32,
    skipped: AtomicU32,
    pending: AtomicUsize,
    cancel: AtomicBool,
    lag: Window,
}

struct Queued {
    job: CorrectionJob,
    sink: Arc<dyn CorrectionSink>,
    at: Instant,
}

struct Running {
    tx: SyncSender<Option<Queued>>,
    thread: std::thread::JoinHandle<()>,
}

pub struct WhisperCorrector {
    spec: SidecarSpec,
    c: Arc<Counters>,
    run: Mutex<Option<Running>>,
}

impl WhisperCorrector {
    pub fn new(mut spec: SidecarSpec) -> Self {
        spec.nice = spec.nice.max(15);
        Self {
            spec,
            c: Arc::new(Counters::default()),
            run: Mutex::new(None),
        }
    }
}

impl Corrector for WhisperCorrector {
    fn start(&self) -> Result<()> {
        let mut g = self.run.lock().unwrap();
        if g.is_some() {
            return Ok(());
        }
        if !self.spec.exe.exists() {
            return Err(AppError::new(ErrorCode::NotFound).with_detail("lowk-stt-worker"));
        }
        self.c.cancel.store(false, Ordering::SeqCst);
        let (tx, rx) = sync_channel(MAX_PENDING + 2);
        let spec = self.spec.clone();
        let c = self.c.clone();
        let thread = std::thread::Builder::new()
            .name("lowk-stt-correct".into())
            .spawn(move || run_loop(spec, rx, c))
            .map_err(|e| AppError::new(ErrorCode::SttEngine).with_detail(e.to_string()))?;
        *g = Some(Running { tx, thread });
        Ok(())
    }

    fn submit(&self, job: CorrectionJob, sink: Arc<dyn CorrectionSink>, live_backlog_ms: u32) -> bool {
        let ms = job.pcm.len() / 16;
        let skip = live_backlog_ms > BUSY_BACKLOG_MS
            || self.c.pending.load(Ordering::SeqCst) >= MAX_PENDING
            || !(MIN_AUDIO_MS..=MAX_AUDIO_MS).contains(&ms);
        let g = self.run.lock().unwrap();
        let Some(r) = g.as_ref().filter(|_| !skip) else {
            self.c.skipped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        self.c.pending.fetch_add(1, Ordering::SeqCst);
        if r.tx
            .try_send(Some(Queued {
                job,
                sink,
                at: Instant::now(),
            }))
            .is_err()
        {
            self.c.pending.fetch_sub(1, Ordering::SeqCst);
            self.c.skipped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    fn pending(&self) -> usize {
        self.c.pending.load(Ordering::SeqCst)
    }

    fn stop(&self, wait: Duration) {
        let t0 = Instant::now();
        while self.pending() > 0 && t0.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.c.cancel.store(true, Ordering::SeqCst);
        if let Some(r) = self.run.lock().unwrap().take() {
            let _ = r.tx.try_send(None);
            drop(r.tx);
            let _ = r.thread.join();
        }
    }

    fn stats(&self) -> (u32, u32, Percentiles) {
        (
            self.c.corrected.load(Ordering::Relaxed),
            self.c.skipped.load(Ordering::Relaxed),
            self.c.lag.percentiles(),
        )
    }
}

struct Helper {
    child: std::process::Child,
    frames: Sender<Vec<u8>>,
    writer: std::thread::JoinHandle<()>,
    replies: Receiver<Reply>,
}

impl Helper {
    fn new((child, mut stdin, replies): Conn) -> Self {
        let (frames, rx) = channel::<Vec<u8>>();
        let writer = std::thread::spawn(move || {
            for frame in rx {
                if stdin.write_all(&frame).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            frames,
            writer,
            replies,
        }
    }

    fn end(mut self) {
        let _ = self.child.kill();
        std::thread::spawn(move || {
            let _ = self.child.wait();
            drop(self.frames);
            let _ = self.writer.join();
        });
    }
}

fn open(spec: &SidecarSpec, c: &Arc<Counters>) -> Option<Helper> {
    let (tx, rx) = sync_channel(0);
    let (spec, starting) = (spec.clone(), c.clone());
    std::thread::spawn(move || {
        let helper = connect(&spec, &starting.cancel).map(Helper::new);
        if let Err(SendError(Some(helper))) = tx.send(helper) {
            helper.end();
        }
    });
    while !c.cancel.load(Ordering::SeqCst) {
        match rx.recv_timeout(CANCEL_POLL) {
            Ok(helper) => return helper,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    None
}

pub(crate) struct Reply {
    pub id: u64,
    pub text: String,
    pub lang: Option<String>,
}

fn run_loop(spec: SidecarSpec, rx: Receiver<Option<Queued>>, c: Arc<Counters>) {
    let mut next_id = 0u64;
    let mut abandoned = 0u32;
    let mut conn: Option<Helper> = None;
    loop {
        let q = match rx.recv() {
            Ok(Some(q)) => q,
            _ => break,
        };
        if c.cancel.load(Ordering::SeqCst) {
            abandoned += 1;
            c.pending.fetch_sub(1, Ordering::SeqCst);
            q.sink.done(q.job.stream, q.job.utt, None);
            continue;
        }
        let finish = |q: &Queued, ev: Option<SttEvent>| {
            c.pending.fetch_sub(1, Ordering::SeqCst);
            q.sink.done(q.job.stream, q.job.utt, ev);
        };
        if conn.is_none() {
            match open(&spec, &c) {
                Some(x) => conn = Some(x),
                None => {
                    c.skipped.fetch_add(1, Ordering::Relaxed);
                    finish(&q, None);
                    continue;
                }
            }
        }
        let helper = conn.as_ref().unwrap();
        next_id += 1;
        let lang = q.job.lang.clone().unwrap_or_default();
        let mut p = Vec::with_capacity(9 + lang.len() + q.job.pcm.len() * 2);
        p.extend_from_slice(&next_id.to_le_bytes());
        p.push(lang.len().min(255) as u8);
        p.extend_from_slice(lang.as_bytes());
        pcm_i16(&q.job.pcm, &mut p);
        let mut reply = None;
        if helper.frames.send(frame_bytes(KIND_UTTERANCE, &p)).is_ok() {
            let t0 = Instant::now();
            while !c.cancel.load(Ordering::SeqCst) {
                let left = JOB_TIMEOUT.saturating_sub(t0.elapsed()).min(CANCEL_POLL);
                match helper.replies.recv_timeout(left) {
                    Ok(r) if r.id == next_id => {
                        reply = Some(r);
                        break;
                    }
                    Ok(_) => {}
                    Err(RecvTimeoutError::Timeout) if t0.elapsed() < JOB_TIMEOUT => {}
                    Err(_) => break,
                }
            }
        }
        let Some(r) = reply else {
            if c.cancel.load(Ordering::SeqCst) {
                abandoned += 1;
            } else {
                tracing::warn!("correction worker failed or timed out; restarting it");
            }
            if let Some(helper) = conn.take() {
                helper.end();
            }
            c.skipped.fetch_add(1, Ordering::Relaxed);
            finish(&q, None);
            continue;
        };
        c.lag
            .record(q.at.elapsed().as_millis().min(u32::MAX as u128) as u32);
        let (accepted, reason) =
            correction_decision(&q.job.original, &r.text, &q.job.allowed, r.lang.as_deref());
        let changed = accepted.is_some();
        let text = accepted.unwrap_or_default();
        let detected_lang = r.lang.clone();
        let ev = changed.then(|| SttEvent {
            stream: q.job.stream,
            utt: q.job.utt,
            rev: q.job.rev + 1,
            kind: SttKind::Final,
            text,
            lang: r.lang,
            lang_src: None,
            t_start_ns: q.job.t_start_ns,
            t_audio_end_ns: q.job.t_audio_end_ns,
            t_emit_ns: now_mono_ns(),
        });
        if changed {
            c.corrected.fetch_add(1, Ordering::Relaxed);
        }
        c.pending.fetch_sub(1, Ordering::SeqCst);
        q.sink
            .decision(q.job.stream, q.job.utt, q.job.rev + 1, detected_lang, reason, ev);
    }
    if let Some(helper) = conn {
        let _ = helper.frames.send(frame_bytes(KIND_CONTROL, br#"{"op":"stop"}"#));
        std::thread::sleep(Duration::from_millis(100));
        helper.end();
    }
    while let Ok(Some(q)) = rx.try_recv() {
        abandoned += 1;
        c.pending.fetch_sub(1, Ordering::SeqCst);
        q.sink.done(q.job.stream, q.job.utt, None);
    }
    if abandoned > 0 {
        tracing::info!(abandoned, "background corrections abandoned at call stop");
    }
}

pub(crate) type Conn = (std::process::Child, std::process::ChildStdin, Receiver<Reply>);

pub(crate) fn connect(spec: &SidecarSpec, cancel: &AtomicBool) -> Option<Conn> {
    let mut child = spawn_worker(spec).ok()?;
    drain_stderr(&mut child, "correct");
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = channel();
    let (ready_tx, ready_rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match v["ev"].as_str() {
                Some("ready") => {
                    let _ = ready_tx.send(());
                }
                Some("corr") => {
                    let _ = tx.send(Reply {
                        id: v["id"].as_u64().unwrap_or(0),
                        text: v["text"].as_str().unwrap_or("").to_owned(),
                        lang: v["lang"].as_str().map(str::to_owned),
                    });
                }
                _ => {}
            }
        }
    });
    let t0 = Instant::now();
    let ready = loop {
        match ready_rx.recv_timeout(CANCEL_POLL) {
            Ok(()) => break true,
            Err(RecvTimeoutError::Timeout)
                if t0.elapsed() < Duration::from_secs(90) && !cancel.load(Ordering::SeqCst) => {}
            Err(_) => break false,
        }
    };
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    Some((child, stdin, rx))
}

type FakeFn = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct FakeCorrector {
    pub f: FakeFn,
    pub delay: Duration,
    pending: Arc<AtomicUsize>,
    pub submitted: Arc<AtomicU32>,
}
impl FakeCorrector {
    pub fn new(delay: Duration, f: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self {
            f: Box::new(f),
            delay,
            pending: Arc::new(AtomicUsize::new(0)),
            submitted: Arc::new(AtomicU32::new(0)),
        }
    }
}
impl Corrector for FakeCorrector {
    fn start(&self) -> Result<()> {
        Ok(())
    }
    fn submit(&self, job: CorrectionJob, sink: Arc<dyn CorrectionSink>, live_backlog_ms: u32) -> bool {
        if live_backlog_ms > BUSY_BACKLOG_MS {
            return false;
        }
        self.submitted.fetch_add(1, Ordering::SeqCst);
        self.pending.fetch_add(1, Ordering::SeqCst);
        let out = (self.f)(&job.original);
        let (d, p) = (self.delay, self.pending.clone());
        std::thread::spawn(move || {
            std::thread::sleep(d);
            let ev = out.map(|text| SttEvent {
                stream: job.stream,
                utt: job.utt,
                rev: job.rev + 1,
                kind: SttKind::Final,
                text,
                lang: None,
                lang_src: None,
                t_start_ns: job.t_start_ns,
                t_audio_end_ns: job.t_audio_end_ns,
                t_emit_ns: now_mono_ns(),
            });
            sink.done(job.stream, job.utt, ev);
            p.fetch_sub(1, Ordering::SeqCst);
        });
        true
    }
    fn pending(&self) -> usize {
        self.pending.load(Ordering::SeqCst)
    }
    fn stop(&self, wait: Duration) {
        let t0 = Instant::now();
        while self.pending() > 0 && t0.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stats(&self) -> (u32, u32, Percentiles) {
        (0, 0, Percentiles::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plausibility_guards_against_hallucinations() {
        assert!(plausible("привет как дела у вас", "Привет, как дела у вас?"));
        assert!(!plausible(
            "привет как дела у вас сегодня",
            "Спасибо за просмотр!!! Спасибо за просмотр!!! Спасибо за просмотр!!!"
        ));
        assert!(!plausible("привет как дела у вас сегодня", ""));
        assert!(!plausible("привет как дела у вас сегодня", "да"));
        assert!(plausible("да", "Да."));
    }

    #[test]
    fn submit_without_worker_is_skipped_not_blocking() {
        let c = WhisperCorrector::new(SidecarSpec {
            exe: "/nonexistent".into(),
            args: vec![],
            nice: 0,
        });
        assert!(c.start().is_err());
        struct S;
        impl CorrectionSink for S {
            fn done(&self, _: Stream, _: UttId, _: Option<SttEvent>) {}
        }
        let job = CorrectionJob {
            stream: Stream::Me,
            utt: 1,
            rev: 1,
            t_start_ns: 0,
            t_audio_end_ns: 1,
            pcm: vec![0.0; 32000],
            original: "x".into(),
            lang: None,
            allowed: vec![],
        };
        assert!(!c.submit(job, Arc::new(S), 0));
        assert_eq!(c.stats().1, 1);
    }

    #[test]
    fn correction_detected_language_must_be_allowed() {
        let ru_en = vec!["ru".into(), "en".into()];
        let ru_uk = vec!["ru".into(), "uk".into()];
        let (original, correction) = ("hello world", "Hello world.");
        assert_eq!(
            correction_decision(original, correction, &ru_en, Some("uk")),
            (None, "lang_outside")
        );
        assert_eq!(
            correction_decision(original, correction, &ru_uk, Some("uk")).1,
            "accepted"
        );
        assert_eq!(
            correction_decision(original, correction, &ru_en, None).0,
            accept_correction(original, correction, &ru_en)
        );
        assert_eq!(
            correction_decision(original, correction, &[], Some("uk")).1,
            "accepted"
        );
    }

    #[test]
    fn correction_rule_follows_the_call_languages() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let live = "давай обсудим ваши цели на квартал";
        let drift = "Dawaj obsudim waszą cele na kwartał";
        assert_eq!(accept_correction(live, drift, &l(&["ru", "en"])), None);
        assert_eq!(
            accept_correction("dawaj obsudim wasze cele na kwartal", drift, &l(&["pl", "en"])).as_deref(),
            Some(drift)
        );
        let good = "Давай обсудим ваши цели на квартал.";
        assert_eq!(
            accept_correction(live, good, &l(&["ru", "en"])).as_deref(),
            Some(good)
        );
        assert_eq!(accept_correction(live, good, &l(&["ru"])).as_deref(), Some(good));
        assert_eq!(accept_correction(live, good, &l(&["en"])), None);
        assert_eq!(
            accept_correction(live, "Давай обсу\u{FFFD}дим ваши цели на квартал", &l(&["ru"])),
            None
        );
        assert_eq!(accept_correction(good, good, &l(&["ru"])), None);
        assert_eq!(
            accept_correction("dawaj obsudim wasze cele", "Dawaj obsudim waszą cele", &[]).as_deref(),
            Some("Dawaj obsudim waszą cele")
        );
    }

    #[cfg(unix)]
    mod helper {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;

        #[derive(Default)]
        struct Sink {
            done: AtomicU32,
            corrected: AtomicU32,
        }
        impl CorrectionSink for Sink {
            fn done(&self, _: Stream, _: UttId, result: Option<SttEvent>) {
                self.done.fetch_add(1, Ordering::SeqCst);
                if result.is_some() {
                    self.corrected.fetch_add(1, Ordering::SeqCst);
                }
            }
        }

        struct Fake {
            dir: PathBuf,
            c: WhisperCorrector,
            sink: Arc<Sink>,
        }

        impl Fake {
            fn start(name: &str, body: &str) -> Self {
                let dir = std::env::temp_dir().join(format!("lowk-{name}-{}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                let exe = dir.join("worker.sh");
                let script = format!("#!/bin/sh\necho $$ >> '{}/pids'\n{body}\n", dir.display());
                std::fs::write(&exe, script).unwrap();
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
                let c = WhisperCorrector::new(SidecarSpec {
                    exe,
                    args: vec![],
                    nice: 0,
                });
                c.start().unwrap();
                Self {
                    dir,
                    c,
                    sink: Arc::default(),
                }
            }

            fn submit(&self, utt: UttId, samples: usize) {
                let job = CorrectionJob {
                    stream: Stream::Me,
                    utt,
                    rev: 1,
                    t_start_ns: 0,
                    t_audio_end_ns: 1,
                    pcm: vec![0.0; samples],
                    original: "привет как дела у вас".into(),
                    lang: None,
                    allowed: vec![],
                };
                assert!(self.c.submit(job, self.sink.clone(), 0));
            }

            fn wait_for_helper(&self) {
                let t0 = Instant::now();
                while !self.dir.join("pids").exists() {
                    assert!(t0.elapsed() < Duration::from_secs(300), "helper never ran");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }

            fn stop_within(&self, wait: Duration) {
                let t0 = Instant::now();
                self.c.stop(wait);
                let took = t0.elapsed();
                assert!(took < wait + Duration::from_secs(2), "stop took {took:?}");
            }

            fn assert_clean(self, jobs: u32, corrected: u32) {
                assert_eq!(self.c.pending(), 0);
                assert_eq!(self.sink.done.load(Ordering::SeqCst), jobs);
                assert_eq!(self.sink.corrected.load(Ordering::SeqCst), corrected);
                let pids = std::fs::read_to_string(self.dir.join("pids")).unwrap_or_default();
                let alive = |pid: &&str| {
                    lowk_platform::process::command("/bin/kill")
                        .args(["-0", pid])
                        .stderr(std::process::Stdio::null())
                        .status()
                        .unwrap()
                        .success()
                };
                let t0 = Instant::now();
                while let Some(pid) = pids.split_whitespace().find(alive) {
                    assert!(
                        t0.elapsed() < Duration::from_secs(300),
                        "helper {pid} left behind"
                    );
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::fs::remove_dir_all(&self.dir).unwrap();
            }
        }

        const LONG: usize = MAX_AUDIO_MS * 16;

        #[test]
        fn stop_abandons_queued_jobs_and_a_silent_worker_within_the_grace() {
            let f = Fake::start("silent-worker", "echo '{\"ev\":\"ready\"}'\nexec sleep 20");
            for utt in 0..MAX_PENDING as u64 {
                f.submit(utt, 32000);
            }
            f.stop_within(Duration::from_millis(300));
            f.c.start().unwrap();
            assert!(
                !f.c.c.cancel.load(Ordering::SeqCst),
                "the next call must not inherit the cancel"
            );
            f.c.stop(Duration::ZERO);
            f.assert_clean(MAX_PENDING as u32, 0);
        }

        #[test]
        fn stop_is_not_held_by_a_worker_that_reads_nothing() {
            let f = Fake::start("deaf-worker", "echo '{\"ev\":\"ready\"}'\nexec sleep 20");
            f.submit(1, LONG);
            f.submit(2, LONG);
            f.wait_for_helper();
            f.stop_within(Duration::from_millis(300));
            f.assert_clean(2, 0);
        }

        #[test]
        fn stop_is_not_held_by_a_worker_that_is_still_starting() {
            let f = Fake::start("starting-worker", "exec sleep 20");
            f.submit(1, 32000);
            f.wait_for_helper();
            f.stop_within(Duration::from_millis(300));
            f.assert_clean(1, 0);
        }

        #[test]
        fn a_job_that_fits_the_wait_is_finished_before_the_worker_goes() {
            let mut f = Fake::start(
                "healthy-worker",
                "echo '{\"ev\":\"ready\"}'\nhead -c 928014 >/dev/null\nsleep 1\n\
                 echo '{\"ev\":\"corr\",\"id\":1,\"text\":\"Привет, как дела у вас?\"}'\nexec cat >/dev/null",
            );
            f.c.stop(Duration::ZERO);
            f.c.spec.nice = 0;
            f.c.start().unwrap();
            f.submit(1, LONG);
            f.c.stop(Duration::from_secs(300));
            f.assert_clean(1, 1);
        }
    }
}
