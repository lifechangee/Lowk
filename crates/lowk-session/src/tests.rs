use super::*;
use lowk_audio::{FakeAudioBackend, FakeAudioRemote};
use lowk_types::fakes::{InlineMainThread, MemSettingsStore, NoopRetriever};
use lowk_types::*;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Rig {
    session: Session,
    store: Arc<MemCallStore>,
    audio: FakeAudioRemote,
}

fn rig(configure: impl FnOnce(&mut SessionDeps)) -> Rig {
    let mut deps = SessionDeps::new(
        Arc::new(InlineMainThread),
        Arc::new(NoopRetriever),
        Arc::new(MemSettingsStore::default()),
    );
    let store = Arc::new(MemCallStore::default());
    let (audio, remote) = FakeAudioBackend::new();
    deps.store = store.clone();
    deps.audio = Arc::new(Mutex::new(audio));
    deps.demo_pace = DemoPace::Instant;
    deps.record_demo = true;
    configure(&mut deps);
    Rig {
        session: Session::new(deps),
        store,
        audio: remote,
    }
}

fn opts(demo: bool) -> StartOpts {
    StartOpts {
        scenario: Some(Scenario::Assist),
        title: None,
        folder: None,
        system: None,
        mic: None,
        demo,
        languages: None,
    }
}

fn phases(rx: &Receiver<AppEvent>) -> Vec<SessionPhase> {
    rx.try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some(s.phase),
            _ => None,
        })
        .collect()
}

fn frame(stream: Stream, t: u64) -> Frame16k {
    Frame16k {
        stream,
        t_mono_ns: t,
        pcm: vec![0.0; 320],
    }
}

fn ev(stream: Stream, utt: u64, start_s: u64, end_s: u64, text: &str) -> SttEvent {
    const S: u64 = 1_000_000_000;
    SttEvent {
        stream,
        utt,
        rev: 0,
        kind: SttKind::Final,
        text: text.into(),
        lang: None,
        lang_src: None,
        t_start_ns: start_s * S,
        t_audio_end_ns: end_s * S,
        t_emit_ns: end_s * S,
    }
}

fn brief(typed: Option<&str>) -> AskRequest {
    AskRequest {
        template_id: TEMPLATE_BRIEF.into(),
        typed_text: typed.map(Into::into),
    }
}

#[test]
fn transition_table() {
    use SessionPhase::*;
    let all = [Idle, Starting, Recording, Paused, Stopping];
    let ok: Vec<_> = all
        .iter()
        .flat_map(|a| all.iter().map(move |b| (*a, *b)))
        .filter(|(a, b)| phase_allowed(*a, *b))
        .collect();
    assert_eq!(
        ok,
        vec![
            (Idle, Starting),
            (Starting, Idle),
            (Starting, Recording),
            (Recording, Paused),
            (Recording, Stopping),
            (Paused, Recording),
            (Paused, Stopping),
            (Stopping, Idle),
        ]
    );
}

#[test]
fn live_lifecycle_pause_and_errors() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    assert_eq!(r.session.stop().unwrap_err().code, ErrorCode::SessionIdle);
    assert_eq!(r.session.pause().unwrap_err().code, ErrorCode::SessionIdle);

    let id = r.session.start(opts(false)).unwrap();
    let st = r.session.state();
    assert_eq!(
        (st.phase, st.call, st.demo),
        (SessionPhase::Recording, Some(id), false)
    );
    assert_eq!(
        r.session.start(opts(false)).unwrap_err().code,
        ErrorCode::SessionBusy
    );
    assert_eq!(r.session.resume().unwrap_err().code, ErrorCode::SessionBusy);

    assert!(r.audio.push_frame(frame(Stream::Me, 1)));
    r.session.pause().unwrap();
    assert_eq!(r.session.pause().unwrap_err().code, ErrorCode::SessionBusy);
    for i in 0..20 {
        r.audio.push_frame(frame(Stream::Me, i));
    }
    r.session.resume().unwrap();
    r.session.stop().unwrap();
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
    assert_eq!(r.audio.stops(), 1);
    assert!(!r.audio.is_capturing());
    assert_eq!(*r.store.finished.lock().unwrap(), 1);
    assert_eq!(*r.store.discarded.lock().unwrap(), 0);

    use SessionPhase::*;
    assert_eq!(
        phases(&rx),
        vec![Starting, Recording, Paused, Recording, Stopping, Idle]
    );
    r.session.start(opts(false)).unwrap();
    r.session.stop().unwrap();
}

#[test]
fn engine_output_reaches_transcript_bus_and_journal() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::System, 1_000 + i));
    }
    let snap = r.session.snapshot();
    assert_eq!(snap.transcript.len(), 1);
    assert!(!snap.transcript[0].is_final);
    r.session.stop().unwrap();

    let snap = r.session.snapshot();
    assert_eq!(snap.transcript.len(), 1);
    assert!(snap.transcript[0].is_final);
    let kinds: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Stt(s) => Some((s.rev, s.kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![(0, SttKind::Partial), (1, SttKind::Partial), (2, SttKind::Final)]
    );
    let entries = r.store.entries.lock().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(matches!(&entries[0], CallEntry::Marker { text, .. } if text == "Сценарий: Мне нужна помощь"));
    assert!(matches!(&entries[1], CallEntry::Final { event } if event.stream == Stream::System));
    let calls = r.store.calls.lock().unwrap();
    assert_eq!(calls[0].speaker_me, "Я");
    assert!(calls[0].started.ends_with('Z'));
}

fn correction_rig(f: impl Fn(&str) -> Option<String> + Send + Sync + 'static, delay_ms: u64) -> Rig {
    rig(|d| {
        d.corrector = Some(Arc::new(lowk_stt::FakeCorrector::new(
            Duration::from_millis(delay_ms),
            f,
        )));
    })
}

#[test]
fn background_correction_replaces_text_and_journals_only_the_better_one() {
    let r = correction_rig(|t| Some(format!("{} (whisper)", t)), 60);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::System, 1_000 + i));
    }
    let live = r.session.snapshot().transcript[0].text.clone();
    assert!(live.starts_with("fake utterance"));
    r.session.stop().unwrap();

    let snap = r.session.snapshot();
    assert_eq!(snap.transcript.len(), 1);
    assert!(snap.transcript[0].text.ends_with("(whisper)"));
    let revs: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Stt(s) => Some((s.rev, s.kind)),
            _ => None,
        })
        .collect();
    assert_eq!(revs.last(), Some(&(3, SttKind::Final)));
    let entries = r.store.entries.lock().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(matches!(&entries[0], CallEntry::Marker { text, .. } if text == "Сценарий: Мне нужна помощь"));
    assert!(matches!(&entries[1], CallEntry::Final { event } if event.text.ends_with("(whisper)")));
    let d = r.session.stt_diagnostics().unwrap();
    assert_eq!(d.engine, "fake");
}

#[test]
fn unchanged_or_skipped_correction_keeps_the_live_text_in_the_journal() {
    let r = correction_rig(|_| None, 10);
    r.session.start(opts(false)).unwrap();
    for i in 0..12 {
        r.audio.push_frame(frame(Stream::Me, 1_000 + i));
    }
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(matches!(&entries[0], CallEntry::Marker { text, .. } if text == "Сценарий: Мне нужна помощь"));
    assert!(matches!(&entries[1], CallEntry::Final { event } if event.text.starts_with("fake utterance")));
}

#[test]
fn ask_never_waits_for_correction() {
    let r = correction_rig(|t| Some(t.to_uppercase()), 3000);
    r.session.start(opts(false)).unwrap();
    for i in 0..12 {
        r.audio.push_frame(frame(Stream::System, 1_000 + i));
    }
    let t0 = std::time::Instant::now();
    r.session.ask(brief(None)).unwrap();
    assert!(t0.elapsed() < Duration::from_millis(500));
    r.session.stop().unwrap();
}

#[test]
fn empty_complement_refusal_emits_error_without_opening_answer_or_record() {
    let r = rig(|_| {});
    let events = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    assert_eq!(
        r.session
            .ask(AskRequest {
                template_id: "complement".into(),
                typed_text: None,
            })
            .unwrap_err()
            .code,
        ErrorCode::MyAnswerEmpty
    );
    let got: Vec<_> = events.try_iter().collect();
    assert!(got.iter().any(|event| matches!(event, AppEvent::Llm(LlmEvent::Error { error, .. }) if error.code == ErrorCode::MyAnswerEmpty)));
    assert!(
        r.session.qa_records().is_empty(),
        "a refused complement must not arm an answer"
    );
    let entries = r.store.entries.lock().unwrap();
    assert!(
        matches!(entries.as_slice(), [CallEntry::Marker { text, .. }] if text == "Сценарий: Мне нужна помощь"),
        "a refused complement must not journal a Q&A"
    );
    drop(entries);
    r.session.stop().unwrap();
}

#[test]
fn live_heartbeat_runs_for_silent_demo_and_engine_calls() {
    for demo in [true, false] {
        let r = rig(|_| {});
        r.session.start(opts(demo)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline
            && !r.store.heartbeats.lock().unwrap().iter().any(|o| *o >= 2)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        r.session.stop().unwrap();
        let beats = r.store.heartbeats.lock().unwrap();
        assert!(
            beats.iter().any(|offset| *offset >= 2),
            "demo={demo}, beats={beats:?}"
        );
    }
}

#[test]
fn failed_start_rolls_back_to_idle() {
    let r = rig(|d| {
        let mut s = d.settings.get();
        s.stt.engine = "nope".into();
        d.settings = Arc::new(MemSettingsStore::new(s));
    });
    let rx = r.session.subscribe();
    assert_eq!(
        r.session.start(opts(false)).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
    assert_eq!(phases(&rx), vec![SessionPhase::Starting, SessionPhase::Idle]);
    assert!(!r.audio.is_capturing());
    assert_eq!(*r.store.finished.lock().unwrap(), 0);
    assert_eq!(*r.store.discarded.lock().unwrap(), 1);
}

fn run_demo(r: &Rig) {
    r.session.start(opts(true)).unwrap();
    r.session.wait_demo();
    assert!(r.session.demo_finished());
}

#[test]
fn demo_feed_builds_transcript_and_links_my_answers() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    let qa_rx = r.session.subscribe_qa();
    run_demo(&r);
    assert!(r.session.state().demo);

    let snap = r.session.snapshot();
    assert_eq!(snap.transcript.len(), 10);
    assert!(snap.transcript.iter().all(|l| l.is_final));
    assert!(snap.transcript.iter().any(|l| l.text.contains("EBITDA")));
    assert!(snap.transcript.iter().map(|l| l.offset_s).max().unwrap() >= 60);

    let qa = r.session.qa_records();
    assert_eq!(qa.len(), 2);
    assert!(qa[0].question.contains("EBITDA"));
    assert!(qa[0].hint.starts_with("EBITDA"));
    assert!(qa[0].my_answer.contains("операционная прибыль"));
    assert!(qa[0].my_answer.contains("cash-proxy"));
    assert_eq!(qa[0].closed, Some(CloseReason::NextAsk));
    assert!(qa[1].my_answer.starts_with("Конечно"));
    assert_eq!(qa[1].closed, None);

    let llm: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Llm(l) => Some(l),
            _ => None,
        })
        .collect();
    let starts = llm.iter().filter(|l| matches!(l, LlmEvent::Start { .. })).count();
    let dones = llm.iter().filter(|l| matches!(l, LlmEvent::Done { .. })).count();
    assert_eq!((starts, dones), (2, 2));
    let streamed: String = llm
        .iter()
        .skip(1)
        .take_while(|l| !matches!(l, LlmEvent::Done { .. }))
        .filter_map(|l| match l {
            LlmEvent::Delta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, qa[0].hint);
    let ups: Vec<_> = qa_rx.try_iter().collect();
    assert!(ups.iter().any(|u| u.state == MyAnswerState::Closed));
    assert!(ups
        .iter()
        .any(|u| u.state == MyAnswerState::Listening && u.text.contains("EBITDA")));

    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    let count = |f: fn(&CallEntry) -> bool| entries.iter().filter(|e| f(e)).count();
    assert_eq!(count(|e| matches!(e, CallEntry::Final { .. })), 10);
    assert_eq!(count(|e| matches!(e, CallEntry::Qa { .. })), 2);
    assert_eq!(count(|e| matches!(e, CallEntry::MyAnswer { .. })), 2);
    assert!(*r.store.materializations.lock().unwrap() >= 2);
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
    assert!(!r.session.state().demo);
}

#[test]
fn demo_feed_is_deterministic_across_runs() {
    let digest = || {
        let r = rig(|_| {});
        run_demo(&r);
        let t = r.session.snapshot().transcript;
        let q: Vec<_> = r
            .session
            .qa_records()
            .into_iter()
            .map(|q| (q.question, q.hint, q.my_answer, q.closed))
            .collect();
        r.session.stop().unwrap();
        (t, q)
    };
    assert_eq!(digest(), digest());
}

#[test]
fn demo_without_record_flag_skips_store() {
    let r = rig(|d| d.record_demo = false);
    run_demo(&r);
    r.session.stop().unwrap();
    assert!(r.store.calls.lock().unwrap().is_empty());
}

#[test]
fn stop_cancels_a_realtime_demo() {
    let r = rig(|d| d.demo_pace = DemoPace::Realtime(1.0));
    r.session.start(opts(true)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    r.session.stop().unwrap();
    assert!(!r.session.demo_finished());
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
}

#[test]
fn live_ask_streams_hint_and_collects_my_answer() {
    let r = rig(|d| d.hints = Arc::new(StubHints("Короткий ответ: да.".into())));
    let rx = r.session.subscribe();
    assert_eq!(
        r.session.ask(brief(None)).unwrap_err().code,
        ErrorCode::SessionIdle
    );
    r.session.start(opts(false)).unwrap();
    let bad = AskRequest {
        template_id: "zzz".into(),
        typed_text: None,
    };
    assert_eq!(r.session.ask(bad).unwrap_err().code, ErrorCode::NotFound);
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Что такое EBITDA?"));
    let qa_id = r.session.ask(brief(None)).unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).expect("llm done") {
            AppEvent::Llm(LlmEvent::Done { .. }) => break,
            AppEvent::Llm(LlmEvent::Error { error, .. }) => panic!("{error:?}"),
            _ => {}
        }
    }
    let rec = r.session.qa_records().remove(0);
    assert_eq!((rec.qa_id, rec.question.as_str()), (qa_id, "Что такое EBITDA?"));
    assert_eq!(rec.hint, "Короткий ответ: да.");
    let t = now_mono_ns() / 1_000_000_000 + 2;
    r.session
        .inject_stt(ev(Stream::Me, 1, t, t + 2, "Это прибыль до налогов."));
    assert_eq!(
        r.session.my_answer(&qa_id).as_deref(),
        Some("Это прибыль до налогов.")
    );
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::Qa { question, .. } if question == "Что такое EBITDA?")));
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::MyAnswer { text, .. } if text == "Это прибыль до налогов.")));
}

#[test]
fn complement_requires_the_current_answer_and_qa_done_closes_it() {
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: None,
        cloud: false,
    });
    let hints_for_rig = hints.clone();
    let r = rig(|d| d.hints = hints_for_rig);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let finish_ask = |rx: &Receiver<AppEvent>| loop {
        if matches!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            AppEvent::Llm(LlmEvent::Done { .. })
        ) {
            break;
        }
    };
    let first = r.session.ask(brief(None)).unwrap();
    finish_ask(&rx);
    let t = now_mono_ns() / 1_000_000_000 + 2;
    r.session.inject_stt(ev(Stream::Me, 1, t, t + 1, "старый ответ"));
    r.session.ask(brief(None)).unwrap();
    finish_ask(&rx);
    let before = hints.seen.lock().unwrap().len();
    let complement = AskRequest {
        template_id: TEMPLATE_COMPLEMENT.into(),
        typed_text: None,
    };
    assert_eq!(
        r.session.ask(complement.clone()).unwrap_err().code,
        ErrorCode::MyAnswerEmpty
    );
    assert_eq!(
        hints.seen.lock().unwrap().len(),
        before,
        "empty answer must not reach the generator"
    );
    assert_eq!(r.session.my_answer(&first).as_deref(), Some("старый ответ"));
    r.session.qa_done().unwrap();
    assert_eq!(
        r.session.ask(complement).unwrap_err().code,
        ErrorCode::MyAnswerEmpty
    );
    r.session.stop().unwrap();
}

struct WaitForAskCancel;
impl HintGenerator for WaitForAskCancel {
    fn generate(&self, req: &HintRequest, on_delta: &mut dyn FnMut(&str)) -> Result<String> {
        on_delta("Часть ответа");
        while !req.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok("Часть ответа".into())
    }
}

#[test]
fn cancelling_a_stream_keeps_the_partial_answer_and_emits_cancelled() {
    let r = rig(|d| d.hints = Arc::new(WaitForAskCancel));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("вопрос"))).unwrap();
    loop {
        if matches!(
            rx.recv_timeout(Duration::from_secs(5)).expect("first delta"),
            AppEvent::Llm(LlmEvent::Delta { .. })
        ) {
            break;
        }
    }
    r.session.cancel_ask();
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).expect("cancel event") {
            AppEvent::Llm(LlmEvent::Error { error, .. }) => {
                assert_eq!(error.code, ErrorCode::LlmCancelled);
                break;
            }
            AppEvent::Llm(LlmEvent::Done { .. }) => panic!("cancelled answer must not be marked complete"),
            _ => {}
        }
    }
    assert_eq!(r.session.qa_records()[0].hint, "Часть ответа");
    r.session.stop().unwrap();
}

