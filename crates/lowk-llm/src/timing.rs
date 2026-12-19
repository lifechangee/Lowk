use lowk_types::LlmUsage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PoolState {
    Warm,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestTiming {
    pub kind: String,
    pub model: String,
    pub provider: String,
    pub chunks: usize,
    pub attempts: u32,
    pub fallback: bool,
    pub pool: PoolState,
    pub prompt_chars: usize,
    pub est_prompt_tokens: usize,
    pub body_bytes: usize,
    pub serialize_ms: u64,
    pub final_attempt_start_ms: u64,
    pub connect_ms: u64,
    pub headers_ms: Option<u64>,
    pub first_token_ms: Option<u64>,
    pub last_token_ms: Option<u64>,
    pub total_ms: u64,
    pub output_chars: usize,
    pub usage: Option<LlmUsage>,
    pub outcome: String,
}

impl RequestTiming {
    pub fn first_token_after_headers_ms(&self) -> Option<u64> {
        Some(self.first_token_ms?.saturating_sub(self.headers_ms?))
    }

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
