//! One timing line per Ask answer: from the moment the ask was triggered to the last token (or the
//! cancel / error), split into our own time (policy check, screenshot grab and encode, retrieval,
//! prompt build, inline compaction, request serialization) and network / provider time (retries,
//! connect + headers, wait for the first token, generation). Sizes and durations only: no
//! transcript, document, prompt or answer text, no keys.
use lowk_llm::{estimate_text_tokens, PromptSizes, RequestTiming};
use lowk_session::{AskPhases, HintRequest};
use std::time::Instant;

/// Collected while one Ask is generated (see `LlmHints::generate_ex`).
pub struct AskRecord {
    pub qa_id: String,
    pub template: String,
    pub provider: String,
    pub model: String,
    pub first_turn: bool,
    /// `reasoning` flag sent to the model (thinking tokens are not shown, but delay the first visible one).
    pub reasoning: bool,
    pub max_tokens: u32,
    pub phases: AskPhases,
    /// The trigger moment (the session's `asked_at`; the start of generation when unknown).
    pub origin: Instant,
    /// Trigger -> the model request starts.
    pub pre_ms: Option<u64>,
    pub route_ms: u64,
    pub image_encode_ms: u64,
    pub prompt_build_ms: u64,
    pub compact_ms: u64,
    pub delta_lines: usize,
    pub delta_chars: usize,
    pub history_msgs: usize,
    pub history_chars: usize,
    /// Earlier turns of this call's conversation that still carry a screenshot.
    pub history_images: usize,
    pub image_bytes: usize,
    pub sizes: Option<PromptSizes>,
    /// The record of the last HTTP request (`None`: the Ask failed before any request).
    pub timing: Option<RequestTiming>,
}

impl AskRecord {
    pub fn new(req: &HintRequest) -> Self {
        Self {
            qa_id: req.qa_id.to_string(),
            template: req.template_id.clone(),
            provider: String::new(),
            model: String::new(),
            first_turn: req.first_turn,
            reasoning: false,
            max_tokens: 0,
            phases: req.phases,
            origin: req.phases.asked_at.unwrap_or_else(Instant::now),
            pre_ms: None,
            route_ms: 0,
            image_encode_ms: 0,
            prompt_build_ms: 0,
            compact_ms: 0,
            delta_lines: 0,
            delta_chars: 0,
            history_msgs: 0,
            history_chars: 0,
            history_images: 0,
            image_bytes: 0,
            sizes: None,
            timing: None,
        }
    }

    /// The numbers of the line. `outcome` is `ok`, `cancelled` or the error code.
    pub fn compute(&self, outcome: &str) -> AskTiming {
        let now = self.origin.elapsed().as_millis() as u64;
        let t = self.timing.clone().unwrap_or_default();
        let pre = self.pre_ms.unwrap_or(now);
        let got_token = t.first_token_ms.is_some();
        let ours_known = self.phases.preflight_ms
            + self.phases.shots_ms
            + self.phases.retrieval_ms
            + self.route_ms
            + self.image_encode_ms
            + self.prompt_build_ms
            + self.compact_ms;
        let (ask_to_done, net) = if self.timing.is_some() {
            (pre + t.total_ms, t.total_ms.saturating_sub(t.serialize_ms))
        } else {
            (now, 0)
        };
        let sizes = self.sizes.clone().unwrap_or_default();
        let sections = sizes
            .sections()
            .iter()
            .filter(|(_, c)| *c > 0)
            .map(|(n, c)| format!("{n}={c}c/{}t", estimate_text_tokens(*c)))
            .chain((sizes.images > 0).then(|| format!("screenshots={}x/{}B", sizes.images, self.image_bytes)))
            .collect::<Vec<_>>()
            .join(" ");
        AskTiming {
            outcome: outcome.to_string(),
            got_token,
            ask_to_first_token_ms: t.first_token_ms.map(|f| pre + f).unwrap_or(0),
            ask_to_done_ms: ask_to_done,
            ours_ms: pre + t.serialize_ms,
            net_ms: net,
            pre_ms: pre,
            pre_other_ms: pre.saturating_sub(ours_known),
            retry_ms: t.final_attempt_start_ms,
            connect_ms: t.connect_ms,
            wait_first_token_ms: t.first_token_after_headers_ms().unwrap_or(0),
            gen_ms: t.generation_ms().unwrap_or(0),
            history_system_chars: lowk_llm::SYSTEM_PROMPT.chars().count(),
            sections,
            turn_chars: sizes.message,
            t,
        }
    }