struct FailingHints;
impl HintGenerator for FailingHints {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        Err(AppError::new(ErrorCode::LlmProvider))
    }
}

#[test]
fn failed_ask_emits_error_and_arms_nothing() {
    let r = rig(|d| d.hints = Arc::new(FailingHints));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("q"))).unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(5)).expect("llm error") {
            AppEvent::Llm(LlmEvent::Error { error, .. }) => {
                assert_eq!(error.code, ErrorCode::LlmProvider);
                break;
            }
            AppEvent::Llm(LlmEvent::Done { .. }) => panic!("unexpected done"),
            _ => {}
        }
    }
    r.session.stop().unwrap();
    assert!(r.session.qa_records().is_empty());
}

struct BrokenAnswer {
    written: &'static str,
    code: ErrorCode,
}
impl HintGenerator for BrokenAnswer {
    fn generate(&self, _r: &HintRequest, d: &mut dyn FnMut(&str)) -> Result<String> {
        d(self.written);
        Err(AppError::new(self.code))
    }
}

#[test]
fn an_answer_that_breaks_off_is_saved_as_far_as_it_got_and_still_reports_the_error() {
    for code in [
        ErrorCode::Network,
        ErrorCode::LlmProvider,
        ErrorCode::LlmCancelled,
    ] {
        let r = rig(|d| {
            d.hints = Arc::new(BrokenAnswer {
                written: "Начало [1] ответа",
                code,
            })
        });
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        r.session.ask(brief(Some("Какая ставка?"))).unwrap();
        let evs = wait_llm_end(&rx);
        assert!(
            matches!(evs.last(), Some(LlmEvent::Error { error, .. }) if error.code == code),
            "{evs:?}"
        );
        r.session.stop().unwrap();
        let entries = r.store.entries.lock().unwrap();
        assert!(
            entries
                .iter()
                .any(|e| matches!(e, CallEntry::Qa { question, answer, .. }
                if question == "Какая ставка?" && answer == "Начало ответа\n\n(ответ оборван)")),
            "{code:?}: {entries:?}"
        );
    }
}

#[test]
fn a_question_that_got_no_answer_text_is_not_saved() {
    for written in ["", " \n"] {
        let r = rig(|d| {
            d.hints = Arc::new(BrokenAnswer {
                written,
                code: ErrorCode::Network,
            })
        });
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        r.session.ask(brief(Some("q"))).unwrap();
        wait_llm_end(&rx);
        r.session.stop().unwrap();
        assert!(r.session.qa_records().is_empty());
        let entries = r.store.entries.lock().unwrap();
        assert!(!entries.iter().any(|e| matches!(e, CallEntry::Qa { .. })));
    }
}

#[test]
fn a_broken_off_answer_is_marked_in_the_language_of_the_call_and_an_open_code_block_is_closed() {
    for (written, closed) in [
        ("```py\nx = 1", "```py\nx = 1\n```"),
        ("~~~py\nx = 1", "~~~py\nx = 1\n~~~"),
        ("````md\n```\nx\n```", "````md\n```\nx\n```\n````"),
        (
            "1. Step:\n   ```py\n   x = 1",
            "1. Step:\n   ```py\n   x = 1\n   ```",
        ),
        ("- ```\n  x", "- ```\n  x\n  ```"),
        ("> ~~~\n> x", "> ~~~\n> x\n> ~~~"),
        ("Use ``` to open a block", "Use ``` to open a block"),
        ("> ```\n> x\n", "> ```\n> x\n> ```"),
    ] {
        let r = rig(|d| {
            let mut s = Settings::default();
            s.ui.language = UiLanguage::En;
            d.settings = Arc::new(MemSettingsStore::new(s));
            d.hints = Arc::new(BrokenAnswer {
                written,
                code: ErrorCode::Network,
            })
        });
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        r.session.ask(brief(Some("q"))).unwrap();
        wait_llm_end(&rx);
        r.session.stop().unwrap();
        let entries = r.store.entries.lock().unwrap();
        let want = format!("{closed}\n\n(answer cut off)");
        assert!(
            entries
                .iter()
                .any(|e| matches!(e, CallEntry::Qa { answer, .. } if *answer == want)),
            "{written:?}: {entries:?}"
        );
    }
}

struct OverTheLimit;
impl HintGenerator for OverTheLimit {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        unreachable!("the session uses generate_ex")
    }
    fn generate_ex(
        &self,
        _r: &HintRequest,
        _s: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        d: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        d("Начало");
        Ok(HintOutcome {
            answer: "Начало".into(),
            truncated: true,
            ..HintOutcome::default()
        })
    }
}

#[test]
fn an_answer_cut_by_the_token_limit_is_marked_in_the_call_file() {
    let r = rig(|d| d.hints = Arc::new(OverTheLimit));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("q"))).unwrap();
    let evs = wait_llm_end(&rx);
    assert!(
        matches!(evs.last(), Some(LlmEvent::Done { truncated: true, .. })),
        "{evs:?}"
    );
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(
        entries.iter().any(|e| matches!(e, CallEntry::Qa { answer, .. }
            if answer == "Начало\n\n(ответ оборван)")),
        "{entries:?}"
    );
}

struct HeldAnswer(Mutex<std::sync::mpsc::Receiver<()>>);
impl HintGenerator for HeldAnswer {
    fn generate(&self, _r: &HintRequest, d: &mut dyn FnMut(&str)) -> Result<String> {
        d("раз");
        let _ = self.0.lock().unwrap().recv_timeout(Duration::from_secs(5));
        Ok("раз".into())
    }
}

#[test]
fn my_words_spoken_while_an_answer_streams_stay_with_it_when_it_is_closed_early() {
    for close_by_done in [true, false] {
        let (release, held) = std::sync::mpsc::channel();
        let r = rig(|d| d.hints = Arc::new(HeldAnswer(Mutex::new(held))));
        r.session.start(opts(false)).unwrap();
        let first = r.session.ask(brief(Some("первый"))).unwrap();
        let t = now_mono_ns() / 1_000_000_000 + 1;
        r.session.inject_stt(ev(Stream::Me, 1, t, t + 1, "мой ответ"));
        if close_by_done {
            r.session.qa_done().unwrap();
        } else {
            r.session.ask(brief(Some("второй"))).unwrap();
        }
        release.send(()).unwrap();
        release.send(()).unwrap();
        r.session.stop().unwrap();
        let entries = r.store.entries.lock().unwrap();
        let qa = entries
            .iter()
            .position(|e| matches!(e, CallEntry::Qa { id, .. } if *id == first));
        let mine = entries.iter().position(|e| {
            matches!(e, CallEntry::MyAnswer { qa_id, text, .. } if *qa_id == first && text == "мой ответ")
        });
        assert!(
            qa.is_some() && mine > qa,
            "done {close_by_done}: {qa:?} {mine:?} {entries:?}"
        );
    }
}

#[test]
fn stored_answers_carry_no_citation_markers() {
    let r = rig(|d| d.hints = Arc::new(StubHints("Ставка 5% [2]. Ещё [1][3] факт.".into())));
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("Какая ставка?"))).unwrap();
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::Qa { answer, .. } if answer == "Ставка 5%. Ещё факт.")));
}

#[test]
fn ask_takes_the_question_from_the_utterance_still_being_spoken() {
    let r = rig(|d| d.hints = Arc::new(StubHints("ok".into())));
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    let mut p = ev(Stream::System, 2, 3, 4, "А что такое EBITDA");
    p.kind = SttKind::Partial;
    r.session.inject_stt(p);
    r.session.ask(brief(None)).unwrap();
    let rec = r.session.qa_records().remove(0);
    assert_eq!(rec.question, "А что такое EBITDA");
    r.session.stop().unwrap();
}

struct SlowHints;
impl HintGenerator for SlowHints {
    fn generate(&self, _r: &HintRequest, d: &mut dyn FnMut(&str)) -> Result<String> {
        d("раз ");
        std::thread::sleep(Duration::from_millis(600));
        d("два");
        Ok("раз два".into())
    }
}

#[test]
fn my_answer_collects_speech_spoken_while_the_hint_is_still_streaming() {
    let r = rig(|d| d.hints = Arc::new(SlowHints));
    r.session.start(opts(false)).unwrap();
    let qa_id = r.session.ask(brief(Some("Что такое EBITDA?"))).unwrap();
    let t = now_mono_ns() / 1_000_000_000 + 1;
    r.session
        .inject_stt(ev(Stream::Me, 1, t, t + 1, "Это операционная прибыль"));
    assert_eq!(
        r.session.my_answer(&qa_id).as_deref(),
        Some("Это операционная прибыль"),
        "collected before the hint is done"
    );
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::MyAnswer { text, .. } if text == "Это операционная прибыль")));
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::Qa { answer, .. } if answer == "раз два")));
}

#[test]
fn s4_echo_is_not_transcribed_journaled_or_collected_as_my_answer() {
    let r = rig(|d| d.hints = Arc::new(StubHints("Подсказка.".into())));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let t = now_mono_ns() / 1_000_000_000;
    r.session.inject_engine_stt(ev(
        Stream::System,
        1,
        t,
        t + 4,
        "Расскажи коротко, чем занимался последние два года?",
    ));
    let qa_id = r.session.ask(brief(None)).unwrap();
    loop {
        if let AppEvent::Llm(LlmEvent::Done { .. }) = rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            break;
        }
    }
    let tt = now_mono_ns() / 1_000_000_000 + 2;
    r.session.inject_engine_stt(ev(
        Stream::Me,
        1,
        tt,
        tt + 4,
        "Расскажи коротко чем занимался последние два года.",
    ));
    r.session.inject_engine_stt(ev(
        Stream::Me,
        2,
        tt + 6,
        tt + 9,
        "Я работал продуктовым менеджером.",
    ));
    assert_eq!(
        r.session.my_answer(&qa_id).as_deref(),
        Some("Я работал продуктовым менеджером.")
    );
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    let me_finals: Vec<_> = entries
        .iter()
        .filter_map(|e| match e {
            CallEntry::Final { event } if event.stream == Stream::Me => Some(event.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(me_finals, vec!["Я работал продуктовым менеджером."]);
}

#[test]
fn a_shown_line_dropped_as_echo_goes_away_and_the_early_send_goes_on() {
    const QUESTION: &str = "Расскажите о себе подробнее.";
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), true);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let mut open = ev(Stream::Me, 1, 0, 1, "Расскажите о");
    open.kind = SttKind::Partial;
    r.session.inject_engine_stt(open);
    r.session.inject_engine_stt(ev(Stream::System, 1, 0, 3, QUESTION));
    r.session.inject_engine_stt(ev(Stream::Me, 1, 0, 3, QUESTION));
    r.session
        .inject_engine_stt(ev(Stream::System, 2, 6, 8, "Почему вы ушли?"));
    wait_for("early send past the dropped line", || {
        h.sent.lock().unwrap().iter().sum::<usize>() == 2
    });
    let shown: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Stt(s) if s.stream == Stream::Me => Some((s.kind, s.text)),
            _ => None,
        })
        .collect();
    assert_eq!(shown.last(), Some(&(SttKind::Final, String::new())));
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(!entries
        .iter()
        .any(|e| matches!(e, CallEntry::Final { event } if event.stream == Stream::Me)));
}

#[test]
fn an_empty_engine_final_removes_the_shown_partial() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let mut open = ev(Stream::Me, 1, 0, 1, "эм");
    open.kind = SttKind::Partial;
    r.session.inject_engine_stt(open);
    r.session.inject_engine_stt(ev(Stream::Me, 1, 0, 2, " \u{FFFD} "));
    r.session.inject_engine_stt(ev(Stream::Me, 2, 3, 4, "  "));
    let lines = r.session.snapshot().transcript;
    assert_eq!(lines.len(), 1);
    assert!(lines[0].is_final && lines[0].text.is_empty());
    let last = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Stt(s) => Some((s.utt, s.kind, s.text)),
            _ => None,
        })
        .last();
    assert_eq!(last, Some((1, SttKind::Final, String::new())));
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(!entries.iter().any(|e| matches!(e, CallEntry::Final { .. })));
}

#[test]
fn an_empty_system_final_keeps_the_heard_words_for_the_echo_guard() {
    const QUESTION: &str = "Расскажите о себе подробнее.";
    let r = rig(|_| {});
    r.session.start(opts(false)).unwrap();
    let mut heard = ev(Stream::System, 1, 0, 3, QUESTION);
    heard.kind = SttKind::Partial;
    r.session.inject_engine_stt(heard);
    r.session.inject_engine_stt(ev(Stream::System, 1, 0, 3, " "));
    r.session.inject_engine_stt(ev(Stream::Me, 1, 0, 3, QUESTION));
    let lines = r.session.snapshot().transcript;
    assert!(lines.iter().all(|l| l.stream != Stream::Me));
    r.session.stop().unwrap();
}

#[test]
fn a_correction_does_not_bring_the_echo_back() {
    const QUESTION: &str = "Расскажите о себе подробнее.";
    let r = correction_rig(|t| t.starts_with("fake").then(|| QUESTION.to_owned()), 10);
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_engine_stt(ev(Stream::System, 900, 0, 100, QUESTION));
    for i in 0..12 {
        r.audio.push_frame(frame(Stream::Me, 1_000 + i));
    }
    r.session.stop().unwrap();
    let texts: Vec<_> = r
        .session
        .snapshot()
        .transcript
        .into_iter()
        .filter(|l| l.stream == Stream::Me)
        .map(|l| l.text)
        .collect();
    assert!(
        !texts.is_empty() && texts.iter().all(|t| t.starts_with("fake")),
        "{texts:?}"
    );
    let entries = r.store.entries.lock().unwrap();
    assert!(entries.iter().any(
        |e| matches!(e, CallEntry::Final { event } if event.stream == Stream::Me && event.text.starts_with("fake"))
    ));
}

#[test]
fn s5_target_lost_and_restored_reach_the_bus_in_the_session_state() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let _ = rx.try_iter().count();
    assert!(r.audio.push_event(lowk_audio::AudioEvent::TargetLost));
    assert!(r.audio.push_event(lowk_audio::AudioEvent::TargetRestored));
    let got: Vec<bool> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some(s.audio_lost),
            _ => None,
        })
        .collect();
    assert_eq!(got, vec![true, false]);
    assert_eq!(r.session.state().phase, SessionPhase::Recording);
    r.session.stop().unwrap();
}

#[test]
fn a_missing_microphone_is_told_once_and_the_call_goes_on() {
    use lowk_audio::AudioEvent::Mic;
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let _ = rx.try_iter().count();
    for issue in [Some(MicIssue::NotFound), Some(MicIssue::NotFound), None] {
        assert!(r.audio.push_event(Mic(issue)));
    }
    let got: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some((s.phase, s.mic_on, s.mic_issue)),
            _ => None,
        })
        .collect();
    let rec = SessionPhase::Recording;
    assert_eq!(
        got,
        vec![(rec, true, Some(MicIssue::NotFound)), (rec, true, None)]
    );
    assert!(r.audio.push_event(Mic(Some(MicIssue::NoPermission))));
    r.session.stop().unwrap();
    assert_eq!(r.session.state().mic_issue, None);
}

#[test]
fn a_system_sound_problem_reaches_the_session_state() {
    use lowk_audio::AudioEvent::System;
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let _ = rx.try_iter().count();
    for issue in [
        Some(SystemIssue::Silent),
        Some(SystemIssue::Silent),
        None,
        Some(SystemIssue::Failed),
    ] {
        assert!(r.audio.push_event(System(issue)));
    }
    let published: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some(s.system_issue),
            _ => None,
        })
        .collect();
    assert_eq!(
        published,
        [Some(SystemIssue::Silent), None, Some(SystemIssue::Failed)]
    );
    r.session.stop().unwrap();
    assert_eq!(r.session.state().system_issue, None);
}

#[test]
fn a_lecture_starts_with_the_microphone_off() {
    let r = rig(|_| {});
    let start = |scenario| {
        r.session
            .start(StartOpts {
                scenario: Some(scenario),
                ..opts(false)
            })
            .unwrap();
        let on = r.session.state().mic_on;
        r.session.stop().unwrap();
        on
    };
    assert!(!start(Scenario::Listen));
    assert!(start(Scenario::Assist));
}

const LOST_UNIT: Duration = Duration::from_millis(500);

fn lost_rig(minutes: u32) -> Rig {
    rig(|d| {
        d.lost_stop_unit = LOST_UNIT;
        let mut s = d.settings.get();
        s.audio.stop_after_lost_min = minutes;
        d.settings = Arc::new(MemSettingsStore::new(s));
    })
}

fn lose(r: &Rig) {
    assert!(r.audio.push_event(lowk_audio::AudioEvent::TargetLost));
}

