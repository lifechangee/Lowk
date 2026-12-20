use lowk_llm::mock::{MockServer, Reply};
use lowk_llm::{ChatLedger, ChatOptions, LlmConfig, OpenAiClient, ProviderKind};
use lowk_types::ErrorCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {}", event.metadata().name(), visitor.0.join(" ")));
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

const KEY: &str = "sk-or-test-SECRET-123";

fn cfg(server: &MockServer) -> LlmConfig {
    let mut c = LlmConfig::new(
        ProviderKind::OpenRouter,
        server.base_url(),
        "deepseek/deepseek-v4.1-flash-1017",
    )
    .with_key(Some(KEY.into()));
    c.retry_backoff = Duration::from_millis(10);
    c.first_token_timeout = Duration::from_secs(5);
    c.idle_timeout = Duration::from_millis(400);
    c
}

fn ledger() -> ChatLedger {
    let mut l = ChatLedger::new();
    l.append_system("sys");
    l.append_user("Привет");
    l
}

#[test]
fn request_timing_fields_are_logged_for_success_fallback_and_cancel() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let subscriber = LogCapture(lines.clone());
    tracing::subscriber::with_default(subscriber, || {
        tracing::callsite::rebuild_interest_cache();
        let success = MockServer::scripted(vec![Reply::answer(&["ok"])]);
        let client = OpenAiClient::new(cfg(&success));
        client
            .complete_kind("ask", &ledger(), &ChatOptions::default(), &mut |_| {}, &|| true)
            .unwrap();

        let fallback = MockServer::scripted(vec![Reply::json(500, "{}"), Reply::answer(&["fb"])]);
        let mut config = cfg(&fallback);
        config.max_retries = 0;
        config.fallback_model = Some("backup-model".into());
        let client = OpenAiClient::new(config);
        client
            .complete_kind(
                "complement",
                &ledger(),
                &ChatOptions::default(),
                &mut |_| {},
                &|| true,
            )
            .unwrap();

        let cancel = MockServer::scripted(vec![Reply::answer(&["never shown"])]);
        let client = OpenAiClient::new(cfg(&cancel));
        let err = client
            .complete_kind("ask", &ledger(), &ChatOptions::default(), &mut |_| {}, &|| false)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LlmCancelled);
    });
    let all = lines.lock().unwrap().join("\n");
    assert!(all.contains("llm request finished"));
    assert!(
        all.contains("prompt_chars=")
            && all.contains("connect_ms=")
            && all.contains("ttft_ms=")
            && all.contains("total_ms=")
            && all.contains("output_chars=")
    );
    assert!(all.contains("fallback=true") && all.contains("outcome=\"ok\""));
    assert!(all.contains("LlmCancelled"), "{all}");
}

fn captured<T>(f: impl FnOnce() -> T) -> (T, String) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let out = tracing::subscriber::with_default(LogCapture(lines.clone()), || {
        tracing::callsite::rebuild_interest_cache();
        f()
    });
    let all = lines.lock().unwrap().join("\n");
    (out, all)
}

fn finished_lines(all: &str) -> Vec<&str> {
    all.lines()
        .filter(|l| l.contains("llm request finished"))
        .collect()
}

fn field(line: &str, name: &str) -> u64 {
    let pat = format!("{name}=");
    let at = line
        .split(' ')
        .find_map(|w| w.strip_prefix(pat.as_str()))
        .unwrap_or_else(|| panic!("no {name} in {line}"));
    at.trim_matches('"')
        .parse()
        .unwrap_or_else(|_| panic!("{name}={at} in {line}"))
}

fn slow_answer() -> Reply {
    let mut pieces = vec![": OPENROUTER PROCESSING\n\n".to_string()];
    pieces.extend(lowk_llm::mock::sse_answer(&["one ", "two ", "three"]));
    Reply::Sse {
        pieces,
        piece_delay: Duration::from_millis(25),
        hang_after: false,
    }
}

#[test]
fn timing_record_is_monotonic_split_and_free_of_text() {
    let server = MockServer::scripted(vec![slow_answer(), slow_answer()]);
    let client = OpenAiClient::new(cfg(&server));
    let ((first, second), all) = captured(|| {
        let a = client.complete_timed("ask", 2, &ledger(), &ChatOptions::default(), &mut |_| {}, &|| {
            true
        });
        let b = client.complete_timed("ask", 2, &ledger(), &ChatOptions::default(), &mut |_| {}, &|| {
            true
        });
        (a, b)
    });
    let (res, t) = first;
    assert_eq!(res.unwrap().text, "one two three");
    assert_eq!(t.outcome, "ok");
    assert_eq!((t.attempts, t.fallback), (1, false));
    let (h, f, l) = (
        t.headers_ms.unwrap(),
        t.first_token_ms.unwrap(),
        t.last_token_ms.unwrap(),
    );
    assert!(h <= f && f <= l && l <= t.total_ms, "{t:?}");
    assert!(l - f >= 20, "pieces are 25 ms apart: {t:?}");
    assert_eq!(t.generation_ms(), Some(l - f));
    assert!(t.prompt_chars > 0 && t.est_prompt_tokens > 0 && t.body_bytes > t.prompt_chars);
    assert_eq!(t.output_chars, "one two three".len());
    assert!(t.usage.is_some(), "the stub reports usage");
    assert_eq!(t.pool, lowk_llm::PoolState::Cold);
    assert_eq!(second.1.pool, lowk_llm::PoolState::Warm);
    assert!(second.0.is_ok());
    let lines = finished_lines(&all);
    assert_eq!(lines.len(), 2, "{all}");
    for k in [
        "headers_ms",
        "ttft_ms",
        "last_token_ms",
        "total_ms",
        "retry_ms",
        "serialize_ms",
        "prompt_tokens",
        "output_tokens",
        "est_prompt_tokens",
    ] {
        field(lines[0], k);
    }
    assert!(
        lines[0].contains("pool=\"cold\"") && lines[1].contains("pool=\"warm\""),
        "{all}"
    );
    assert!(field(lines[0], "headers_ms") <= field(lines[0], "ttft_ms"));
    assert!(field(lines[0], "ttft_ms") <= field(lines[0], "last_token_ms"));
    assert!(field(lines[0], "last_token_ms") <= field(lines[0], "total_ms"));
    for secret in [KEY, "Привет", "one two", "three"] {
        assert!(!all.contains(secret), "{secret} leaked into the log: {all}");
    }
}