    pub fn log(&self, outcome: &str) {
        let a = self.compute(outcome);
        let t = &a.t;
        let (prompt_tokens, cached_tokens, output_tokens) = t.usage.as_ref().map_or((0, 0, 0), |u| {
            (u.prompt_tokens, u.cached_tokens, u.completion_tokens)
        });
        tracing::info!(
            qa = %self.qa_id, template = %self.template, outcome = a.outcome.as_str(), first_turn = self.first_turn,
            reasoning = self.reasoning, max_tokens = self.max_tokens,
            provider = %self.provider, model = %t.model, pool = t.pool.as_str(),
            attempts = t.attempts, fallback = t.fallback, got_token = a.got_token,
            ask_to_first_token_ms = a.ask_to_first_token_ms, ask_to_done_ms = a.ask_to_done_ms,
            ours_ms = a.ours_ms, net_ms = a.net_ms,
            pre_ms = a.pre_ms, preflight_ms = self.phases.preflight_ms, shots_ms = self.phases.shots_ms,
            retrieval_ms = self.phases.retrieval_ms, route_ms = self.route_ms,
            image_encode_ms = self.image_encode_ms, prompt_build_ms = self.prompt_build_ms,
            compact_ms = self.compact_ms, pre_other_ms = a.pre_other_ms, serialize_ms = t.serialize_ms,
            retry_ms = a.retry_ms, connect_ms = a.connect_ms, headers_ms = t.headers_ms.unwrap_or(0),
            wait_first_token_ms = a.wait_first_token_ms, gen_ms = a.gen_ms,
            est_prompt_tokens = t.est_prompt_tokens, prompt_chars = t.prompt_chars, body_bytes = t.body_bytes,
            turn_chars = a.turn_chars, sections = %a.sections,
            system_chars = a.history_system_chars, history_msgs = self.history_msgs,
            history_chars = self.history_chars, history_screenshots = self.history_images,
            transcript_lines = self.delta_lines, transcript_chars = self.delta_chars, chunks = t.chunks,
            screenshots = self.sizes.as_ref().map_or(0, |s| s.images), screenshot_bytes = self.image_bytes,
            prompt_tokens, cached_tokens, output_tokens, output_chars = t.output_chars,
            "ask timing"
        );
    }
}

/// The computed numbers of one ask line (all milliseconds counted from the ask trigger unless the
/// name says otherwise).
#[derive(Clone, Debug, PartialEq)]
pub struct AskTiming {
    pub outcome: String,
    pub got_token: bool,
    pub ask_to_first_token_ms: u64,
    pub ask_to_done_ms: u64,
    /// Our own time: everything before the request plus serializing it.
    pub ours_ms: u64,
    /// Network and provider time: the request from serialized body to the end of the stream.
    pub net_ms: u64,
    /// Trigger -> the request starts.
    pub pre_ms: u64,
    /// `pre_ms` not explained by the measured phases (thread start, locks, settings, queueing).
    pub pre_other_ms: u64,
    pub retry_ms: u64,
    pub connect_ms: u64,
    pub wait_first_token_ms: u64,
    pub gen_ms: u64,
    pub history_system_chars: usize,
    pub sections: String,
    pub turn_chars: usize,
    pub t: RequestTiming,
}