fn wait_idle(r: &Rig) {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while r.session.state().phase != SessionPhase::Idle {
        assert!(std::time::Instant::now() < until, "the call was not stopped");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_lost_app_and_silence_stop_and_save_the_call_once() {
    let r = lost_rig(1);
    r.session.start(opts(false)).unwrap();
    lose(&r);
    wait_idle(&r);
    let st = r.session.state();
    assert_eq!((st.auto_stop, st.audio_lost), (Some(AutoStop::Saved), false));
    assert_eq!(*r.store.finished.lock().unwrap(), 1);
    assert_eq!(r.audio.stops(), 1);
    assert_eq!(r.session.stop().unwrap_err().code, ErrorCode::SessionIdle);

    r.session.start(opts(false)).unwrap();
    let st = r.session.state();
    assert_eq!((st.auto_stop, st.audio_lost), (None, false));
    lose(&r);
    r.session.stop().unwrap();
    assert_eq!(r.session.state().auto_stop, None);
    r.session.start(opts(false)).unwrap();
    assert!(!r.session.state().audio_lost);
    r.session.stop().unwrap();
}

#[test]
fn the_returning_app_or_a_zero_setting_keeps_recording() {
    for (minutes, returns) in [(1, true), (0, false)] {
        let r = lost_rig(minutes);
        r.session.start(opts(false)).unwrap();
        lose(&r);
        if returns {
            assert!(r.audio.push_event(lowk_audio::AudioEvent::TargetRestored));
        }
        std::thread::sleep(LOST_UNIT * 3);
        assert_eq!(r.session.state().phase, SessionPhase::Recording, "{minutes}");
        r.session.stop().unwrap();
    }
}

#[test]
fn speech_on_either_stream_restarts_the_timer() {
    let r = lost_rig(1);
    r.session.start(opts(false)).unwrap();
    lose(&r);
    for utt in 1..=8 {
        std::thread::sleep(LOST_UNIT / 5);
        let stream = if utt % 2 == 0 { Stream::Me } else { Stream::System };
        let t = now_mono_ns() / 1_000_000_000 + utt * 10;
        r.session.inject_stt(ev(stream, utt, t, t + 1, "ещё говорим"));
    }
    assert_eq!(r.session.state().phase, SessionPhase::Recording);
    wait_idle(&r);
    assert_eq!(r.session.state().auto_stop, Some(AutoStop::Saved));
}

#[test]
fn a_manual_stop_at_the_same_moment_stops_once() {
    for early_ms in [0, 30, 60, 90] {
        let r = lost_rig(1);
        r.session.start(opts(false)).unwrap();
        lose(&r);
        std::thread::sleep(LOST_UNIT - Duration::from_millis(early_ms));
        if let Err(e) = r.session.stop() {
            assert!(matches!(e.code, ErrorCode::SessionIdle | ErrorCode::SessionBusy));
        }
        wait_idle(&r);
        assert_eq!(*r.store.finished.lock().unwrap(), 1);
        assert_eq!(r.audio.stops(), 1);
    }
}

#[test]
fn call_languages_follow_the_pick_and_the_engine() {
    let start_with = |langs: Option<Vec<&str>>| {
        let r = rig(|_| {});
        let mut o = opts(false);
        o.languages = langs.map(|v| v.into_iter().map(String::from).collect());
        r.session.start(o).unwrap();
        let l = r.store.calls.lock().unwrap()[0].languages.clone();
        r.session.stop().unwrap();
        l
    };
    assert_eq!(start_with(None), vec!["ru", "en"]);
    assert_eq!(start_with(Some(vec!["en"])), vec!["en"]);
    assert_eq!(start_with(Some(vec!["ru"])), vec!["ru"]);
    assert_eq!(start_with(Some(vec!["pl", "en"])), vec!["en"]);
    assert_eq!(start_with(Some(vec!["pl"])), vec!["ru", "en"]);
    assert_eq!(start_with(Some(vec!["EN-us", "en"])), vec!["en"]);
}

#[test]
fn remembered_languages_apply_without_an_explicit_pick() {
    let mut s = Settings::default();
    s.stt.last_languages = vec!["en".into()];
    let r = rig(|d| d.settings = Arc::new(MemSettingsStore::new(s)));
    r.session.start(opts(false)).unwrap();
    assert_eq!(r.store.calls.lock().unwrap()[0].languages, vec!["en"]);
    r.session.stop().unwrap();
}

#[derive(Default)]
struct SpyRetriever {
    queries: Mutex<Vec<RetrievalQuery>>,
}
impl Retriever for SpyRetriever {
    fn retrieve(&self, q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        self.queries.lock().unwrap().push(q.clone());
        lowk_types::test_support::FakeRetriever.retrieve(q)
    }
    fn retrieve_pack(&self, q: &RetrievalQuery) -> Result<ContextPack> {
        self.queries.lock().unwrap().push(q.clone());
        lowk_types::test_support::FakeRetriever.retrieve_pack(q)
    }
}
struct SpyHandle(Arc<SpyRetriever>);
impl Retriever for SpyHandle {
    fn retrieve(&self, q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        self.0.retrieve(q)
    }
    fn retrieve_pack(&self, q: &RetrievalQuery) -> Result<ContextPack> {
        self.0.retrieve_pack(q)
    }
}

struct SeenHints {
    seen: Mutex<Vec<HintRequest>>,
    refuse: Option<ErrorCode>,
    cloud: bool,
}
impl HintGenerator for SeenHints {
    fn sent_ids(&self, _: &FolderRef, _: bool, _: Option<Ulid>, _: bool, _: bool) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .flat_map(|r| {
                let p = &r.pack;
                p.instructions.iter().chain(&p.pinned).chain(&p.relevant)
            })
            .map(|c| c.id.clone())
            .collect()
    }
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        unreachable!("the session uses generate_ex")
    }
    fn preflight(&self, _f: &FolderRef) -> Result<Preflight> {
        match self.refuse {
            Some(c) => Err(AppError::new(c)),
            None => Ok(Preflight {
                cloud: self.cloud,
                folder_allows_cloud: self.cloud,
            }),
        }
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        self.seen.lock().unwrap().push(req.clone());
        let mut srcs = vec![];
        let mut cites = req.cite_docs.clone();
        for c in req
            .pack
            .instructions
            .iter()
            .chain(&req.pack.pinned)
            .chain(&req.pack.relevant)
        {
            let key = (c.source_ref.kind, c.source_ref.id);
            if !cites.contains(&key) {
                cites.push(key);
            }
            srcs.push(c.source_ref.clone());
        }
        on_sources(srcs, req.pack.withheld, req.pack.unsearched);
        on_delta("ответ");
        Ok(HintOutcome {
            answer: "ответ".into(),
            cite_docs: cites,
            ..HintOutcome::default()
        })
    }
}

fn user_folder_opts() -> StartOpts {
    StartOpts {
        scenario: None,
        folder: Some(FolderRef::User(Ulid::from_parts(5, 5))),
        ..opts(false)
    }
}

fn wait_llm_end(rx: &Receiver<AppEvent>) -> Vec<LlmEvent> {
    let mut seen = vec![];
    loop {
        if let AppEvent::Llm(e) = rx.recv_timeout(Duration::from_secs(5)).expect("llm end") {
            let end = matches!(e, LlmEvent::Done { .. } | LlmEvent::Error { .. });
            seen.push(e);
            if end {
                return seen;
            }
        }
    }
}

#[test]
fn ask_uses_the_retrieval_pack_and_emits_sources_before_the_first_delta() {
    let spy = Arc::new(SpyRetriever::default());
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: None,
        cloud: true,
    });
    let (s2, h2) = (spy.clone(), hints.clone());
    let r = rig(move |d| {
        d.retriever = Arc::new(SpyHandle(s2));
        d.hints = h2;
    });
    let rx = r.session.subscribe();
    r.session.start(user_folder_opts()).unwrap();
    r.session.ask(brief(Some("Что такое EBITDA?"))).unwrap();
    let evs = wait_llm_end(&rx);
    let kinds: Vec<&str> = evs
        .iter()
        .map(|e| match e {
            LlmEvent::Start { .. } => "start",
            LlmEvent::Sources { .. } => "sources",
            LlmEvent::Meta { .. } => "meta",
            LlmEvent::Delta { .. } => "delta",
            LlmEvent::Done { .. } => "done",
            LlmEvent::Error { .. } => "error",
        })
        .collect();
    assert_eq!(kinds, ["start", "meta", "sources", "delta", "done"]);
    let LlmEvent::Sources { sources, .. } = &evs[2] else {
        unreachable!()
    };
    assert_eq!(sources.len(), 3, "instructions, pinned doc, relevant doc");
    let q1 = spy.queries.lock().unwrap()[0].clone();
    assert!(q1.include_folder_context && q1.include_previous_calls && q1.cloud_provider);
    assert_eq!(q1.scope.folder, Some(Ulid::from_parts(5, 5)));
    assert_eq!(q1.scope.call, r.session.state().call);
    assert!(q1.exclude.is_empty());
    r.session.ask(brief(Some("А ARR?"))).unwrap();
    wait_llm_end(&rx);
    let q2 = spy.queries.lock().unwrap()[1].clone();
    assert!(q2.include_folder_context, "the folder is asked for every time");
    assert_eq!(q2.exclude.len(), 3);
    assert!(!hints.seen.lock().unwrap()[1].first_turn);
    r.session.stop().unwrap();
}

struct BrokenSearch;
impl Retriever for BrokenSearch {
    fn retrieve(&self, _q: &RetrievalQuery) -> Result<Vec<ContextChunk>> {
        Err(AppError::new(ErrorCode::Io).with_detail("the index is busy"))
    }
}

#[test]
fn a_failed_file_search_is_told_with_the_answer_only_where_files_were_wanted() {
    let ask = |folder: StartOpts, template: &str| {
        let r = rig(|d| {
            d.retriever = Arc::new(BrokenSearch);
            d.hints = Arc::new(SeenHints {
                seen: Mutex::new(vec![]),
                refuse: None,
                cloud: true,
            });
        });
        let rx = r.session.subscribe();
        r.session.start(folder).unwrap();
        r.session
            .ask(AskRequest {
                template_id: template.into(),
                ..brief(Some("Какая ставка?"))
            })
            .unwrap();
        let told = wait_llm_end(&rx)
            .into_iter()
            .find_map(|e| match e {
                LlmEvent::Sources { unsearched, .. } => Some(unsearched),
                _ => None,
            })
            .unwrap();
        r.session.stop().unwrap();
        told
    };
    assert!(ask(user_folder_opts(), TEMPLATE_BRIEF));
    assert!(!ask(user_folder_opts(), TEMPLATE_RECAP));
    assert!(!ask(opts(false), TEMPLATE_BRIEF));
}

#[test]
fn the_file_search_gets_the_whole_question_said_in_several_lines_and_the_shown_one_stays() {
    let spy = Arc::new(SpyRetriever::default());
    let s2 = spy.clone();
    let r = rig(move |d| {
        d.retriever = Arc::new(SpyHandle(s2));
        d.hints = Arc::new(SeenHints {
            seen: Mutex::new(vec![]),
            refuse: None,
            cloud: true,
        });
    });
    let rx = r.session.subscribe();
    r.session.start(user_folder_opts()).unwrap();
    let say = |stream, utt, start, text: &str| {
        r.session.inject_stt(ev(stream, utt, start, start + 2, text));
    };
    say(Stream::System, 1, 1, "Давайте про погоду.");
    say(Stream::System, 2, 100, "Расскажите про тариф Альфа.");
    say(Stream::Me, 3, 103, "Да, слушаю.");
    say(Stream::System, 4, 106, "И сколько");
    say(Stream::System, 5, 109, "он стоит?");
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    assert_eq!(
        spy.queries.lock().unwrap()[0].text,
        "Расскажите про тариф Альфа. И сколько он стоит?"
    );
    let long = "слово ".repeat(100);
    say(Stream::System, 6, 112, &long);
    say(Stream::System, 7, 115, "А гарантия?");
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    assert_eq!(spy.queries.lock().unwrap()[1].text, "А гарантия?");
    r.session.stop().unwrap();
    assert!(r
        .store
        .entries
        .lock()
        .unwrap()
        .iter()
        .any(|e| matches!(e, CallEntry::Qa { question, .. } if question == "он стоит?")));
}

#[test]
fn citation_numbering_persists_across_asks_and_resets_per_call() {
    let spy = Arc::new(SpyRetriever::default());
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: None,
        cloud: true,
    });
    let (s2, h2) = (spy.clone(), hints.clone());
    let r = rig(move |d| {
        d.retriever = Arc::new(SpyHandle(s2));
        d.hints = h2;
    });
    r.session.start(user_folder_opts()).unwrap();
    let rx = r.session.subscribe();
    r.session.ask(brief(Some("Что такое EBITDA?"))).unwrap();
    wait_llm_end(&rx);
    r.session.ask(brief(Some("А ARR?"))).unwrap();
    wait_llm_end(&rx);
    let seen = hints.seen.lock().unwrap().clone();
    assert!(seen[0].cite_docs.is_empty(), "first ask starts unnumbered");
    assert_eq!(
        seen[1].cite_docs.len(),
        3,
        "instructions, pinned doc, relevant doc"
    );
    r.session.stop().unwrap();
    r.session.start(user_folder_opts()).unwrap();
    r.session.ask(brief(Some("Снова"))).unwrap();
    wait_llm_end(&rx);
    assert!(
        hints.seen.lock().unwrap()[2].cite_docs.is_empty(),
        "new call: numbering reset"
    );
    r.session.stop().unwrap();
}

#[test]
fn refused_ask_retrieves_and_sends_nothing() {
    let spy = Arc::new(SpyRetriever::default());
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: Some(ErrorCode::LocalOnlyBlocked),
        cloud: true,
    });
    let (s2, h2) = (spy.clone(), hints.clone());
    let r = rig(move |d| {
        d.retriever = Arc::new(SpyHandle(s2));
        d.hints = h2;
    });
    let rx = r.session.subscribe();
    r.session.start(user_folder_opts()).unwrap();
    r.session.ask(brief(Some("секрет?"))).unwrap();
    let evs = wait_llm_end(&rx);
    assert!(matches!(&evs[1], LlmEvent::Error { error, .. } if error.code == ErrorCode::LocalOnlyBlocked));
    assert!(
        spy.queries.lock().unwrap().is_empty(),
        "no retrieval for a refused ask"
    );
    assert!(hints.seen.lock().unwrap().is_empty(), "the generator never ran");
    assert!(r.session.qa_records().is_empty());
    r.session.stop().unwrap();
}

fn marker_texts(r: &Rig) -> Vec<String> {
    r.store
        .entries
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CallEntry::Marker { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn finals_of(r: &Rig, stream: Stream) -> usize {
    r.store
        .entries
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, CallEntry::Final { event } if event.stream == stream))
        .count()
}

#[test]
fn mic_off_drops_me_frames_keeps_system_and_writes_markers() {
    let r = rig(|_| {});
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    assert!(r.session.state().mic_on, "default: the microphone records");
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::Me, 1_000 + i));
    }
    r.session.set_mic_enabled(false).unwrap();
    assert!(!r.session.state().mic_on);
    let transcript_len = r.session.snapshot().transcript.len();
    for i in 0..40 {
        r.audio.push_frame(frame(Stream::Me, 2_000 + i));
    }
    assert_eq!(
        r.session.snapshot().transcript.len(),
        transcript_len,
        "no new Me line while muted"
    );
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::System, 3_000 + i));
    }
    assert!(r.audio.is_capturing(), "system-audio capture is not torn down");
    assert_eq!(
        r.session.snapshot().transcript.len(),
        transcript_len + 1,
        "System keeps transcribing"
    );
    r.session.set_mic_enabled(false).unwrap();
    r.session.set_mic_enabled(true).unwrap();
    assert!(r.session.state().mic_on);
    r.session.stop().unwrap();

    assert_eq!(
        marker_texts(&r),
        vec![
            "Сценарий: Мне нужна помощь",
            "Микрофон выключен",
            "Микрофон включён"
        ]
    );
    assert_eq!(
        finals_of(&r, Stream::Me),
        1,
        "only the speech before the mute is journaled"
    );
    assert_eq!(finals_of(&r, Stream::System), 1);
    let states: Vec<bool> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some(s.mic_on),
            _ => None,
        })
        .collect();
    assert!(states.contains(&false) && states.last() == Some(&true));
}

#[test]
fn mic_marker_follows_the_ui_language() {
    let r = rig(|d| {
        let mut s = Settings::default();
        s.ui.language = UiLanguage::En;
        d.settings = Arc::new(MemSettingsStore::new(s));
    });
    r.session.start(opts(false)).unwrap();
    r.session.set_mic_enabled(false).unwrap();
    r.session.set_mic_enabled(true).unwrap();
    r.session.stop().unwrap();
    assert_eq!(
        marker_texts(&r),
        vec!["Сценарий: Мне нужна помощь", "Microphone off", "Microphone on"]
    );
}

#[test]
fn mic_toggle_outside_a_recording_is_refused() {
    let r = rig(|_| {});
    assert_eq!(
        r.session.set_mic_enabled(false).unwrap_err().code,
        ErrorCode::SessionIdle
    );
}

#[test]
fn new_call_mic_follows_folder_preset_and_global_default() {
    let folder = FolderRef::User(Ulid::from_parts(7, 7));
    let (on, off) = (MicMode::On, MicMode::Off);
    let cases = [
        (MicPreset::Inherit, on, true),
        (MicPreset::Inherit, off, false),
        (MicPreset::On, off, true),
        (MicPreset::Off, on, false),
        (MicPreset::Auto, off, true),
        (MicPreset::Inherit, MicMode::Auto, true),
    ];
    for (preset, global, want) in cases {
        let r = rig(|d| {
            d.folder_mic = Arc::new(move |_| preset);
            let mut s = Settings::default();
            s.audio.record_mic = global;
            d.settings = Arc::new(MemSettingsStore::new(s));
        });
        r.session
            .start(StartOpts {
                scenario: None,
                folder: Some(folder.clone()),
                ..opts(false)
            })
            .unwrap();
        assert_eq!(r.session.state().mic_on, want, "{preset:?} / global {global:?}");
        for i in 0..25 {
            r.audio.push_frame(frame(Stream::Me, 1_000 + i));
        }
        assert_eq!(
            r.session.snapshot().transcript.len(),
            usize::from(want),
            "{preset:?} / global {global:?}"
        );
        r.session.stop().unwrap();
        assert!(
            marker_texts(&r).is_empty(),
            "the preset start is not a toggle: no marker"
        );
    }
}

