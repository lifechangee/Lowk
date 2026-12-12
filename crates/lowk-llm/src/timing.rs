//! Per-request timing record of the streaming client. Sizes and durations only: never prompt,
//! transcript or answer text, never keys. `OpenAiClient::complete_timed` returns one next to the
//! result (also for cancel and error), and the Ask flow merges it with its own phases into the
//! single "ask timing" log line.
use lowk_types::LlmUsage;

/// Estimated state of the pooled HTTPS connection when the final attempt started. ureq does not
/// say whether a connection was reused, so this is derived from the idle age of the client's last
/// network activity versus the pool's `max_idle_age` (an estimate, hence the name).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PoolState {
    /// Another request or a warm-up finished on this client within the pool's idle age.
    Warm,
    /// First request of this client, or idle for longer than the pool keeps a connection.
    Cold,
    #[default]
    Unknown,
}

impl PoolState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warm => "warm",
            Self::Cold => "cold",
            Self::Unknown => "unknown",
        }
    }
}

/// Everything in milliseconds is measured from the start of `complete_timed` (the moment the
/// request left the prompt builder) unless the name says otherwise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestTiming {
    pub kind: String,
    /// Model that answered, or the last one tried.
    pub model: String,
    pub provider: String,
    pub chunks: usize,
    /// HTTP attempts made, retries and the fallback model included.
    pub attempts: u32,
    pub fallback: bool,
    pub pool: PoolState,
    pub prompt_chars: usize,
    pub est_prompt_tokens: usize,
    pub body_bytes: usize,
    /// Serializing the ledger (to measure it and to build the body).
    pub serialize_ms: u64,
    /// When the final attempt started: time spent in earlier failed attempts and back-off waits.
    pub final_attempt_start_ms: u64,
    /// Final attempt: request sent -> response headers.
    pub connect_ms: u64,
    /// Start -> response headers of the final attempt (None: none arrived).
    pub headers_ms: Option<u64>,
    pub first_token_ms: Option<u64>,
    pub last_token_ms: Option<u64>,
    /// Start -> the call returned (done, cancel or error).
    pub total_ms: u64,
    pub output_chars: usize,
    pub usage: Option<LlmUsage>,
    /// `ok`, or the error code (`LlmCancelled` for a cancel).
    pub outcome: String,
}

impl RequestTiming {
    /// Waiting for the first token after the headers (provider prefill + queue).
    pub fn first_token_after_headers_ms(&self) -> Option<u64> {
        Some(self.first_token_ms?.saturating_sub(self.headers_ms?))
    }

    /// First token -> last token (generation and network transfer of the answer).
    pub fn generation_ms(&self) -> Option<u64> {
        Some(self.last_token_ms?.saturating_sub(self.first_token_ms?))
    }

    pub fn log(&self) {
        let (prompt_tokens, cached_tokens, output_tokens) = self.usage.as_ref().map_or((0, 0, 0), |u| {
            (u.prompt_tokens, u.cached_tokens, u.completion_tokens)
        });
        tracing::info!(
            kind = %self.kind, model = %self.model, provider = %self.provider,
            attempt = self.attempts, fallback = self.fallback, pool = self.pool.as_str(),
            prompt_chars = self.prompt_chars, est_prompt_tokens = self.est_prompt_tokens,
            body_bytes = self.body_bytes, serialize_ms = self.serialize_ms, chunks = self.chunks,
            retry_ms = self.final_attempt_start_ms, connect_ms = self.connect_ms,
            headers_ms = self.headers_ms.unwrap_or(0),
            ttft_ms = self.first_token_ms.unwrap_or(0), last_token_ms = self.last_token_ms.unwrap_or(0),
            total_ms = self.total_ms, output_chars = self.output_chars,
            prompt_tokens, cached_tokens, output_tokens, outcome = self.outcome.as_str(),
            "llm request finished"
        );
    }
}

/// Mutable bookkeeping while attempts run (private to the client).
pub(crate) struct Trace {
    pub t0: std::time::Instant,
    pub attempts: u32,
    pub attempt_start_ms: u64,
    pub connect_ms: u64,
    pub headers_ms: Option<u64>,
    pub pool: PoolState,
    pub body_bytes: usize,
    pub serialize_ms: u64,
    pub fallback_model: Option<String>,
}

impl Trace {
    pub fn new(t0: std::time::Instant) -> Self {
        Self {
            t0,
            attempts: 0,
            attempt_start_ms: 0,
            connect_ms: 0,
            headers_ms: None,
            pool: PoolState::Unknown,
            body_bytes: 0,
            serialize_ms: 0,
            fallback_model: None,
        }
    }

    pub fn begin_attempt(&mut self, pool: PoolState) {
        self.attempts += 1;
        self.attempt_start_ms = self.t0.elapsed().as_millis() as u64;
        self.connect_ms = 0;
        self.headers_ms = None;
        self.pool = pool;
    }
}
