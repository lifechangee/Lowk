//! The "ask timing" log line: one per Ask answer, with the split between our own time and the
//! network / provider time, for success, cancel and error. Its own test binary: tracing caches
//! call-site interest process-wide, so a capturing subscriber next to tests that run without one
//! misses events. Offline: a local mock server stands in for the provider.
use lowk_app::m2::hints::LlmHints;
use lowk_app::m2::{Env, StaticKey};
use lowk_index::embedder::models::ModelStore;
use lowk_llm::mock::{MockServer, Reply};
use lowk_session::{AskPhases, HintGenerator, HintRequest};
use lowk_store::{FileSettingsStore, Vault};
use lowk_types::*;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct LogCapture(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for LogCapture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut visitor = Fields(Vec::new());
        event.record(&mut visitor);
        self.0.lock().unwrap().push(visitor.0.join(" "));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

struct Fields(Vec<String>);
impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }
}

struct Quiet;
impl EventSink for Quiet {
    fn emit(&self, _ev: AppEvent) {}
}

struct Rig {
    dir: std::path::PathBuf,
    hints: LlmHints,
}
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(name: &str, base_url: String) -> Rig {
    let dir = std::env::temp_dir().join(format!("lowk-ask-timing-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let settings = Arc::new(FileSettingsStore::open(&dir.join("data")).unwrap());
    settings
        .patch(SettingsPatch(
            serde_json::json!({ "llm": { "base_url": base_url } }),
        ))
        .unwrap();
    let env = Env {
        settings: settings as Arc<dyn SettingsStore>,
        sink: Arc::new(Quiet),
        keys: Arc::new(StaticKey(Some("sk-test-SECRET-key".into()))),
        models: ModelStore::new(dir.join("models")),
        embed_worker: None,
    };
    let vault = Vault::open(&dir.join("vault")).unwrap();
    let hints = LlmHints::new(env, Arc::new(RwLock::new(Some(vault))));
    Rig { dir, hints }
}

const TYPED: &str = "Какой секретный вопрос про бюджет?";

fn request(call: CallId, first: bool, images: Vec<QueuedImage>) -> HintRequest {
    HintRequest {
        qa_id: Ulid::new(),
        template_id: TEMPLATE_BRIEF.into(),
        question: TYPED.into(),
        typed_text: Some(TYPED.into()),
        delta: vec![TranscriptLine {
            seq: 1,
            stream: Stream::System,
            offset_s: 65,
            text: "секретная реплика собеседника".into(),
            is_final: true,
        }],
        pack: ContextPack::default(),
        cite_docs: vec![],
        first_turn: first,
        sent_chunk_ids: vec![],
        folder: FolderRef::Unsorted,
        call: Some(call),
        cancelled: Arc::new(AtomicBool::new(false)),
        my_answer: None,
        images,
        vision_template: false,
        phases: AskPhases {
            asked_at: Some(Instant::now()),
            preflight_ms: 1,
            shots_ms: 2,
            retrieval_ms: 3,
        },
    }
}

fn shot(id: u64) -> QueuedImage {
    let (w, h) = (400u32, 300u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(&[(x % 251) as u8, (y % 241) as u8, ((x * y) % 239) as u8, 255]);
        }
    }
    QueuedImage {
        id,
        index: 0,
        primary: true,
        width: w,
        height: h,
        png: Arc::new(lowk_capture::encode_png(&px, w, h).unwrap()),
    }
}

fn captured<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let out = tracing::subscriber::with_default(LogCapture(lines.clone()), || {
        tracing::callsite::rebuild_interest_cache();
        f()
    });
    let all = lines.lock().unwrap().clone();
    (out, all)
}

fn ask_lines(all: &[String]) -> Vec<&String> {
    all.iter().filter(|l| l.contains("message=ask timing")).collect()
}

fn num(line: &str, name: &str) -> u64 {
    let pat = format!("{name}=");
    let v = line
        .split(' ')
        .find_map(|w| w.strip_prefix(pat.as_str()))
        .unwrap_or_else(|| panic!("no {name} in {line}"));
    v.trim_matches('"')
        .parse()
        .unwrap_or_else(|_| panic!("{name}={v}"))
}

fn assert_no_content(all: &[String]) {
    let joined = all.join("\n");
    for secret in [
        TYPED,
        "секретная реплика",
        "SECRET-key",
        "streamed words",
        "Answer text",
    ] {
        assert!(
            !joined.contains(secret),
            "{secret:?} leaked into the log:\n{joined}"
        );
    }
}