#[test]
fn call_starting_with_mic_off_never_opens_the_mic_source() {
    let r = rig(|d| {
        d.folder_mic = Arc::new(|_| MicPreset::Off);
    });
    r.session.start(opts(false)).unwrap();
    assert!(r.audio.is_capturing(), "the system stream is started");
    assert_eq!(r.audio.mic_opens(), 0, "mic source never opened");
    assert!(!r.audio.mic_open());
    r.session.stop().unwrap();
    assert_eq!((r.audio.mic_opens(), r.audio.mic_closes()), (0, 0));
}

#[test]
fn global_mic_off_never_opens_the_mic_source() {
    let r = rig(|d| {
        let mut s = Settings::default();
        s.audio.record_mic = MicMode::Off;
        d.settings = Arc::new(MemSettingsStore::new(s));
    });
    r.session.start(opts(false)).unwrap();
    assert_eq!(r.audio.mic_opens(), 0);
    r.session.stop().unwrap();
    assert_eq!(r.audio.mic_opens(), 0);
}

#[test]
fn toggle_off_closes_the_source_and_toggle_on_reopens_it() {
    let r = rig(|_| {});
    r.session.start(opts(false)).unwrap();
    assert_eq!(
        (r.audio.mic_open(), r.audio.mic_opens(), r.audio.mic_closes()),
        (true, 1, 0)
    );
    r.session.set_mic_enabled(false).unwrap();
    assert_eq!(
        (r.audio.mic_open(), r.audio.mic_opens(), r.audio.mic_closes()),
        (false, 1, 1)
    );
    r.session.set_mic_enabled(false).unwrap();
    assert_eq!(r.audio.mic_closes(), 1);
    r.session.set_mic_enabled(true).unwrap();
    assert_eq!(
        (r.audio.mic_open(), r.audio.mic_opens(), r.audio.mic_closes()),
        (true, 2, 1)
    );
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::Me, 5_000 + i));
    }
    r.session.stop().unwrap();
    assert_eq!(finals_of(&r, Stream::Me), 1);
    assert!(!r.audio.mic_open(), "stop releases the source");
    assert_eq!(r.audio.mic_closes(), 2);
}

#[test]
fn mic_started_off_can_be_switched_on_later() {
    let r = rig(|d| {
        d.folder_mic = Arc::new(|_| MicPreset::Off);
    });
    r.session.start(opts(false)).unwrap();
    r.session.set_mic_enabled(true).unwrap();
    assert_eq!((r.audio.mic_open(), r.audio.mic_opens()), (true, 1));
    r.session.stop().unwrap();
    assert!(!r.audio.mic_open());
}

#[test]
fn system_frames_stay_continuous_across_mic_toggles_and_me_is_flushed() {
    let r = rig(|_| {});
    r.session.start(opts(false)).unwrap();
    for i in 0..10 {
        r.audio.push_frame(frame(Stream::Me, 1_000 + i));
    }
    let mut sys_pushed = 0;
    for round in 0..3u64 {
        for i in 0..5 {
            assert!(r
                .audio
                .push_frame(frame(Stream::System, 10_000 + round * 100 + i)));
            sys_pushed += 1;
        }
        r.session.set_mic_enabled(round % 2 == 1).unwrap();
        for i in 0..5 {
            assert!(r
                .audio
                .push_frame(frame(Stream::System, 10_050 + round * 100 + i)));
            sys_pushed += 1;
        }
    }
    assert!(
        r.audio.is_capturing(),
        "no capture restart: one start, system stream uninterrupted"
    );
    assert_eq!(r.audio.starts(), 1);
    assert_eq!(sys_pushed, 30);
    r.session.stop().unwrap();
    assert!(
        finals_of(&r, Stream::Me) >= 1,
        "the Me utterance was flushed at toggle-off"
    );
}

#[test]
fn keep_audio_taps_exactly_the_frames_the_engines_get() {
    for keep in [false, true] {
        let r = rig(|d| {
            let mut s = Settings::default();
            s.audio.keep_audio = keep;
            d.settings = Arc::new(MemSettingsStore::new(s));
        });
        r.session.start(opts(false)).unwrap();
        r.audio.push_frame(frame(Stream::Me, 1_000));
        r.audio.push_frame(frame(Stream::System, 2_000));
        r.session.set_mic_enabled(false).unwrap();
        r.audio.push_frame(frame(Stream::Me, 3_000));
        r.audio.push_frame(frame(Stream::System, 4_000));
        r.session.pause().unwrap();
        r.audio.push_frame(frame(Stream::System, 5_000));
        r.session.stop().unwrap();
        let kept = r.store.kept_frames.lock().unwrap().clone();
        if keep {
            assert_eq!(
                kept,
                [
                    (Stream::Me, 1_000),
                    (Stream::System, 2_000),
                    (Stream::System, 4_000)
                ]
            );
        } else {
            assert!(kept.is_empty(), "audio is only kept when the setting is on");
        }
    }
}

#[derive(Default)]
struct FakeShots {
    q: Mutex<Vec<QueuedImage>>,
    grab: Mutex<Vec<QueuedImage>>,
}
fn img(id: u64) -> QueuedImage {
    QueuedImage {
        id,
        index: 0,
        primary: true,
        width: 4,
        height: 4,
        png: Arc::new(vec![1, 2, 3]),
        send: SentImage {
            id,
            ext: "png",
            bytes: Arc::new(vec![1, 2, 3]),
            width: 4,
            height: 4,
        },
    }
}
impl ShotSource for FakeShots {
    fn peek(&self) -> Vec<QueuedImage> {
        self.q.lock().unwrap().clone()
    }
    fn capture_if_empty(&self) -> Vec<QueuedImage> {
        self.grab.lock().unwrap().clone()
    }
    fn consume(&self, ids: &[u64]) {
        self.q.lock().unwrap().retain(|i| !ids.contains(&i.id));
    }
    fn clear(&self) {
        self.q.lock().unwrap().clear();
    }
}

struct ImgHints {
    seen: Mutex<Vec<(usize, bool)>>,
    fail: bool,
}
impl HintGenerator for ImgHints {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        unreachable!()
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        on_sources: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        self.seen
            .lock()
            .unwrap()
            .push((req.images.len(), req.vision_template));
        if self.fail {
            return Err(AppError::new(ErrorCode::ImageTooLarge));
        }
        on_sources(vec![], 0, false);
        on_delta("ответ");
        Ok(HintOutcome {
            answer: "ответ".into(),
            images: req
                .images
                .iter()
                .map(|i| SentImage {
                    id: i.id,
                    ext: "jpg",
                    bytes: Arc::new(vec![9; 10]),
                    width: 4,
                    height: 4,
                })
                .collect(),
            ..HintOutcome::default()
        })
    }
}

fn shot_rig(fail: bool) -> (Rig, Arc<FakeShots>, Arc<ImgHints>) {
    let shots = Arc::new(FakeShots::default());
    let hints = Arc::new(ImgHints {
        seen: Mutex::new(vec![]),
        fail,
    });
    shots.q.lock().unwrap().extend([img(1), img(2)]);
    let (s2, h2) = (shots.clone(), hints.clone());
    let r = rig(move |d| {
        d.shots = s2;
        d.hints = h2;
    });
    (r, shots, hints)
}

#[test]
fn a_recap_leaves_the_queued_screenshots_for_the_next_ask() {
    let (r, shots, hints) = shot_rig(false);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session
        .ask(AskRequest {
            template_id: TEMPLATE_RECAP.into(),
            typed_text: None,
        })
        .unwrap();
    wait_llm_end(&rx);
    assert_eq!(shots.q.lock().unwrap().len(), 2, "the recap used them up");
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    r.session.stop().unwrap();
    assert_eq!(hints.seen.lock().unwrap()[1].0, 2);
    assert!(shots.q.lock().unwrap().is_empty());
}

#[test]
fn ask_sends_the_queue_clears_it_on_success_and_records_the_images() {
    let (r, shots, hints) = shot_rig(false);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("что на слайде?"))).unwrap();
    let evs = wait_llm_end(&rx);
    assert!(
        evs.iter().any(|e| matches!(e, LlmEvent::Meta { images: 2, .. })),
        "{evs:?}"
    );
    assert_eq!(hints.seen.lock().unwrap()[0].0, 2);
    assert!(
        shots.q.lock().unwrap().is_empty(),
        "queue cleared after a successful send"
    );
    let entries = r.store.entries.lock().unwrap().clone();
    let imgs: Vec<_> = entries
        .iter()
        .filter_map(|e| match e {
            CallEntry::Image {
                rel_path,
                source,
                caption,
                ..
            } => Some((rel_path.clone(), source.clone(), caption.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(imgs.len(), 2);
    let qa_id = entries
        .iter()
        .find_map(|e| match e {
            CallEntry::Qa { id, .. } => Some(id.to_string()),
            _ => None,
        })
        .unwrap();
    assert!(imgs.iter().all(|(p, s, c)| p.starts_with("mem.assets/")
        && *s == format!("ask:{qa_id}")
        && c == "что на слайде?"));
    assert_eq!(r.store.images.lock().unwrap().len(), 2);
    r.session.stop().unwrap();
}

#[test]
fn failed_ask_keeps_the_queue_and_records_nothing() {
    let (r, shots, _h) = shot_rig(true);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("?"))).unwrap();
    let evs = wait_llm_end(&rx);
    assert!(
        matches!(evs.last(), Some(LlmEvent::Error { error, .. }) if error.code == ErrorCode::ImageTooLarge)
    );
    assert_eq!(shots.q.lock().unwrap().len(), 2, "queue kept after a failure");
    assert!(!r
        .store
        .entries
        .lock()
        .unwrap()
        .iter()
        .any(|e| matches!(e, CallEntry::Image { .. })));
    r.session.stop().unwrap();
}

#[test]
fn stopping_the_session_empties_the_queue() {
    let (r, shots, _h) = shot_rig(false);
    r.session.start(opts(false)).unwrap();
    assert_eq!(shots.q.lock().unwrap().len(), 2);
    r.session.stop().unwrap();
    assert!(
        shots.q.lock().unwrap().is_empty(),
        "nothing leaks into the next call"
    );
}

#[test]
fn vision_template_with_an_empty_queue_grabs_the_screen() {
    let shots = Arc::new(FakeShots::default());
    shots.grab.lock().unwrap().push(img(7));
    let hints = Arc::new(ImgHints {
        seen: Mutex::new(vec![]),
        fail: false,
    });
    let mut st = Settings::default();
    st.templates.push(Template {
        id: "look".into(),
        names: LocalizedName {
            ru: "Смотри".into(),
            en: "Look".into(),
        },
        instruction: "Look".into(),
        needs_my_answer: false,
        vision: true,
        reasoning: None,
    });
    let (s2, h2) = (shots.clone(), hints.clone());
    let r = rig(move |d| {
        d.shots = s2;
        d.hints = h2;
        d.settings = Arc::new(MemSettingsStore::new(st));
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("a"))).unwrap();
    wait_llm_end(&rx);
    r.session
        .ask(AskRequest {
            template_id: "look".into(),
            typed_text: Some("b".into()),
        })
        .unwrap();
    wait_llm_end(&rx);
    assert_eq!(*hints.seen.lock().unwrap(), vec![(0, false), (1, true)]);
    r.session.stop().unwrap();
}

use lowk_audio::mic_use::FakeMicUseProbe;

fn auto_opts() -> StartOpts {
    StartOpts {
        scenario: None,
        system: Some(Target::App("us.zoom.xos".into())),
        ..opts(false)
    }
}

fn auto_rig(probe: &FakeMicUseProbe) -> Rig {
    let probe = probe.clone();
    rig(move |d| {
        d.folder_mic = Arc::new(|_| MicPreset::Auto);
        d.mic_probe = Arc::new(probe);
        d.mic_auto = crate::deps::MicAutoCfg {
            poll_ms: 5,
            on_after_ms: 30,
            off_after_ms: 90,
        };
    })
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn auto_opens_and_closes_the_mic_with_the_call_app_and_writes_markers() {
    let probe = FakeMicUseProbe::new(false);
    let r = auto_rig(&probe);
    r.session.start(auto_opts()).unwrap();
    let st = r.session.state();
    assert_eq!(st.mic_mode, MicMode::Auto);
    assert!(!st.mic_on && !st.mic_auto_unsupported, "auto starts closed");
    assert_eq!(
        r.audio.mic_opens(),
        0,
        "the mic is never opened while the app does not hold it"
    );
    probe.set(Some(true));
    wait_for("mic on", || r.audio.mic_open());
    assert!(r.session.state().mic_on);
    probe.set(None);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(r.audio.mic_open());
    probe.set(Some(false));
    wait_for("mic off", || !r.audio.mic_open());
    assert!(!r.session.state().mic_on);
    assert_eq!((r.audio.mic_opens(), r.audio.mic_closes()), (1, 1));
    r.session.stop().unwrap();
    assert_eq!(marker_texts(&r), vec!["Микрофон включён", "Микрофон выключен"]);
}

#[test]
fn auto_ignores_blips_shorter_than_the_hysteresis() {
    let probe = FakeMicUseProbe::new(false);
    let r = rig({
        let probe = probe.clone();
        move |d| {
            d.folder_mic = Arc::new(|_| MicPreset::Auto);
            d.mic_probe = Arc::new(probe);
            d.mic_auto = crate::deps::MicAutoCfg {
                poll_ms: 5,
                on_after_ms: 1_000,
                off_after_ms: 90,
            };
        }
    });
    r.session.start(auto_opts()).unwrap();
    probe.set(Some(true));
    std::thread::sleep(std::time::Duration::from_millis(10));
    probe.set(Some(false));
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(
        r.audio.mic_opens(),
        0,
        "a blip shorter than the on delay does nothing"
    );
    r.session.stop().unwrap();
    assert!(marker_texts(&r).is_empty());
}

#[test]
fn auto_without_detection_or_with_whole_system_behaves_like_on() {
    let probe = FakeMicUseProbe::new(false);
    let r = auto_rig(&probe);
    r.session.start(opts(false)).unwrap();
    let st = r.session.state();
    assert!(st.mic_on && st.mic_auto_unsupported && st.mic_mode == MicMode::Auto);
    assert!(r.audio.mic_open());
    r.session.stop().unwrap();
    let r = rig(|d| d.folder_mic = Arc::new(|_| MicPreset::Auto));
    r.session.start(auto_opts()).unwrap();
    let st = r.session.state();
    assert!(st.mic_on && st.mic_auto_unsupported);
    r.session.stop().unwrap();
}

#[test]
fn manual_choice_leaves_auto_and_auto_can_be_chosen_mid_call() {
    let probe = FakeMicUseProbe::new(false);
    let r = rig({
        let probe = probe.clone();
        move |d| {
            d.mic_probe = Arc::new(probe);
            d.mic_auto = crate::deps::MicAutoCfg {
                poll_ms: 5,
                on_after_ms: 30,
                off_after_ms: 90,
            };
        }
    });
    r.session.start(auto_opts()).unwrap();
    assert_eq!(r.session.state().mic_mode, MicMode::On);
    r.session.set_mic_mode(MicMode::Auto).unwrap();
    assert_eq!(r.session.state().mic_mode, MicMode::Auto);
    wait_for("closes", || !r.audio.mic_open());
    r.session.set_mic_enabled(true).unwrap();
    assert_eq!(r.session.state().mic_mode, MicMode::On);
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert!(r.audio.mic_open() && r.session.state().mic_on);
    r.session.stop().unwrap();
    assert_eq!(marker_texts(&r), vec!["Микрофон выключен", "Микрофон включён"]);
}

#[test]
fn image_ask_without_question_text_still_writes_the_qa() {
    let (r, _shots, _h) = shot_rig(false);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    let entries = r.store.entries.lock().unwrap().clone();
    let qa = entries
        .iter()
        .find_map(|e| match e {
            CallEntry::Qa { id, question, .. } => Some((id.to_string(), question.clone())),
            _ => None,
        })
        .expect("the Q&A of the image Ask is journalled");
    assert_eq!(qa.1, "(скриншот)");
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::Image { source, caption, .. } if *source == format!("ask:{}", qa.0) && caption == "(скриншот)")));
    r.session.stop().unwrap();
}

struct SlowStop {
    inner: lowk_stt::FakeEngine,
    gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    sink: Option<Arc<dyn SttSink>>,
}