#[test]
fn timing_record_for_cancel_after_the_first_token() {
    let server = MockServer::scripted(vec![Reply::stall_after(&["part"])]);
    let client = OpenAiClient::new(cfg(&server));
    let stop = std::sync::atomic::AtomicBool::new(false);
    let ((res, t), all) = captured(|| {
        client.complete_timed(
            "ask",
            0,
            &ledger(),
            &ChatOptions::default(),
            &mut |_| stop.store(true, std::sync::atomic::Ordering::SeqCst),
            &|| !stop.load(std::sync::atomic::Ordering::SeqCst),
        )
    });
    assert_eq!(res.unwrap_err().code, ErrorCode::LlmCancelled);
    assert_eq!(t.outcome, "LlmCancelled");
    let (h, f, l) = (
        t.headers_ms.unwrap(),
        t.first_token_ms.unwrap(),
        t.last_token_ms.unwrap(),
    );
    assert!(h <= f && f <= l && l <= t.total_ms, "{t:?}");
    assert!(t.total_ms < 2000, "a cancel returns promptly: {t:?}");
    assert_eq!(t.output_chars, 0, "no finished answer");
    let lines = finished_lines(&all);
    assert_eq!(lines.len(), 1, "{all}");
    assert!(lines[0].contains("outcome=\"LlmCancelled\""), "{all}");
    assert!(!all.contains("part"), "answer text leaked: {all}");
}

#[test]
fn timing_record_for_errors_and_retries() {
    let server = MockServer::scripted(vec![Reply::json(500, "{}")]);
    let mut c = cfg(&server);
    c.max_retries = 0;
    let client = OpenAiClient::new(c);
    let ((res, t), all) = captured(|| {
        client.complete_timed("ask", 0, &ledger(), &ChatOptions::default(), &mut |_| {}, &|| {
            true
        })
    });
    assert_eq!(res.unwrap_err().code, ErrorCode::LlmProvider);
    assert_eq!(t.outcome, "LlmProvider");
    assert_eq!(t.attempts, 1);
    assert!(t.first_token_ms.is_none() && t.last_token_ms.is_none());
    assert!(t.headers_ms.unwrap() <= t.total_ms);
    assert_eq!(finished_lines(&all).len(), 1, "{all}");

    let server = MockServer::scripted(vec![Reply::json(503, "{}"), Reply::answer(&["ok"])]);
    let client = OpenAiClient::new(cfg(&server));
    let ((res, t), all) = captured(|| {
        client.complete_timed("ask", 0, &ledger(), &ChatOptions::default(), &mut |_| {}, &|| {
            true
        })
    });
    assert_eq!(res.unwrap().text, "ok");
    assert_eq!(t.attempts, 2);
    assert!(t.final_attempt_start_ms >= 10, "back-off is counted: {t:?}");
    assert!(t.headers_ms.unwrap() >= t.final_attempt_start_ms);
    assert!(t.first_token_ms.unwrap() >= t.headers_ms.unwrap());
    let lines = finished_lines(&all);
    assert_eq!(lines.len(), 1, "{all}");
    assert!(field(lines[0], "retry_ms") >= 10);

    let server = MockServer::start(|_, _| Reply::answer(&["unused"]));
    let mut c = cfg(&server);
    c.api_key = None;
    let client = OpenAiClient::new(c);
    let ((res, t), _) = captured(|| {
        client.complete_timed("ask", 0, &ledger(), &ChatOptions::default(), &mut |_| {}, &|| {
            true
        })
    });
    assert_eq!(res.unwrap_err().code, ErrorCode::ApiKeyMissing);
    assert_eq!((t.attempts, t.outcome.as_str()), (0, "ApiKeyMissing"));
    assert!(server.requests().is_empty());
}

#[test]
fn a_single_attempt_request_neither_retries_nor_falls_back() {
    let server = MockServer::scripted(vec![Reply::json(500, "{}"), Reply::answer(&["paid for nothing"])]);
    let mut config = cfg(&server);
    config.max_retries = 1;
    config.fallback_model = Some("backup-model".into());
    let client = OpenAiClient::new(config);
    let opts = ChatOptions {
        single_attempt: true,
        ..ChatOptions::default()
    };
    assert!(client
        .complete_kind("presend", &ledger(), &opts, &mut |_| {}, &|| true)
        .is_err());
    let retried = client.complete_kind("ask", &ledger(), &ChatOptions::default(), &mut |_| {}, &|| true);
    assert!(retried.is_ok(), "the unused scripted answer must still be there");
}