#[test]
fn one_ask_line_for_a_streamed_answer_with_the_ours_vs_network_split() {
    let mut pieces = vec![": OPENROUTER PROCESSING\n\n".to_string()];
    pieces.extend(lowk_llm::mock::sse_answer(&[
        "Answer ",
        "text ",
        "streamed words",
    ]));
    let srv = MockServer::start(move |_, _| Reply::Sse {
        pieces: pieces.clone(),
        piece_delay: Duration::from_millis(20),
        hang_after: false,
    });
    let r = rig("ok", srv.base_url());
    let req = request(Ulid::new(), true, vec![]);
    std::thread::sleep(Duration::from_millis(30)); // our own time before the request
    let (res, all) = captured(|| r.hints.generate_ex(&req, &mut |_, _| {}, &mut |_| {}));
    assert!(res.is_ok());
    let lines = ask_lines(&all);
    assert_eq!(lines.len(), 1, "exactly one ask line per answer: {all:#?}");
    let l = lines[0];
    println!("{l}");
    assert!(
        l.contains("outcome=\"ok\"") && l.contains("template=brief"),
        "{l}"
    );
    let (first, done) = (num(l, "ask_to_first_token_ms"), num(l, "ask_to_done_ms"));
    let (pre, ours, net) = (num(l, "pre_ms"), num(l, "ours_ms"), num(l, "net_ms"));
    assert!(pre >= 30, "the 30 ms before generation count as ours: {l}");
    assert!(first >= pre && first <= done, "monotonic: {l}");
    assert!(done >= pre + num(l, "gen_ms"), "{l}");
    assert!(ours >= pre && net > 0, "{l}");
    // the parts add up to the whole (± a few ms of bookkeeping between the clocks)
    assert!(
        done.abs_diff(ours + net) <= 5,
        "ours {ours} + net {net} vs done {done}: {l}"
    );
    assert!(num(l, "gen_ms") >= 20, "tokens arrive 20 ms apart: {l}");
    for k in [
        "preflight_ms",
        "shots_ms",
        "retrieval_ms",
        "route_ms",
        "image_encode_ms",
        "prompt_build_ms",
        "compact_ms",
        "serialize_ms",
        "connect_ms",
        "est_prompt_tokens",
        "prompt_chars",
        "history_msgs",
        "transcript_chars",
        "output_chars",
        "prompt_tokens",
        "output_tokens",
    ] {
        num(l, k);
    }
    assert_eq!(num(l, "retrieval_ms"), 3);
    assert!(l.contains("pool=\"cold\"") && l.contains("sections="), "{l}");
    assert!(l.contains("transcript="), "per-section sizes: {l}");
    assert_no_content(&all);
    // the client's own per-request line still exists next to it
    assert!(all.iter().any(|l| l.contains("message=llm request finished")));
}

#[test]
fn ask_line_for_cancel_and_for_error() {
    // cancel while streaming
    let srv = MockServer::start(|_, _| Reply::stall_after(&["Answer text"]));
    let r = rig("cancel", srv.base_url());
    let req = request(Ulid::new(), true, vec![]);
    let flag = req.cancelled.clone();
    let (res, all) = captured(|| {
        r.hints
            .generate_ex(&req, &mut |_, _| {}, &mut |_| flag.store(true, Ordering::SeqCst))
    });
    assert_eq!(res.unwrap_err().code, ErrorCode::LlmCancelled);
    let lines = ask_lines(&all);
    assert_eq!(lines.len(), 1, "{all:#?}");
    assert!(
        lines[0].contains("outcome=\"cancelled\"") && lines[0].contains("got_token=true"),
        "{}",
        lines[0]
    );
    assert!(num(lines[0], "ask_to_first_token_ms") <= num(lines[0], "ask_to_done_ms"));
    assert_no_content(&all);

    // provider error before any token
    let srv = MockServer::start(|_, _| Reply::json(400, r#"{"error":{"message":"nope"}}"#));
    let r = rig("error", srv.base_url());
    let req = request(Ulid::new(), true, vec![]);
    let (res, all) = captured(|| r.hints.generate_ex(&req, &mut |_, _| {}, &mut |_| {}));
    assert!(res.is_err());
    let lines = ask_lines(&all);
    assert_eq!(lines.len(), 1, "{all:#?}");
    assert!(
        lines[0].contains("got_token=false") && !lines[0].contains("outcome=\"ok\""),
        "{}",
        lines[0]
    );
    assert_eq!(num(lines[0], "ask_to_first_token_ms"), 0);
    assert!(num(lines[0], "ask_to_done_ms") >= num(lines[0], "pre_ms"));
    assert_no_content(&all);
}

/// Documents what is sent today: a screenshot of one Ask stays in the conversation, so every later
/// Ask of the call uploads it again (until compaction). Proposed fix in docs/research.
#[test]
fn a_screenshot_stays_in_the_history_of_later_asks() {
    let srv = MockServer::start(|_, _| Reply::answer(&["ok"]));
    let r = rig("history-image", srv.base_url());
    let call = Ulid::new();
    r.hints
        .generate_ex(&request(call, true, vec![shot(1)]), &mut |_, _| {}, &mut |_| {})
        .unwrap();
    let (res, all) = captured(|| {
        r.hints
            .generate_ex(&request(call, false, vec![]), &mut |_, _| {}, &mut |_| {})
    });
    res.unwrap();
    let bodies = srv.chat_requests();
    assert_eq!(bodies.len(), 2);
    let images_in = |i: usize| bodies[i].body.matches("data:image/").count();
    assert_eq!(
        (images_in(0), images_in(1)),
        (1, 1),
        "the second request carries the first screenshot again"
    );
    assert!(bodies[1].body.len() > bodies[0].body.len());
    let l = ask_lines(&all)[0].clone();
    assert_eq!(num(&l, "history_screenshots"), 1, "{l}");
    assert!(l.contains("pool=\"warm\""), "second ask on the same client: {l}");
}