struct OpenGate(Arc<(Mutex<bool>, std::sync::Condvar)>);
impl Drop for OpenGate {
    fn drop(&mut self) {
        *self.0 .0.lock().unwrap() = true;
        self.0 .1.notify_all();
    }
}
const TAIL_FINAL: &str = "хвостовая реплика после нажатия Завершить";
impl lowk_stt::SttEngine for SlowStop {
    fn descriptor(&self) -> &EngineDescriptor {
        self.inner.descriptor()
    }
    fn start(&mut self, cfg: &lowk_stt::SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.sink = Some(sink.clone());
        self.inner.start(cfg, sink)
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        self.inner.push(frame)
    }
    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
    fn stop(&mut self) -> Result<()> {
        {
            let (m, cv) = &*self.gate;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        }
        if let Some(s) = &self.sink {
            s.emit(ev(Stream::Me, 99, 5, 6, TAIL_FINAL));
        }
        self.inner.stop()
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
}
struct SlowStopFactory(Arc<(Mutex<bool>, std::sync::Condvar)>);
impl lowk_stt::SttEngineFactory for SlowStopFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        Ok(Box::new(SlowStop {
            inner: lowk_stt::FakeEngine::new(stream),
            gate: self.0.clone(),
            sink: None,
        }))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

#[test]
fn stopping_is_announced_before_a_slow_stt_worker_finishes_and_nothing_is_lost() {
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let g2 = gate.clone();
    let _open = OpenGate(gate.clone());
    let r = rig(move |d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(SlowStopFactory(g2)));
        d.stt = Arc::new(reg);
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    for i in 0..3 {
        r.audio.push_frame(frame(Stream::Me, i * 20_000_000));
    }
    let _ = phases(&rx);
    std::thread::scope(|sc| {
        let stopper = sc.spawn(|| r.session.stop());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut seen = vec![];
        while !seen.contains(&SessionPhase::Stopping) {
            assert!(
                std::time::Instant::now() < deadline,
                "Stopping never announced: {seen:?}"
            );
            seen.extend(phases(&rx));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!stopper.is_finished(), "finalization must still be running");
        assert_eq!(r.session.state().phase, SessionPhase::Stopping);
        assert!(!seen.contains(&SessionPhase::Idle));
        drop(OpenGate(gate.clone()));
        stopper.join().unwrap().unwrap();
    });
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
    assert_eq!(*r.store.finished.lock().unwrap(), 1, "the call file was written");
    let saved = r.store.entries.lock().unwrap();
    assert!(
        saved
            .iter()
            .any(|e| matches!(e, CallEntry::Final { event } if event.text == TAIL_FINAL)),
        "the final delivered while the worker stopped is in the call: {saved:?}"
    );
}

#[test]
fn scenario_switch_records_markers_and_state() {
    let r = rig(|_| {});
    let mut start = opts(true);
    start.scenario = None;
    r.session.start(start).unwrap();
    assert_eq!(r.session.state().scenario, None);
    r.session.set_scenario(Scenario::Assist).unwrap();
    r.session.set_scenario(Scenario::Run).unwrap();
    assert_eq!(r.session.state().scenario, Some(Scenario::Run));
    assert_eq!(
        marker_texts(&r),
        ["Сценарий: Мне нужна помощь", "Сценарий: Я веду встречу"]
    );
    r.session.stop().unwrap();
}

#[test]
fn mark_moment_only_during_call() {
    let r = rig(|_| {});
    assert!(!r.session.mark_moment());
    let mut start = opts(true);
    start.scenario = None;
    r.session.start(start).unwrap();
    assert!(r.session.mark_moment());
    let entries = r.store.entries.lock().unwrap().clone();
    assert!(entries
        .iter()
        .any(|e| matches!(e, CallEntry::Marker { at_s: 0, text } if text == "Важный момент")));
    r.session.stop().unwrap();
    assert!(!r.session.mark_moment());
}

#[test]
fn pin_moment_keeps_the_last_minute_of_the_transcript_with_its_time() {
    let r = rig(|_| {});
    assert!(!r.session.pin_moment(), "no call, nothing pinned");
    let mut start = opts(true);
    start.scenario = Some(Scenario::Run);
    r.session.start(start).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Берём вариант Б."));
    r.session.inject_stt(ev(Stream::Me, 1, 0, 2, "Согласен."));
    assert!(r.session.pin_moment());
    let pins: Vec<_> = r
        .store
        .entries
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CallEntry::Pin { at_s, lines } => {
                Some((*at_s, lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].0, 0);
    assert_eq!(pins[0].1, ["Берём вариант Б.", "Согласен."]);
    r.session.stop().unwrap();
    assert!(!r.session.pin_moment());
}

#[test]
fn recap_does_not_advance_normal_ask_cursor() {
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: None,
        cloud: false,
    });
    let h = hints.clone();
    let r = rig(|d| d.hints = h);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let t = now_mono_ns() / 1_000_000_000;
    r.session
        .inject_stt(ev(Stream::System, 1, t, t + 1, "Перед повтором"));
    r.session
        .ask(AskRequest {
            template_id: TEMPLATE_RECAP.into(),
            typed_text: None,
        })
        .unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        AppEvent::Llm(LlmEvent::Done { .. })
    ) {}
    r.session.ask(brief(None)).unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        AppEvent::Llm(LlmEvent::Done { .. })
    ) {}
    assert!(hints.seen.lock().unwrap()[1]
        .delta
        .iter()
        .any(|l| l.text == "Перед повтором"));
    r.session.stop().unwrap();
}

#[test]
fn the_first_ask_after_a_recap_still_brings_the_folder_context() {
    let spy = Arc::new(SpyRetriever {
        queries: Mutex::new(vec![]),
    });
    let retriever = spy.clone();
    let r = rig(|d| {
        d.hints = Arc::new(StubHints("Подсказка.".into()));
        d.retriever = Arc::new(SpyHandle(retriever));
    });
    let rx = r.session.subscribe();
    r.session.start(user_folder_opts()).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    r.session
        .ask(AskRequest {
            template_id: TEMPLATE_RECAP.into(),
            typed_text: None,
        })
        .unwrap();
    wait_llm_end(&rx);
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    r.session.stop().unwrap();
    let queries = spy.queries.lock().unwrap();
    assert!(queries.last().unwrap().include_folder_context);
}

#[test]
fn a_recap_does_not_count_the_correction_as_sent() {
    let hints = Arc::new(SeenHints {
        seen: Mutex::new(vec![]),
        refuse: None,
        cloud: false,
    });
    let h = hints.clone();
    let r = rig(|d| d.hints = h);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let recap = || AskRequest {
        template_id: TEMPLATE_RECAP.into(),
        typed_text: None,
    };
    let run = |req: AskRequest| {
        r.session.ask(req).unwrap();
        wait_llm_end(&rx);
    };
    let heard = ev(Stream::System, 1, 0, 2, "Что такое сиджем?");
    r.session.inject_stt(heard.clone());
    run(brief(None));
    r.session.inject_stt(SttEvent {
        rev: heard.rev + 1,
        text: "Что такое CJM?".into(),
        ..heard
    });
    run(recap());
    run(brief(None));
    r.session.stop().unwrap();
    let seen = hints.seen.lock().unwrap();
    let last: Vec<_> = seen[2].delta.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        last,
        ["Что такое CJM?"],
        "the recap marked the correction as sent"
    );
}

#[test]
fn screenshot_is_saved_at_capture_and_reused_by_ask() {
    let (r, shots, _) = shot_rig(false);
    let image = img(1);
    r.session.record_screenshots(std::slice::from_ref(&image));
    assert!(r.store.images.lock().unwrap().is_empty());
    r.session.start(opts(false)).unwrap();
    r.session.record_screenshots(std::slice::from_ref(&image));
    let entries = r.store.entries.lock().unwrap().clone();
    let path = entries
        .iter()
        .find_map(|e| match e {
            CallEntry::Image {
                rel_path,
                source,
                caption,
                ..
            } if source == "screenshot" && caption.is_empty() => Some(rel_path.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(r.store.images.lock().unwrap().len(), 1);
    shots.q.lock().unwrap().retain(|i| i.id == image.id);
    let rx = r.session.subscribe();
    r.session.ask(brief(Some("describe"))).unwrap();
    wait_llm_end(&rx);
    assert_eq!(r.store.images.lock().unwrap().len(), 1);
    assert!(r.store.entries.lock().unwrap().iter().any(|e| matches!(e, CallEntry::Image { rel_path, source, .. } if *rel_path == path && source.starts_with("ask:"))));
    r.session.stop().unwrap();
}

fn qa_origins(r: &Rig) -> Vec<(String, Option<QaOrigin>)> {
    r.store
        .entries
        .lock()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            CallEntry::Qa { question, origin, .. } => Some((question.clone(), *origin)),
            _ => None,
        })
        .collect()
}

#[test]
fn saved_qa_remembers_where_the_question_came_from() {
    let r = rig(|d| d.hints = Arc::new(StubHints("Подсказка.".into())));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    r.session.ask(brief(Some("Что такое EBITDA?"))).unwrap();
    wait_llm_end(&rx);
    r.session.stop().unwrap();
    assert_eq!(
        qa_origins(&r),
        [
            ("Расскажите о себе.".to_string(), Some(QaOrigin::System)),
            ("Что такое EBITDA?".to_string(), Some(QaOrigin::Typed)),
        ]
    );
}

#[test]
fn a_screenshot_only_question_is_saved_with_the_screenshot_origin() {
    let (r, _shots, _hints) = shot_rig(false);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(None)).unwrap();
    wait_llm_end(&rx);
    r.session.stop().unwrap();
    let got = qa_origins(&r);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, Some(QaOrigin::Screenshot));
}

struct CountingFactory(Arc<std::sync::atomic::AtomicUsize>);
impl lowk_stt::SttEngineFactory for CountingFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        lowk_stt::FakeEngineFactory.create(stream)
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

fn counting_rig(mic_off: bool) -> (Rig, Arc<std::sync::atomic::AtomicUsize>) {
    let created = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = created.clone();
    let r = rig(move |d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(CountingFactory(c)));
        d.stt = Arc::new(reg);
        if mic_off {
            d.folder_mic = Arc::new(|_| MicPreset::Off);
        }
    });
    (r, created)
}

#[test]
fn a_call_with_the_mic_off_creates_one_engine_and_the_mic_switched_on_later_gets_its_own() {
    let (r, created) = counting_rig(true);
    r.session.start(opts(false)).unwrap();
    assert_eq!(created.load(std::sync::atomic::Ordering::SeqCst), 1);

    r.session.set_mic_enabled(true).unwrap();
    for i in 0..25 {
        r.audio.push_frame(frame(Stream::Me, 5_000 + i));
    }
    assert_eq!(created.load(std::sync::atomic::Ordering::SeqCst), 2);
    r.session.stop().unwrap();
    assert_eq!(
        finals_of(&r, Stream::Me),
        1,
        "the late microphone engine transcribes"
    );
}

#[test]
fn a_call_with_the_mic_on_creates_both_engines_at_start() {
    let (r, created) = counting_rig(false);
    r.session.start(opts(false)).unwrap();
    assert_eq!(created.load(std::sync::atomic::Ordering::SeqCst), 2);
    r.session.stop().unwrap();
}

struct Behind(lowk_stt::FakeEngine, bool);
impl lowk_stt::SttEngine for Behind {
    fn descriptor(&self) -> &EngineDescriptor {
        self.0.descriptor()
    }
    fn start(&mut self, cfg: &lowk_stt::SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.0.start(cfg, sink)
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        self.0.push(frame)
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
    fn stop(&mut self) -> Result<()> {
        self.0.stop()
    }
    fn backlog_ms(&self) -> u32 {
        7_400
    }
    fn is_ready(&self) -> bool {
        self.1
    }
}
struct BehindFactory(bool);
impl lowk_stt::SttEngineFactory for BehindFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        Ok(Box::new(Behind(lowk_stt::FakeEngine::new(stream), self.0)))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

#[test]
fn a_lagging_engine_publishes_how_far_the_transcript_is_behind() {
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(BehindFactory(true)));
        d.stt = Arc::new(reg);
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let seen = std::cell::Cell::new(None);
    wait_for("the lag notice", || {
        if seen.get().is_none() {
            seen.set(rx.try_iter().find_map(|e| match e {
                AppEvent::SttBehind(b) => Some(b),
                _ => None,
            }));
        }
        seen.get().is_some()
    });
    assert_eq!(
        seen.get(),
        Some(SttBehind {
            seconds: 7,
            dropped: false
        })
    );
    r.session.stop().unwrap();
}

#[test]
fn the_lag_notice_shows_at_3_s_and_hides_below_2_s() {
    use crate::session::engine_watch::behind_state;
    let hidden = SttBehind::default();
    assert_eq!(behind_state(hidden, 2_900, false).seconds, 0);
    let shown = behind_state(hidden, 3_000, false);
    assert_eq!(shown.seconds, 3);
    assert_eq!(behind_state(shown, 2_100, false).seconds, 2);
    assert_eq!(behind_state(shown, 1_900, false).seconds, 0);
    assert!(behind_state(hidden, 0, true).dropped);
    assert!(
        behind_state(
            SttBehind {
                seconds: 0,
                dropped: true
            },
            0,
            false
        )
        .dropped
    );
}

#[test]
fn no_lag_ping_while_the_model_is_still_loading() {
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(BehindFactory(false)));
        d.stt = Arc::new(reg);
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    std::thread::sleep(Duration::from_millis(1_400));
    let events: Vec<AppEvent> = rx.try_iter().collect();
    assert!(events.contains(&AppEvent::SttLoading(true)));
    assert!(!events.iter().any(|e| matches!(e, AppEvent::SttBehind(_))));
    r.session.stop().unwrap();
}

struct CountingWarm(Arc<std::sync::atomic::AtomicUsize>);
impl HintGenerator for CountingWarm {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        Ok(String::new())
    }
    fn keep_warm(&self, _f: &FolderRef) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn the_provider_connection_is_kept_warm_only_while_a_call_is_running() {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let r = rig(|d| {
        d.hints = Arc::new(CountingWarm(n.clone()));
        d.keep_warm_every = Duration::from_millis(40);
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 0, "idle: no traffic");
    r.session.start(opts(false)).unwrap();
    let t = std::time::Instant::now();
    while n.load(std::sync::atomic::Ordering::SeqCst) < 3 {
        assert!(t.elapsed() < Duration::from_secs(5), "keep-alive never repeated");
        std::thread::sleep(Duration::from_millis(10));
    }
    r.session.stop().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let after = n.load(std::sync::atomic::Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        n.load(std::sync::atomic::Ordering::SeqCst),
        after,
        "stopped with the call"
    );
}

struct Overlap {
    active: std::sync::atomic::AtomicUsize,
    max: std::sync::atomic::AtomicUsize,
    started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    deltas: Mutex<Vec<usize>>,
    cancelled_first: std::sync::atomic::AtomicBool,
}
impl HintGenerator for Overlap {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        unreachable!("the session uses generate_ex")
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        _s: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        _d: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        use std::sync::atomic::Ordering::SeqCst;
        let n = self.active.fetch_add(1, SeqCst) + 1;
        self.max.fetch_max(n, SeqCst);
        let nth = {
            let mut d = self.deltas.lock().unwrap();
            d.push(req.delta.len());
            d.len()
        };
        if nth == 1 {
            if let Some(t) = self.started.lock().unwrap().take() {
                t.send(()).unwrap();
            }
            while !req.cancelled.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.cancelled_first.store(true, SeqCst);
            self.active.fetch_sub(1, SeqCst);
            return Err(AppError::new(ErrorCode::LlmCancelled));
        }
        self.active.fetch_sub(1, SeqCst);
        Ok(HintOutcome {
            answer: "второй".into(),
            ..HintOutcome::default()
        })
    }
}

#[test]
fn a_second_ask_replaces_the_one_still_streaming_without_losing_or_overlapping() {
    let (tx, started) = std::sync::mpsc::channel();
    let hints = Arc::new(Overlap {
        active: Default::default(),
        max: Default::default(),
        started: Mutex::new(Some(tx)),
        deltas: Default::default(),
        cancelled_first: Default::default(),
    });
    let r = rig(|d| d.hints = hints.clone());
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    r.session.ask(brief(None)).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    r.session.ask(brief(None)).unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5)).expect("second answer"),
        AppEvent::Llm(LlmEvent::Done { .. })
    ) {}
    r.session.stop().unwrap();
    use std::sync::atomic::Ordering::SeqCst;
    assert!(hints.cancelled_first.load(SeqCst), "the first ask was cancelled");
    assert_eq!(hints.max.load(SeqCst), 1, "two asks never ran at once");
    assert_eq!(
        *hints.deltas.lock().unwrap(),
        vec![1, 1],
        "the replaced ask's speech is sent again, not lost"
    );
}

#[derive(Default)]
struct Presender {
    sent: Mutex<Vec<usize>>,
    asked: Mutex<Vec<(usize, String)>>,
    hold_until_cancelled: bool,
    saw_cancel: std::sync::atomic::AtomicBool,
}
impl HintGenerator for Presender {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        Ok(String::new())
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        _s: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        _d: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        self.asked
            .lock()
            .unwrap()
            .push((req.delta.len(), req.question.clone()));
        Ok(HintOutcome::default())
    }
    fn presend(&self, req: &PresendRequest, commit: &dyn Fn() -> bool) -> Result<bool> {
        use std::sync::atomic::Ordering::SeqCst;
        self.sent.lock().unwrap().push(req.lines.len());
        if self.hold_until_cancelled {
            while !req.cancelled.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.saw_cancel.store(true, SeqCst);
        }
        Ok(commit())
    }
}

fn presend_rig(h: Arc<Presender>, on: bool) -> Rig {
    rig(|d| {
        d.hints = h;
        d.presend_every = Duration::from_millis(40);
        if !on {
            d.settings
                .patch(SettingsPatch(serde_json::json!({ "llm": { "presend": false } })))
                .unwrap();
        }
    })
}

#[test]
fn transcript_is_sent_early_in_parts_only_while_recording_and_the_ask_sees_only_the_tail() {
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), true);
    std::thread::sleep(Duration::from_millis(150));
    assert!(h.sent.lock().unwrap().is_empty(), "idle: nothing is sent");
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    r.session.inject_stt(ev(Stream::Me, 2, 3, 5, "Я инженер."));
    let sent_lines = || h.sent.lock().unwrap().iter().sum::<usize>();
    wait_for("first early send", || sent_lines() == 2);
    r.session
        .inject_stt(ev(Stream::System, 3, 6, 8, "Почему вы ушли?"));
    wait_for("second early send", || sent_lines() == 3);
    r.session.inject_stt(ev(Stream::Me, 4, 9, 10, "Хотел расти."));
    r.session.ask(brief(None)).unwrap();
    wait_for("ask", || !h.asked.lock().unwrap().is_empty());
    r.session.stop().unwrap();
    let asked = h.asked.lock().unwrap().clone();
    assert_eq!(
        sent_lines() + asked[0].0,
        4,
        "every line is sent exactly once, early or with the ask"
    );
    assert_eq!(
        asked[0].1, "Почему вы ушли?",
        "the question is still found among the early-sent lines"
    );
    let n = h.sent.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(h.sent.lock().unwrap().len(), n, "nothing after Stop");
}

#[test]
fn asking_again_sends_the_corrected_wording() {
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), false);
    r.session.start(opts(false)).unwrap();
    let heard = ev(Stream::System, 1, 0, 2, "Что такое сиджем?");
    r.session.inject_stt(heard.clone());
    let ask = |n: usize| {
        r.session.ask(brief(None)).unwrap();
        wait_for("ask", || h.asked.lock().unwrap().len() == n);
        std::thread::sleep(Duration::from_millis(50));
    };
    ask(1);
    r.session.inject_stt(SttEvent {
        rev: heard.rev + 1,
        text: "Что такое CJM?".into(),
        ..heard
    });
    ask(2);
    ask(3);
    r.session.stop().unwrap();
    let asked = h.asked.lock().unwrap().clone();
    let seen: Vec<_> = asked.iter().map(|(n, q)| (*n, q.as_str())).collect();
    assert_eq!(seen, [(1, "Что такое сиджем?"), (1, "Что такое CJM?"), (0, "")]);
}

fn ask_presender(r: &Rig, h: &Presender, template: &str, count: usize) {
    r.session
        .ask(AskRequest {
            template_id: template.into(),
            typed_text: None,
        })
        .unwrap();
    wait_for("ask", || h.asked.lock().unwrap().len() == count);
    std::thread::sleep(Duration::from_millis(50));
}

fn questions(h: &Presender) -> Vec<String> {
    h.asked.lock().unwrap().iter().map(|(_, q)| q.clone()).collect()
}

#[test]
fn a_corrected_old_line_loses_to_newer_speech_as_the_question() {
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), false);
    r.session.start(opts(false)).unwrap();
    let heard = ev(Stream::System, 1, 0, 2, "Что такое сиджем?");
    r.session.inject_stt(heard.clone());
    ask_presender(&r, &h, TEMPLATE_BRIEF, 1);
    r.session.inject_stt(SttEvent {
        rev: heard.rev + 1,
        text: "Что такое CJM?".into(),
        ..heard
    });
    r.session
        .inject_stt(ev(Stream::Me, 2, 3, 5, "Как мне это объяснить?"));
    ask_presender(&r, &h, TEMPLATE_BRIEF, 2);
    r.session.stop().unwrap();
    assert_eq!(questions(&h)[1], "Как мне это объяснить?");
}

#[test]
fn a_correction_already_sent_early_is_still_the_question() {
    for (new_speech, want) in [(None, "Что такое CJM?"), (Some("Объясни мне."), "Объясни мне.")]
    {
        let h = Arc::new(Presender::default());
        let r = presend_rig(h.clone(), true);
        r.session.start(opts(false)).unwrap();
        let early = |n: usize| {
            wait_for("early send", || h.sent.lock().unwrap().iter().sum::<usize>() == n);
            std::thread::sleep(Duration::from_millis(50));
        };
        let heard = ev(Stream::System, 1, 0, 2, "Что такое сиджем?");
        r.session.inject_stt(heard.clone());
        early(1);
        ask_presender(&r, &h, TEMPLATE_BRIEF, 1);
        r.session.inject_stt(SttEvent {
            rev: heard.rev + 1,
            text: "Что такое CJM?".into(),
            ..heard
        });
        early(2);
        if let Some(text) = new_speech {
            r.session.inject_stt(ev(Stream::Me, 2, 3, 5, text));
            early(3);
        }
        ask_presender(&r, &h, TEMPLATE_BRIEF, 2);
        r.session.stop().unwrap();
        assert_eq!(questions(&h)[1], want);
    }
}

#[test]
fn a_recap_keeps_the_early_sent_question_for_the_next_ask() {
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), true);
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Почему вы ушли?"));
    wait_for("early send", || !h.sent.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(50));
    ask_presender(&r, &h, TEMPLATE_RECAP, 1);
    ask_presender(&r, &h, TEMPLATE_BRIEF, 2);
    r.session.stop().unwrap();
    assert_eq!(questions(&h)[1], "Почему вы ушли?");
}

#[test]
fn nothing_is_sent_early_when_the_setting_is_off() {
    let h = Arc::new(Presender::default());
    let r = presend_rig(h.clone(), false);
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    std::thread::sleep(Duration::from_millis(250));
    r.session.stop().unwrap();
    assert!(h.sent.lock().unwrap().is_empty());
}

#[test]
fn an_ask_during_an_early_send_wins_and_sees_every_line_once() {
    let h = Arc::new(Presender {
        hold_until_cancelled: true,
        ..Presender::default()
    });
    let r = presend_rig(h.clone(), true);
    r.session.start(opts(false)).unwrap();
    r.session.inject_stt(ev(Stream::System, 1, 0, 2, "Первая."));
    r.session.inject_stt(ev(Stream::Me, 2, 3, 5, "Вторая."));
    wait_for("early send in flight", || !h.sent.lock().unwrap().is_empty());
    r.session.ask(brief(None)).unwrap();
    wait_for("ask", || !h.asked.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(200));
    r.session.stop().unwrap();
    assert!(h.saw_cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(h.asked.lock().unwrap()[0].0, 2, "no line lost");
    assert_eq!(*h.sent.lock().unwrap(), vec![2], "and none sent twice");
}

struct EndlessAnswer;
impl HintGenerator for EndlessAnswer {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        Ok(String::new())
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        _s: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        d: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        d("Начало ответа");
        let t = std::time::Instant::now();
        while !req.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(
                t.elapsed() < Duration::from_secs(20),
                "Stop never cancelled the answer"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(AppError::new(ErrorCode::LlmCancelled))
    }
}

#[test]
fn stop_cuts_an_answer_short_and_keeps_what_was_written() {
    let saved_at_store = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let store = Arc::new(MemCallStore::default());
    let (at_store, calls) = (saved_at_store.clone(), store.clone());
    let r = rig(move |d| {
        d.hints = Arc::new(EndlessAnswer);
        d.store = calls.clone();
        d.on_stop_step = Arc::new(move |step| {
            if step == "store" {
                let marked = calls.entries.lock().unwrap().iter().any(|e| {
                    matches!(e, CallEntry::Qa { answer, .. } if answer == "Начало ответа\n\n(ответ оборван)")
                });
                at_store.store(marked, std::sync::atomic::Ordering::SeqCst);
            }
        });
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session
        .inject_stt(ev(Stream::System, 1, 0, 2, "Расскажите о себе."));
    r.session.ask(brief(None)).unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5)).expect("first words"),
        AppEvent::Llm(LlmEvent::Delta { .. })
    ) {}
    let t = std::time::Instant::now();
    r.session.stop().unwrap();
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert!(
        saved_at_store.load(std::sync::atomic::Ordering::SeqCst),
        "the partial answer was not in the call file when it was being written"
    );
}

#[test]
fn stop_does_not_wait_for_an_early_send() {
    let h = Arc::new(Presender {
        hold_until_cancelled: true,
        ..Presender::default()
    });
    let r = presend_rig(h.clone(), true);
    r.session.start(opts(false)).unwrap();
    r.session.inject_stt(ev(Stream::System, 1, 0, 2, "Первая."));
    wait_for("early send in flight", || !h.sent.lock().unwrap().is_empty());
    let t = std::time::Instant::now();
    r.session.stop().unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    wait_for("the send is told to stop", || {
        h.saw_cancel.load(std::sync::atomic::Ordering::SeqCst)
    });
}

#[derive(Default)]
struct Flaky {
    down: std::sync::atomic::AtomicBool,
    local_only: bool,
    broke: bool,
    sends: Mutex<Vec<(std::time::Instant, usize)>>,
    asked: Mutex<Vec<usize>>,
}
impl Flaky {
    fn result(&self) -> Result<()> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            if self.broke {
                return Err(AppError::new(ErrorCode::NoCredit).with_param("service", "OpenRouter"));
            }
            return Err(AppError::new(ErrorCode::LlmProvider).with_param("status", 404));
        }
        Ok(())
    }
    fn sent(&self) -> usize {
        self.sends.lock().unwrap().len()
    }
}
impl HintGenerator for Flaky {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        Ok(String::new())
    }
    fn preflight(&self, _f: &FolderRef) -> Result<Preflight> {
        Ok(Preflight {
            cloud: !self.local_only,
            folder_allows_cloud: !self.local_only,
        })
    }
    fn generate_ex(
        &self,
        req: &HintRequest,
        _s: &mut dyn FnMut(Vec<SourceRef>, u32, bool),
        _d: &mut dyn FnMut(&str),
    ) -> Result<HintOutcome> {
        self.asked.lock().unwrap().push(req.delta.len());
        self.result().map(|()| HintOutcome::default())
    }
    fn presend(&self, req: &PresendRequest, commit: &dyn Fn() -> bool) -> Result<bool> {
        self.sends
            .lock()
            .unwrap()
            .push((std::time::Instant::now(), req.lines.len()));
        self.result().map(|()| commit())
    }
}

fn flaky(local_only: bool) -> Arc<Flaky> {
    Arc::new(Flaky {
        down: true.into(),
        local_only,
        ..Flaky::default()
    })
}

fn flaky_rig(h: Arc<Flaky>, every_ms: u64, presend: bool) -> Rig {
    rig(|d| {
        d.hints = h;
        d.presend_every = Duration::from_millis(every_ms);
        d.presend_max_wait = Duration::from_millis(every_ms * 8);
        if !presend {
            d.settings
                .patch(SettingsPatch(serde_json::json!({ "llm": { "presend": false } })))
                .unwrap();
        }
    })
}

fn health(rx: &std::sync::mpsc::Receiver<AppEvent>) -> Vec<Option<AiIssue>> {
    rx.try_iter()
        .filter_map(|e| match e {
            AppEvent::AiHealth { issue, .. } => Some(issue),
            _ => None,
        })
        .collect()
}

fn ask_and_wait(r: &Rig, h: &Flaky) {
    let n = h.asked.lock().unwrap().len();
    r.session.ask(brief(None)).unwrap();
    wait_for("ask", || h.asked.lock().unwrap().len() > n);
    std::thread::sleep(Duration::from_millis(60));
}

#[test]
fn a_failing_early_send_backs_off_keeps_the_lines_and_recovers() {
    use std::sync::atomic::Ordering::SeqCst;
    let h = flaky(false);
    let r = flaky_rig(h.clone(), 50, true);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.inject_stt(ev(Stream::System, 1, 0, 2, "Первая."));
    wait_for("four failed sends", || h.sent() == 4);
    let at: Vec<_> = h.sends.lock().unwrap().iter().map(|s| s.0).collect();
    for (i, min_ms) in [50u64, 100, 200].into_iter().enumerate() {
        let gap = at[i + 1] - at[i];
        assert!(gap >= Duration::from_millis(min_ms), "pause {i} was {gap:?}");
    }
    r.session.inject_stt(ev(Stream::Me, 2, 3, 5, "Вторая."));
    h.down.store(false, SeqCst);
    wait_for("the send after recovery", || h.sent() == 5);
    assert_eq!(h.sends.lock().unwrap()[4].1, 2, "the failed line goes again");
    std::thread::sleep(Duration::from_millis(30));
    let t = std::time::Instant::now();
    r.session.inject_stt(ev(Stream::System, 3, 6, 8, "Третья."));
    wait_for("the next send", || h.sent() == 6);
    assert!(t.elapsed() < Duration::from_millis(300), "normal schedule again");
    assert_eq!(h.sends.lock().unwrap()[5].1, 1);
    r.session.stop().unwrap();
    assert_eq!(health(&rx), vec![Some(AiIssue::Unavailable), None]);
}

#[test]
fn an_ask_is_not_delayed_by_the_pause_and_carries_the_failed_lines() {
    let h = flaky(false);
    let r = flaky_rig(h.clone(), 50, true);
    r.session.start(opts(false)).unwrap();
    r.session.inject_stt(ev(Stream::System, 1, 0, 2, "Первая."));
    r.session.inject_stt(ev(Stream::Me, 2, 3, 5, "Вторая."));
    wait_for("three failed sends", || h.sent() == 3);
    ask_and_wait(&r, &h);
    assert_eq!(*h.asked.lock().unwrap(), vec![2]);
    r.session.stop().unwrap();
}

#[test]
fn no_credit_is_shown_at_the_first_failure_and_names_the_service() {
    let h = Arc::new(Flaky {
        down: true.into(),
        broke: true,
        ..Flaky::default()
    });
    let r = flaky_rig(h.clone(), 3_600_000, true);
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    ask_and_wait(&r, &h);
    let shown: Vec<_> = rx
        .try_iter()
        .filter_map(|e| match e {
            AppEvent::AiHealth { issue, service } => Some((issue, service)),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown,
        vec![(Some(AiIssue::Credit), Some("OpenRouter".to_string()))]
    );
    h.down.store(false, std::sync::atomic::Ordering::SeqCst);
    ask_and_wait(&r, &h);
    assert_eq!(health(&rx), vec![None]);
    r.session.stop().unwrap();
}

#[test]
fn the_notice_needs_two_failures_and_clears_on_success_and_on_call_end() {
    use std::sync::atomic::Ordering::SeqCst;
    let h = flaky(false);
    let r = flaky_rig(h.clone(), 3_600_000, true);
    let rx = r.session.subscribe();
    let issue = Some(AiIssue::Unavailable);
    r.session.start(opts(false)).unwrap();
    ask_and_wait(&r, &h);
    assert_eq!(health(&rx), vec![], "one blip is silent");
    ask_and_wait(&r, &h);
    assert_eq!(health(&rx), vec![issue]);
    h.down.store(false, SeqCst);
    ask_and_wait(&r, &h);
    assert_eq!(health(&rx), vec![None]);
    h.down.store(true, SeqCst);
    ask_and_wait(&r, &h);
    ask_and_wait(&r, &h);
    r.session.stop().unwrap();
    assert_eq!(health(&rx), vec![issue, None]);
    r.session.start(opts(false)).unwrap();
    ask_and_wait(&r, &h);
    r.session.stop().unwrap();
    assert_eq!(health(&rx), vec![], "a new call counts from zero");
}

#[test]
fn no_notice_with_early_send_off_or_in_a_folder_that_forbids_the_cloud() {
    for (local_only, presend) in [(false, false), (true, true)] {
        let h = flaky(local_only);
        let r = flaky_rig(h.clone(), 3_600_000, presend);
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        ask_and_wait(&r, &h);
        ask_and_wait(&r, &h);
        ask_and_wait(&r, &h);
        r.session.stop().unwrap();
        assert_eq!(health(&rx), vec![], "local_only={local_only} presend={presend}");
    }
}

#[test]
fn a_call_without_a_chosen_source_is_refused_before_anything_is_saved() {
    let mut s = Settings::default();
    s.audio.default_source = Some(Target::App("choose a source".into()));
    let settings = Arc::new(MemSettingsStore::new(s));
    let store = settings.clone();
    let r = rig(move |d| d.settings = store);
    let e = r.session.start(opts(false)).unwrap_err();
    assert_eq!(e.code, ErrorCode::NoAudioSource);
    assert!(r.store.calls.lock().unwrap().is_empty());
    assert_eq!(settings.get().audio.last_source, None);
}

struct BrokenAudio;
impl lowk_audio::AudioBackend for BrokenAudio {
    fn list_apps(&self) -> Result<Vec<AudioApp>> {
        Ok(vec![])
    }
    fn list_mics(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![])
    }
    fn start(
        &mut self,
        _: &lowk_audio::CaptureConfig,
        _: lowk_audio::FrameSink,
        _: lowk_audio::AudioEventSink,
    ) -> Result<Box<dyn lowk_audio::CaptureHandle>> {
        Err(AppError::new(ErrorCode::AudioDevice))
    }
}

#[test]
fn a_failing_device_is_not_reported_as_a_missing_source() {
    let mut s = Settings::default();
    s.audio.default_source = Some(Target::WholeSystem);
    let r = rig(move |d| {
        d.settings = Arc::new(MemSettingsStore::new(s));
        d.audio = Arc::new(Mutex::new(BrokenAudio));
    });
    let e = r.session.start(opts(false)).unwrap_err();
    assert_eq!(e.code, ErrorCode::AudioDevice);
    assert_eq!(r.session.state().phase, SessionPhase::Idle);
}

struct LosesOnStop(lowk_stt::FakeEngine, Stream, u64);
impl lowk_stt::SttEngine for LosesOnStop {
    fn descriptor(&self) -> &EngineDescriptor {
        self.0.descriptor()
    }
    fn start(&mut self, cfg: &lowk_stt::SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.0.start(cfg, sink)
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        self.0.push(frame)
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
    fn stop(&mut self) -> Result<()> {
        self.2 += 3;
        self.0.stop()
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
    fn stats(&self) -> Option<StreamDiag> {
        Some(StreamDiag {
            stream: self.1,
            emit_lag: Percentiles::default(),
            final_lag: Percentiles::default(),
            backlog_ms: 0,
            restarts: self.2 as u32,
            dropped_frames: self.2,
        })
    }
}
struct LosesOnStopFactory;
impl lowk_stt::SttEngineFactory for LosesOnStopFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        Ok(Box::new(LosesOnStop(
            lowk_stt::FakeEngine::new(stream),
            stream,
            0,
        )))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

#[test]
fn losses_made_while_the_call_stops_are_in_the_diagnostics_once_per_stream() {
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(LosesOnStopFactory));
        d.stt = Arc::new(reg);
        d.folder_mic = Arc::new(|_| MicPreset::Off);
    });
    r.session.start(opts(false)).unwrap();
    r.session.set_mic_enabled(true).unwrap();
    for i in 0..5 {
        r.audio.push_frame(frame(Stream::Me, 1_000 + i));
        r.audio.push_frame(frame(Stream::System, 1_000 + i));
    }
    r.session.stop().unwrap();
    let d = r.session.stt_diagnostics().unwrap();
    let lost: Vec<_> = d
        .streams
        .iter()
        .map(|s| (s.stream, s.dropped_frames, s.restarts))
        .collect();
    assert_eq!(lost, [(Stream::Me, 3, 3), (Stream::System, 3, 3)]);
}

type Heard = Arc<Mutex<Vec<(&'static str, Stream)>>>;

struct SpyEngine {
    desc: EngineDescriptor,
    id: &'static str,
    stream: Stream,
    heard: Heard,
    stopped: Heard,
}

impl lowk_stt::SttEngine for SpyEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.desc
    }
    fn start(&mut self, _cfg: &lowk_stt::SttConfig, _sink: Arc<dyn SttSink>) -> Result<()> {
        Ok(())
    }
    fn push(&mut self, _frame: &Frame16k) -> Result<()> {
        self.heard.lock().unwrap().push((self.id, self.stream));
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
    fn abort(&mut self) -> Result<()> {
        self.stopped.lock().unwrap().push((self.id, self.stream));
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
}

#[derive(Clone)]
struct SpyFactory {
    id: &'static str,
    kind: EngineKind,
    installed: bool,
    heard: Heard,
    stopped: Heard,
    made: Arc<Mutex<Vec<&'static str>>>,
}

impl lowk_stt::SttEngineFactory for SpyFactory {
    fn descriptor(&self) -> EngineDescriptor {
        EngineDescriptor {
            id: self.id.into(),
            name: self.id.into(),
            kind: self.kind,
            languages: vec![],
            streaming: StreamingMode::Native,
            size_mb: 0,
            license: String::new(),
        }
    }
    fn fitness(&self, _hw: &HwInfo) -> Fitness {
        Fitness::Possible
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        self.made.lock().unwrap().push(self.id);
        Ok(Box::new(SpyEngine {
            desc: self.descriptor(),
            id: self.id,
            stream,
            heard: self.heard.clone(),
            stopped: self.stopped.clone(),
        }))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
    fn installed(&self) -> bool {
        self.installed
    }
}

struct LocalOnly {
    r: Rig,
    folder: FolderRef,
    heard: Heard,
    stopped: Heard,
    made: Arc<Mutex<Vec<&'static str>>>,
    settings: Arc<MemSettingsStore>,
}

fn local_only_rig(local_installed: bool) -> LocalOnly {
    let heard = Heard::default();
    let stopped = Heard::default();
    let made = Arc::new(Mutex::new(Vec::new()));
    let mut s = Settings::default();
    s.stt.engine = "vendor".into();
    s.audio.keep_audio = true;
    let settings = Arc::new(MemSettingsStore::new(s));
    let (h, m, st) = (heard.clone(), made.clone(), settings.clone());
    let x = stopped.clone();
    let r = rig(move |d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        for (id, kind, installed) in [
            ("vendor", EngineKind::Cloud, true),
            ("on-device", EngineKind::Local, local_installed),
        ] {
            reg.register(Box::new(SpyFactory {
                id,
                kind,
                installed,
                heard: h.clone(),
                stopped: x.clone(),
                made: m.clone(),
            }));
        }
        d.stt = Arc::new(reg);
        d.settings = st;
    });
    LocalOnly {
        r,
        folder: FolderRef::User(Ulid::new()),
        heard,
        stopped,
        made,
        settings,
    }
}

impl LocalOnly {
    fn forbid_cloud(&self) {
        self.r.store.local_only.lock().unwrap().push(self.folder.clone());
    }
    fn start(&self, folder: Option<FolderRef>) -> Result<CallId> {
        self.r.session.start(StartOpts {
            folder,
            ..opts(false)
        })
    }
    fn speak(&self) -> Vec<(&'static str, Stream)> {
        self.heard.lock().unwrap().clear();
        self.r.audio.push_frame(frame(Stream::Me, 1_000));
        self.r.audio.push_frame(frame(Stream::System, 2_000));
        self.heard.lock().unwrap().clone()
    }
}

#[test]
fn a_local_only_folder_never_sends_sound_to_a_cloud_engine() {
    let t = local_only_rig(true);
    t.forbid_cloud();
    t.start(Some(t.folder.clone())).unwrap();
    assert_eq!(
        t.speak(),
        [("on-device", Stream::Me), ("on-device", Stream::System)]
    );
    assert!(!t.made.lock().unwrap().contains(&"vendor"));
    assert_eq!(
        t.r.store.calls.lock().unwrap()[0].stt_engine.as_deref(),
        Some("on-device")
    );
    t.r.session.stop().unwrap();
    assert_eq!(t.settings.get().stt.engine, "vendor");
    t.start(None).unwrap();
    assert_eq!(t.speak(), [("vendor", Stream::Me), ("vendor", Stream::System)]);
}

#[test]
fn a_local_only_folder_without_a_local_model_refuses_the_call_before_anything_opens() {
    let t = local_only_rig(false);
    t.forbid_cloud();
    let rx = t.r.session.subscribe();
    assert_eq!(
        t.start(Some(t.folder.clone())).unwrap_err().code,
        ErrorCode::LocalSpeechNeeded
    );
    assert!(t.made.lock().unwrap().is_empty());
    assert!(t.r.store.calls.lock().unwrap().is_empty());
    assert_eq!(t.r.audio.starts(), 0);
    assert_eq!(phases(&rx), vec![SessionPhase::Starting, SessionPhase::Idle]);
}

fn cuts_announced(rx: &Receiver<AppEvent>) -> usize {
    rx.try_iter()
        .filter(|e| matches!(e, AppEvent::Session(s) if s.cloud_cut))
        .count()
}

#[test]
fn switching_the_folder_to_local_only_cuts_the_cloud_stream_at_once() {
    let t = local_only_rig(true);
    t.start(Some(t.folder.clone())).unwrap();
    let rx = t.r.session.subscribe();
    t.r.session.folder_privacy_changed();
    assert_eq!(t.speak().len(), 2);
    t.forbid_cloud();
    t.r.session.folder_privacy_changed();
    t.r.session.folder_privacy_changed();
    assert!(t.speak().is_empty());
    assert_eq!(cuts_announced(&rx), 1);
    t.r.session.pause().unwrap();
    t.r.session.resume().unwrap();
    t.r.session.set_mic_enabled(false).unwrap();
    t.r.session.set_mic_enabled(true).unwrap();
    assert!(t.speak().is_empty());
    assert!(t.r.session.state().cloud_cut);
    let mut stopped = t.stopped.lock().unwrap().clone();
    stopped.sort_by_key(|s| s.1 as u8);
    assert_eq!(stopped, [("vendor", Stream::Me), ("vendor", Stream::System)]);
    assert_eq!(t.r.session.state().phase, SessionPhase::Recording);
    assert_eq!(t.r.store.kept_frames.lock().unwrap().len(), 6);
    t.r.session.stop().unwrap();
    assert!(!t.r.session.state().cloud_cut);
}

#[test]
fn a_folder_card_changed_outside_the_app_cuts_the_cloud_stream_within_seconds() {
    let t = local_only_rig(true);
    t.start(Some(t.folder.clone())).unwrap();
    let rx = t.r.session.subscribe();
    t.forbid_cloud();
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while cuts_announced(&rx) == 0 {
        assert!(std::time::Instant::now() < until, "the cloud stream was not cut");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(t.speak().is_empty());
}

#[test]
fn a_microphone_opened_after_the_cut_never_reaches_the_cloud() {
    let t = local_only_rig(true);
    t.r.session
        .start(StartOpts {
            scenario: Some(Scenario::Listen),
            folder: Some(t.folder.clone()),
            ..opts(false)
        })
        .unwrap();
    t.forbid_cloud();
    t.r.session.folder_privacy_changed();
    t.r.session.set_mic_enabled(true).unwrap();
    assert!(t.speak().is_empty());
    assert!(!t.made.lock().unwrap().is_empty());
}

#[test]
fn the_state_names_the_folder_of_a_call_whose_sound_goes_to_the_cloud() {
    let t = local_only_rig(true);
    let cloud = || t.r.session.state().cloud_folder;
    t.start(Some(t.folder.clone())).unwrap();
    assert_eq!(cloud(), Some(t.folder.clone()));
    t.r.session.pause().unwrap();
    assert_eq!(cloud(), Some(t.folder.clone()));
    t.r.session.stop().unwrap();
    assert_eq!(cloud(), None);
    t.start(Some(t.folder.clone())).unwrap();
    t.forbid_cloud();
    t.r.session.folder_privacy_changed();
    assert_eq!(cloud(), None);
    t.r.session.stop().unwrap();
    t.start(Some(t.folder.clone())).unwrap();
    assert_eq!(cloud(), None);
}

struct NoCapture;

impl lowk_audio::AudioBackend for NoCapture {
    fn list_apps(&self) -> Result<Vec<AudioApp>> {
        Ok(vec![])
    }
    fn list_mics(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![])
    }
    fn start(
        &mut self,
        _cfg: &lowk_audio::CaptureConfig,
        _sink: lowk_audio::FrameSink,
        _events: lowk_audio::AudioEventSink,
    ) -> Result<Box<dyn lowk_audio::CaptureHandle>> {
        Err(AppError::new(ErrorCode::AudioDevice))
    }
}

#[test]
fn a_cloud_call_that_never_started_leaves_no_cloud_folder_behind() {
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(SpyFactory {
            id: "vendor",
            kind: EngineKind::Cloud,
            installed: true,
            heard: Heard::default(),
            stopped: Heard::default(),
            made: Default::default(),
        }));
        d.stt = Arc::new(reg);
        d.audio = Arc::new(Mutex::new(NoCapture));
    });
    let folder = Some(FolderRef::User(Ulid::new()));
    assert!(r
        .session
        .start(StartOpts {
            folder,
            ..opts(false)
        })
        .is_err());
    assert_eq!(r.session.state().cloud_folder, None);
}

#[test]
fn a_call_does_not_start_in_the_cloud_when_the_folder_cannot_be_read() {
    let t = local_only_rig(false);
    t.r.store.unreadable.lock().unwrap().push(t.folder.clone());
    assert_eq!(
        t.start(Some(t.folder.clone())).unwrap_err().code,
        ErrorCode::LocalSpeechNeeded
    );
}

#[test]
fn one_bad_read_does_not_cut_a_call_but_a_folder_that_stays_unreadable_does() {
    let t = local_only_rig(true);
    t.start(Some(t.folder.clone())).unwrap();
    let unreadable = |yes: bool| {
        let mut u = t.r.store.unreadable.lock().unwrap();
        u.clear();
        u.extend(yes.then(|| t.folder.clone()));
    };
    unreadable(true);
    t.r.session.folder_privacy_changed();
    t.r.session.watch_cloud();
    t.r.session.watch_cloud();
    assert_eq!(t.speak().len(), 2);
    unreadable(false);
    t.r.session.watch_cloud();
    unreadable(true);
    t.r.session.watch_cloud();
    t.r.session.watch_cloud();
    assert_eq!(t.speak().len(), 2);
    t.r.session.watch_cloud();
    assert!(t.speak().is_empty());
    assert!(t.r.session.state().cloud_cut);
}

struct SwitchedWhileStarting {
    engine: SpyFactory,
    store: Arc<std::sync::OnceLock<(Arc<MemCallStore>, FolderRef)>>,
}

impl lowk_stt::SttEngineFactory for SwitchedWhileStarting {
    fn descriptor(&self) -> EngineDescriptor {
        self.engine.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        self.engine.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        let (store, folder) = self.store.get().expect("set before the call");
        store.local_only.lock().unwrap().push(folder.clone());
        self.engine.create(stream)
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

fn switched_while_starting(capture_fails: bool) -> (Rig, FolderRef, Heard) {
    let heard = Heard::default();
    let switch = Arc::new(std::sync::OnceLock::new());
    let (h, sw) = (heard.clone(), switch.clone());
    let r = rig(move |d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(SwitchedWhileStarting {
            engine: SpyFactory {
                id: "vendor",
                kind: EngineKind::Cloud,
                installed: true,
                heard: h,
                stopped: Heard::default(),
                made: Default::default(),
            },
            store: sw,
        }));
        d.stt = Arc::new(reg);
        if capture_fails {
            d.audio = Arc::new(Mutex::new(NoCapture));
        }
    });
    let folder = FolderRef::User(Ulid::new());
    assert!(switch.set((r.store.clone(), folder.clone())).is_ok());
    (r, folder, heard)
}

#[test]
fn a_folder_switched_while_the_call_is_starting_gets_no_sound_into_the_cloud() {
    let (r, folder, heard) = switched_while_starting(false);
    r.session
        .start(StartOpts {
            folder: Some(folder),
            ..opts(false)
        })
        .unwrap();
    r.audio.push_frame(frame(Stream::System, 1_000));
    assert!(heard.lock().unwrap().is_empty());
    assert!(r.session.state().cloud_cut);
}

#[test]
fn a_cut_during_a_start_that_then_fails_is_not_left_on_screen() {
    let (r, folder, _) = switched_while_starting(true);
    let started = r.session.start(StartOpts {
        folder: Some(folder),
        ..opts(false)
    });
    assert!(started.is_err());
    assert!(!r.session.state().cloud_cut);
}

struct Cut(lowk_stt::FakeEngine, Stream, Option<Arc<dyn SttSink>>);
impl lowk_stt::SttEngine for Cut {
    fn descriptor(&self) -> &EngineDescriptor {
        self.0.descriptor()
    }
    fn start(&mut self, cfg: &lowk_stt::SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.2 = Some(sink.clone());
        self.0.start(cfg, sink)
    }
    fn push(&mut self, frame: &Frame16k) -> Result<()> {
        self.0.push(frame)
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
    fn stop(&mut self) -> Result<()> {
        if let Some(sink) = self.2.take() {
            sink.emit(SttEvent {
                stream: self.1,
                utt: 1,
                rev: 0,
                kind: SttKind::Final,
                text: format!("{:?}", self.1),
                lang: None,
                lang_src: None,
                t_start_ns: now_mono_ns() + 100_000_000_000,
                t_audio_end_ns: now_mono_ns() + 101_000_000_000,
                t_emit_ns: now_mono_ns(),
            });
            sink.error(SttError {
                stream: self.1,
                message: "cut".into(),
                recoverable: false,
                code: Some(ErrorCode::SttBacklog),
                service: None,
            });
        }
        self.0.stop()
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
}
struct CutFactory;
impl lowk_stt::SttEngineFactory for CutFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        Ok(Box::new(Cut(lowk_stt::FakeEngine::new(stream), stream, None)))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}

#[test]
fn a_transcript_cut_off_at_stop_says_so_where_it_ends() {
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(CutFactory));
        d.stt = Arc::new(reg);
    });
    r.session.start(opts(false)).unwrap();
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    let marks: Vec<&str> = entries
        .iter()
        .filter_map(|e| match e {
            CallEntry::Marker { text, .. } if text.contains("не распознан") => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(marks.len(), 2, "one line for each side: {entries:?}");
    assert_ne!(marks[0], marks[1]);
    assert!(
        entries.iter().any(
            |e| matches!(e, CallEntry::Marker { at_s, text } if *at_s >= 99 && text.contains("не распознан"))
        ),
        "the mark sits where the recognised speech ends: {entries:?}"
    );
}

type Gate = Arc<(Mutex<bool>, std::sync::Condvar)>;

fn pass(gate: &Gate) {
    let (m, cv) = &**gate;
    let mut open = m.lock().unwrap();
    while !*open {
        open = cv.wait(open).unwrap();
    }
}

fn hang_at(d: &mut SessionDeps, step: &'static str, gate: &Gate) {
    let gate = gate.clone();
    d.stuck_after = |_| Duration::from_millis(100);
    d.on_stop_step = Arc::new(move |s| {
        if s == step {
            pass(&gate);
        }
    });
}

fn wait_stuck(rx: &Receiver<AppEvent>) -> Stuck {
    let until = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left).expect("the stuck Stop was never reported") {
            AppEvent::Session(s) if s.stuck.is_some() => {
                assert_eq!(s.phase, SessionPhase::Stopping);
                return s.stuck.unwrap();
            }
            _ => {}
        }
    }
}

fn last_session(rx: &Receiver<AppEvent>) -> SessionState {
    rx.try_iter()
        .filter_map(|e| match e {
            AppEvent::Session(s) => Some(s),
            _ => None,
        })
        .last()
        .expect("a session event")
}

fn assert_reported_stuck(r: &Rig, rx: &Receiver<AppEvent>, lost_lines: bool) {
    assert_eq!(wait_stuck(rx), Stuck { lost_lines });
    let s = r.session.state();
    assert_eq!(
        (s.phase, s.stuck),
        (SessionPhase::Stopping, Some(Stuck { lost_lines }))
    );
    assert_eq!(r.session.stuck(), Some(Stuck { lost_lines }));
}

fn assert_over(r: &Rig, rx: &Receiver<AppEvent>) {
    let s = r.session.state();
    assert_eq!((s.phase, s.stuck), (SessionPhase::Idle, None));
    assert_eq!(r.session.stuck(), None);
    let s = last_session(rx);
    assert_eq!((s.phase, s.stuck), (SessionPhase::Idle, None));
}

#[test]
fn a_stop_hanging_at_any_step_is_reported_and_the_report_goes_away_if_it_ends() {
    for step in ["audio", "engine", "corrector", "threads", "store"] {
        let gate = Gate::default();
        let _open = OpenGate(gate.clone());
        let r = rig(|d| hang_at(d, step, &gate));
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        std::thread::scope(|sc| {
            let _open = OpenGate(gate.clone());
            let stopper = sc.spawn(|| r.session.stop());
            assert_reported_stuck(&r, &rx, false);
            assert_eq!(r.session.snapshot().state.phase, SessionPhase::Stopping, "{step}");
            drop(OpenGate(gate.clone()));
            stopper.join().unwrap().unwrap();
        });
        assert_over(&r, &rx);
    }
}

#[test]
fn a_slow_stop_that_ends_in_time_is_never_reported() {
    let r = rig(|d| {
        d.stuck_after = |_| Duration::from_secs(5);
        d.on_stop_step = Arc::new(|_| std::thread::sleep(Duration::from_millis(30)));
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.stop().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(rx
        .try_iter()
        .all(|e| !matches!(e, AppEvent::Session(s) if s.stuck.is_some())));
    assert_eq!(r.session.stuck(), None);
}

#[test]
fn an_automatic_stop_that_hangs_is_reported_too() {
    let gate = Gate::default();
    let _open = OpenGate(gate.clone());
    let r = rig(|d| {
        hang_at(d, "store", &gate);
        d.lost_stop_unit = LOST_UNIT;
        let mut s = d.settings.get();
        s.audio.stop_after_lost_min = 1;
        d.settings = Arc::new(MemSettingsStore::new(s));
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    lose(&r);
    assert_reported_stuck(&r, &rx, false);
    drop(OpenGate(gate.clone()));
    wait_idle(&r);
}

#[test]
fn finals_delivered_while_stopping_are_journaled_before_the_step_that_hangs() {
    let gate = Gate::default();
    let _open = OpenGate(gate.clone());
    let engine = Gate::new((Mutex::new(true), Default::default()));
    let r = rig(|d| {
        hang_at(d, "corrector", &gate);
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(SlowStopFactory(engine.clone())));
        d.stt = Arc::new(reg);
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    std::thread::scope(|sc| {
        let _open = OpenGate(gate.clone());
        let stopper = sc.spawn(|| r.session.stop());
        assert_reported_stuck(&r, &rx, false);
        assert!(r
            .store
            .entries
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, CallEntry::Final { event } if event.text == TAIL_FINAL)));
        drop(OpenGate(gate.clone()));
        stopper.join().unwrap().unwrap();
    });
}

struct PushStore(Arc<dyn Fn() -> Result<()> + Send + Sync>);
struct PushRecorder(Arc<dyn Fn() -> Result<()> + Send + Sync>);
impl CallStore for PushStore {
    fn folder_allows_cloud(&self, _: &FolderRef) -> Option<bool> {
        Some(true)
    }
    fn begin_call(&self, _new: NewCall) -> Result<(CallId, Box<dyn CallRecorder>)> {
        Ok((Ulid::new(), Box::new(PushRecorder(self.0.clone()))))
    }
}
impl CallRecorder for PushRecorder {
    fn push(&mut self, e: CallEntry) -> Result<()> {
        match e {
            CallEntry::Final { .. } => (self.0)(),
            _ => Ok(()),
        }
    }
    fn materialize(&mut self) -> Result<()> {
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<Option<CallMeta>> {
        Ok(None)
    }
}

#[test]
fn a_failed_journal_write_is_said_with_the_stuck_stop() {
    let gate = Gate::default();
    let _open = OpenGate(gate.clone());
    let r = rig(|d| {
        hang_at(d, "store", &gate);
        d.store = Arc::new(PushStore(Arc::new(|| Err(AppError::new(ErrorCode::Io)))));
    });
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.inject_stt(ev(Stream::Me, 1, 1, 2, "потерянная строка"));
    std::thread::scope(|sc| {
        let _open = OpenGate(gate.clone());
        let stopper = sc.spawn(|| r.session.stop());
        assert_reported_stuck(&r, &rx, true);
        drop(OpenGate(gate.clone()));
        stopper.join().unwrap().unwrap();
    });
}

#[test]
fn a_stop_that_cannot_even_reach_the_session_is_reported_and_state_still_answers() {
    let gate = Gate::default();
    let _open = OpenGate(gate.clone());
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let entered_tx = Mutex::new(entered_tx);
    let g2 = gate.clone();
    let r = rig(|d| {
        d.stuck_after = |_| Duration::from_millis(100);
        d.store = Arc::new(PushStore(Arc::new(move || {
            let _ = entered_tx.lock().unwrap().send(());
            pass(&g2);
            Ok(())
        })));
    });
    let rx = r.session.subscribe();
    let call = r.session.start(opts(false)).unwrap();
    std::thread::scope(|sc| {
        let _open = OpenGate(gate.clone());
        let writer = sc.spawn(|| r.session.inject_stt(ev(Stream::Me, 1, 1, 2, "запись зависла")));
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let stopper = sc.spawn(|| r.session.stop());
        assert_reported_stuck(&r, &rx, false);
        assert_eq!(r.session.state().call, Some(call));
        drop(OpenGate(gate.clone()));
        writer.join().unwrap();
        stopper.join().unwrap().unwrap();
    });
    assert_over(&r, &rx);
}

#[test]
fn the_deadline_follows_the_backlog_and_has_a_ceiling() {
    assert_eq!(crate::stuck_deadline(0), Duration::from_secs(20));
    assert_eq!(crate::stuck_deadline(60_000), Duration::from_secs(110));
    assert_eq!(crate::stuck_deadline(u32::MAX), Duration::from_secs(135));
    let longest_cloud_stop = lowk_stt::cloud::STOP_BUDGET + Duration::from_secs(1);
    assert!(crate::stuck_deadline(0) >= longest_cloud_stop + Duration::from_secs(3));
}

type Sinks = Arc<Mutex<Vec<lowk_audio::AudioEventSink>>>;
struct KeepsSinks(Sinks);
struct NoHandle;
impl lowk_audio::CaptureHandle for NoHandle {}
impl lowk_audio::AudioBackend for KeepsSinks {
    fn list_apps(&self) -> Result<Vec<AudioApp>> {
        Ok(vec![])
    }
    fn list_mics(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![])
    }
    fn start(
        &mut self,
        _cfg: &lowk_audio::CaptureConfig,
        _sink: lowk_audio::FrameSink,
        ev: lowk_audio::AudioEventSink,
    ) -> Result<Box<dyn lowk_audio::CaptureHandle>> {
        self.0.lock().unwrap().push(ev);
        Ok(Box::new(NoHandle))
    }
}

#[test]
fn a_capture_thread_left_behind_cannot_warn_about_the_next_call() {
    let sinks = Sinks::default();
    let r = rig(|d| d.audio = Arc::new(Mutex::new(KeepsSinks(sinks.clone()))));
    r.session.start(opts(false)).unwrap();
    r.session.stop().unwrap();
    r.session.start(opts(false)).unwrap();
    let (old, new) = {
        let s = sinks.lock().unwrap();
        (s[0].clone(), s[1].clone())
    };
    old(lowk_audio::AudioEvent::TargetLost);
    old(lowk_audio::AudioEvent::Mic(Some(MicIssue::NotFound)));
    let s = r.session.state();
    assert_eq!((s.audio_lost, s.mic_issue), (false, None));
    new(lowk_audio::AudioEvent::TargetLost);
    assert!(r.session.state().audio_lost);
}

#[test]
fn a_capture_of_an_ended_call_is_muted_before_the_next_one_opens() {
    let sinks = Sinks::default();
    let r = rig(|d| d.audio = Arc::new(Mutex::new(KeepsSinks(sinks.clone()))));
    r.session.start(opts(false)).unwrap();
    r.session.stop().unwrap();
    let old = sinks.lock().unwrap()[0].clone();
    let rx = r.session.subscribe();
    old(lowk_audio::AudioEvent::Level { me: 0.5, sys: 0.5 });
    assert!(!rx.try_iter().any(|e| matches!(e, AppEvent::Level(_))));
}

#[test]
fn the_phase_is_answered_while_a_write_holds_the_session() {
    let gate = Gate::default();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let entered_tx = Mutex::new(entered_tx);
    let g2 = gate.clone();
    let r = rig(|d| {
        d.store = Arc::new(PushStore(Arc::new(move || {
            let _ = entered_tx.lock().unwrap().send(());
            pass(&g2);
            Ok(())
        })));
    });
    r.session.start(opts(false)).unwrap();
    std::thread::scope(|sc| {
        let _open = OpenGate(gate.clone());
        sc.spawn(|| r.session.inject_stt(ev(Stream::Me, 1, 1, 2, "запись зависла")));
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let session = &r.session;
        sc.spawn(move || tx.send(session.phase()));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Ok(SessionPhase::Recording)
        );
    });
}

#[test]
fn only_a_stop_that_reached_the_store_has_heard_everything() {
    for (step, all) in [
        ("audio", false),
        ("engine", false),
        ("corrector", false),
        ("store", true),
    ] {
        let gate = Gate::default();
        let (reached_tx, reached) = std::sync::mpsc::channel();
        let reached_tx = Mutex::new(reached_tx);
        let r = rig(|d| {
            hang_at(d, step, &gate);
            let hang = d.on_stop_step.clone();
            d.on_stop_step = Arc::new(move |s| {
                if s == step {
                    let _ = reached_tx.lock().unwrap().send(());
                }
                hang(s);
            });
        });
        let rx = r.session.subscribe();
        r.session.start(opts(false)).unwrap();
        std::thread::scope(|sc| {
            let _open = OpenGate(gate.clone());
            sc.spawn(|| r.session.stop());
            reached.recv_timeout(Duration::from_secs(5)).unwrap();
            wait_stuck(&rx);
            assert_eq!(r.session.all_heard(), all, "{step}");
            assert_eq!(r.session.phase(), SessionPhase::Stopping);
        });
    }
}

struct FailsLater(Mutex<std::sync::mpsc::Receiver<()>>);
impl HintGenerator for FailsLater {
    fn generate(&self, _r: &HintRequest, _d: &mut dyn FnMut(&str)) -> Result<String> {
        self.0.lock().unwrap().recv().unwrap();
        Err(AppError::new(ErrorCode::Network))
    }
}

#[test]
fn my_words_said_to_a_question_that_was_not_saved_stay_in_the_transcript_only() {
    let (fail, held) = std::sync::mpsc::channel();
    let r = rig(|d| d.hints = Arc::new(FailsLater(Mutex::new(held))));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    r.session.ask(brief(Some("q"))).unwrap();
    let t = now_mono_ns() / 1_000_000_000 + 1;
    r.session.inject_stt(ev(Stream::Me, 1, t, t + 1, "мой ответ"));
    fail.send(()).unwrap();
    wait_llm_end(&rx);
    r.session.stop().unwrap();
    let entries = r.store.entries.lock().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| matches!(e, CallEntry::Final { event } if event.text == "мой ответ")),
        "{entries:?}"
    );
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e, CallEntry::Qa { .. } | CallEntry::MyAnswer { .. })),
        "{entries:?}"
    );
}

type SttSinks = Arc<Mutex<Vec<(Stream, Arc<dyn SttSink>)>>>;
struct ProbeFactory(SttSinks);
struct Probe(lowk_stt::FakeEngine, Stream, SttSinks);
impl lowk_stt::SttEngine for Probe {
    fn descriptor(&self) -> &EngineDescriptor {
        self.0.descriptor()
    }
    fn start(&mut self, cfg: &lowk_stt::SttConfig, sink: Arc<dyn SttSink>) -> Result<()> {
        self.2.lock().unwrap().push((self.1, sink.clone()));
        self.0.start(cfg, sink)
    }
    fn push(&mut self, _: &Frame16k) -> Result<()> {
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        let sink = self
            .2
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.0 == self.1)
            .map(|s| s.1.clone());
        if let Some(sink) = sink {
            let text = match self.1 {
                Stream::Me => "what I was saying",
                _ => "another line from the other side",
            };
            sink.emit(ev(self.1, 7, 1, 2, text));
        }
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.0.stop()
    }
    fn backlog_ms(&self) -> u32 {
        0
    }
}
impl lowk_stt::SttEngineFactory for ProbeFactory {
    fn descriptor(&self) -> EngineDescriptor {
        lowk_stt::FakeEngineFactory.descriptor()
    }
    fn fitness(&self, hw: &HwInfo) -> Fitness {
        lowk_stt::FakeEngineFactory.fitness(hw)
    }
    fn create(&self, stream: Stream) -> Result<Box<dyn lowk_stt::SttEngine>> {
        Ok(Box::new(Probe(
            lowk_stt::FakeEngine::new(stream),
            stream,
            self.0.clone(),
        )))
    }
    fn assets(&self) -> Vec<lowk_platform::download::DownloadSpec> {
        vec![]
    }
}
fn probe_rig() -> (Rig, SttSinks) {
    let sinks = SttSinks::default();
    let theirs = sinks.clone();
    let r = rig(|d| {
        let mut reg = lowk_stt::EngineRegistry::default();
        reg.register(Box::new(ProbeFactory(theirs)));
        d.stt = Arc::new(reg);
    });
    (r, sinks)
}

#[test]
fn pause_closes_the_open_sentence_of_both_streams() {
    let (r, _) = probe_rig();
    r.session.start(opts(false)).unwrap();
    r.session.pause().unwrap();
    assert_eq!(finals_of(&r, Stream::Me), 1);
    assert_eq!(finals_of(&r, Stream::System), 1);
    r.session.resume().unwrap();
    r.session.pause().unwrap();
    r.session.stop().unwrap();
    assert_eq!(r.session.phase(), SessionPhase::Idle);
}

#[test]
fn the_pause_key_pauses_and_resumes_a_call_and_does_nothing_without_one() {
    let r = rig(|_| {});
    r.session.toggle_pause().unwrap();
    assert_eq!(r.session.phase(), SessionPhase::Idle);
    r.session.start(opts(false)).unwrap();
    r.session.toggle_pause().unwrap();
    assert_eq!(r.session.phase(), SessionPhase::Paused);
    r.session.toggle_pause().unwrap();
    assert_eq!(r.session.phase(), SessionPhase::Recording);
    r.session.stop().unwrap();
    r.session.toggle_pause().unwrap();
    assert_eq!(r.session.phase(), SessionPhase::Idle);
}

#[test]
fn a_resumed_call_does_not_count_the_pause_against_the_answer_time() {
    let r = rig(|d| d.hints = Arc::new(StubHints("Да.".into())));
    let rx = r.session.subscribe();
    r.session.start(opts(false)).unwrap();
    let qa_id = r.session.ask(brief(None)).unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(5)).expect("llm done"),
        AppEvent::Llm(LlmEvent::Done { .. })
    ) {}
    r.session.pause().unwrap();
    let paused = now_mono_ns();
    while now_mono_ns() == paused {}
    let pause_at_least = now_mono_ns() - paused;
    r.session.resume().unwrap();
    let mut late = ev(Stream::Me, 1, 0, 0, "после паузы");
    late.t_audio_end_ns = r.session.qa_records()[0].armed_at + 180_000_000_000 + pause_at_least - 1;
    late.t_start_ns = late.t_audio_end_ns - 1_000_000_000;
    late.t_emit_ns = late.t_audio_end_ns;
    r.session.inject_stt(late);
    assert_eq!(r.session.my_answer(&qa_id).as_deref(), Some("после паузы"));
    r.session.stop().unwrap();
}

#[test]
fn recognition_that_ends_for_good_is_marked_in_the_call_once_per_stream() {
    let (r, sinks) = probe_rig();
    r.session.start(opts(false)).unwrap();
    let before = marker_texts(&r).len();
    let fail = |stream: Stream, recoverable: bool| {
        for (s, sink) in sinks.lock().unwrap().iter() {
            if *s == stream {
                sink.error(SttError {
                    stream,
                    message: "gone".into(),
                    recoverable,
                    code: None,
                    service: None,
                });
            }
        }
    };
    fail(Stream::System, true);
    assert_eq!(marker_texts(&r).len(), before);
    fail(Stream::System, false);
    fail(Stream::System, false);
    fail(Stream::Me, false);
    assert_eq!(
        marker_texts(&r)[before..],
        [
            "Конец речи собеседника не распознан",
            "Конец вашей речи не распознан"
        ]
    );
    r.session.stop().unwrap();
}
