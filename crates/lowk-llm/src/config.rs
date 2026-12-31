use crate::local::LocalTarget;
use lowk_types::LocalServerKind;
use lowk_types::{AppError, LlmProvider, LlmSettings};
use serde_json::{json, Map, Value};
use std::time::Duration;

pub const FALLBACK_MODEL: &str = lowk_types::DEFAULT_VISION_MODEL;

const ASK_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const ASK_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(15);
const ASK_REASONING_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(30);
const ASK_RETRIES: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    OpenRouter,
    Deepseek,
    Ollama,
    LmStudio,
    LlamaServer,
    Custom,
}

impl ProviderKind {
    pub fn named(self, err: AppError) -> AppError {
        match self {
            Self::OpenRouter => err.with_param("service", "OpenRouter"),
            Self::Deepseek => err.with_param("service", "DeepSeek"),
            _ => err,
        }
    }
}

impl From<LlmProvider> for ProviderKind {
    fn from(p: LlmProvider) -> Self {
        match p {
            LlmProvider::Openrouter => Self::OpenRouter,
            LlmProvider::Deepseek => Self::Deepseek,
            LlmProvider::Ollama => Self::Ollama,
            LlmProvider::Lmstudio => Self::LmStudio,
            LlmProvider::LlamaServer => Self::LlamaServer,
            LlmProvider::Custom => Self::Custom,
        }
    }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let auth = rest.split(['/', '?', '#']).next()?;
    let auth = auth.rsplit('@').next()?;
    let host = if let Some(v6) = auth.strip_prefix('[') {
        v6.split(']').next()?.to_string()
    } else {
        auth.split(':').next()?.to_string()
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub fn is_local_url(url: &str) -> bool {
    let Some(h) = host_of(url) else { return false };
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") || h == "::1" {
        return true;
    }
    let p: Vec<u8> = h.split('.').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 4 || h.split('.').count() != 4 {
        return false;
    }
    p[0] == 127 || p[0] == 10 || (p[0] == 192 && p[1] == 168) || (p[0] == 172 && (16..=31).contains(&p[1]))
}

pub fn stays_here(url: &str, model: &str) -> bool {
    let ollama_cloud = model.trim().rsplit_once(':').is_some_and(|(_, tag)| {
        let tag = tag.to_ascii_lowercase();
        tag == "cloud" || !tag.contains('/') && tag.ends_with("-cloud")
    });
    is_local_url(url) && !ollama_cloud
}

pub fn provider_url(s: &LlmSettings) -> String {
    let program = match s.provider {
        LlmProvider::Openrouter | LlmProvider::Custom => return s.base_url.clone(),
        LlmProvider::Deepseek => return lowk_types::DEFAULT_DEEPSEEK_URL.into(),
        LlmProvider::Ollama => LocalServerKind::Ollama,
        LlmProvider::Lmstudio => LocalServerKind::Lmstudio,
        LlmProvider::LlamaServer => LocalServerKind::LlamaServer,
    };
    let own = s.local_base_url.trim();
    if !own.is_empty() {
        return own.into();
    }
    if is_local_url(&s.base_url) {
        return s.base_url.clone();
    }
    LocalTarget::defaults()
        .iter()
        .find(|t| t.kind == program)
        .map(LocalTarget::base_url)
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct LlmConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub fallback_model: Option<String>,
    pub pinned_provider: Option<String>,
    pub pinned_only: bool,
    pub reasoning: bool,
    pub data_collection_deny: bool,
    pub session_id: Option<String>,
    pub connect_timeout: Duration,
    pub first_token_timeout: Duration,
    pub idle_timeout: Duration,
    pub total_timeout: Duration,
    pub max_retries: u32,
    pub retry_backoff: Duration,
    pub summary_part_chars: usize,
    pub summary_part_secs: u64,
    pub summary_notes_chars: usize,
    pub local_only: bool,
    pub gate: Option<lowk_types::SendGate>,
}

impl std::fmt::Debug for LlmConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmConfig")
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .field("pinned_provider", &self.pinned_provider)
            .finish_non_exhaustive()
    }
}

impl LlmConfig {
    pub fn new(kind: ProviderKind, base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            kind,
            base_url: base_url.into(),
            api_key: None,
            model: model.into(),
            fallback_model: None,
            pinned_provider: None,
            pinned_only: false,
            reasoning: false,
            data_collection_deny: false,
            session_id: None,
            connect_timeout: Duration::from_secs(10),
            first_token_timeout: Duration::from_secs(45),
            idle_timeout: Duration::from_secs(30),
            total_timeout: Duration::from_secs(300),
            max_retries: 2,
            retry_backoff: Duration::from_millis(300),
            summary_part_chars: 60_000,
            summary_part_secs: 1200,
            summary_notes_chars: 30_000,
            local_only: false,
            gate: None,
        }
    }

    pub fn with_key(mut self, key: Option<String>) -> Self {
        self.api_key = key.filter(|k| !k.trim().is_empty());
        self
    }

    pub fn for_ask(s: &LlmSettings, key: Option<String>, session_id: Option<String>) -> Self {
        let kind = ProviderKind::from(s.provider);
        let mut c = Self::new(kind, provider_url(s), s.model.clone()).with_key(key);
        if c.needs_key() {
            c.connect_timeout = ASK_CONNECT_TIMEOUT;
            c.max_retries = ASK_RETRIES;
        }
        c.set_reasoning(s.reasoning);
        c.data_collection_deny = s.data_collection_deny;
        c.session_id = session_id;
        c.pinned_provider = (kind == ProviderKind::OpenRouter)
            .then(|| s.pin_for(&s.model))
            .flatten();
        c.fallback_model = c.default_fallback();
        c
    }

    pub fn for_summary(s: &LlmSettings, key: Option<String>) -> Self {
        let kind = ProviderKind::from(s.provider);
        let mut c = Self::new(kind, provider_url(s), s.summary_model.clone()).with_key(key);
        c.data_collection_deny = s.data_collection_deny;
        c.pinned_provider = (kind == ProviderKind::OpenRouter)
            .then(|| s.pin_for(&s.summary_model))
            .flatten();
        c.fallback_model = c.default_fallback();
        c
    }

    pub fn set_reasoning(&mut self, on: bool) {
        self.reasoning = on;
        if self.needs_key() {
            self.first_token_timeout = if on {
                ASK_REASONING_FIRST_TOKEN_TIMEOUT
            } else {
                ASK_FIRST_TOKEN_TIMEOUT
            };
        }
    }

    fn default_fallback(&self) -> Option<String> {
        (self.kind == ProviderKind::OpenRouter && self.model != FALLBACK_MODEL)
            .then(|| FALLBACK_MODEL.to_string())
    }

    pub(crate) fn needs_key(&self) -> bool {
        matches!(self.kind, ProviderKind::OpenRouter | ProviderKind::Deepseek)
    }

    pub(crate) fn output_limit(&self, hosted: u32) -> Option<u32> {
        self.needs_key().then_some(hosted)
    }

    pub(crate) fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url.trim_end_matches('/'), path)
    }

    pub(crate) fn profile_fields(&self, model: &str, opts: &ChatOptions) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("model".into(), json!(model));
        m.insert("stream".into(), json!(true));
        m.insert("stream_options".into(), json!({ "include_usage": true }));
        if let Some(t) = opts.max_tokens {
            m.insert("max_tokens".into(), json!(t));
        }
        if let Some(t) = opts.temperature {
            m.insert("temperature".into(), json!(t));
        }
        match self.kind {
            ProviderKind::OpenRouter => {
                m.insert("reasoning".into(), json!({ "enabled": self.reasoning }));
                let mut p = Map::new();
                if model == self.model {
                    if let Some(up) = &self.pinned_provider {
                        p.insert("order".into(), json!([up]));
                        p.insert("allow_fallbacks".into(), json!(!self.pinned_only));
                    }
                }
                if self.data_collection_deny {
                    p.insert("data_collection".into(), json!("deny"));
                }
                if !p.is_empty() {
                    m.insert("provider".into(), Value::Object(p));
                }
                if let Some(s) = opts.session_id.as_ref().or(self.session_id.as_ref()) {
                    m.insert("session_id".into(), json!(s));
                }
            }
            ProviderKind::Ollama => {
                m.insert("keep_alive".into(), json!(-1));
            }
            ProviderKind::LlamaServer => {
                m.insert("cache_prompt".into(), json!(true));
            }
            ProviderKind::Deepseek => {
                let kind = if self.reasoning { "enabled" } else { "disabled" };
                m.insert("thinking".into(), json!({ "type": kind }));
            }
            ProviderKind::LmStudio | ProviderKind::Custom => {}
        }
        m
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChatOptions {
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub session_id: Option<String>,
    pub single_attempt: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_key() {
        let c = LlmConfig::new(ProviderKind::OpenRouter, "http://x/api/v1", "m")
            .with_key(Some("sk-or-secret".into()));
        assert!(!format!("{c:?}").contains("secret"));
    }

    fn worst_case_before_fallback(c: &LlmConfig) -> Duration {
        c.first_token_timeout * (c.max_retries + 1) + c.retry_backoff * c.max_retries
    }

    #[test]
    fn an_ask_reaches_the_fallback_model_within_about_half_a_minute() {
        let c = LlmConfig::for_ask(&LlmSettings::default(), Some("k".into()), None);
        assert!(worst_case_before_fallback(&c) <= Duration::from_secs(31));
        assert_eq!(c.max_retries, 1);
    }

    #[test]
    fn a_reasoning_ask_keeps_room_for_the_thinking_phase() {
        let mut c = LlmConfig::for_ask(&LlmSettings::default(), Some("k".into()), None);
        c.set_reasoning(true);
        assert!(c.first_token_timeout >= Duration::from_secs(30));
        c.set_reasoning(false);
        assert!(c.first_token_timeout < Duration::from_secs(30));
    }

    #[test]
    fn a_local_ask_keeps_the_patient_defaults() {
        let s = LlmSettings {
            provider: LlmProvider::Ollama,
            ..LlmSettings::default()
        };
        let c = LlmConfig::for_ask(&s, None, None);
        assert_eq!(c.first_token_timeout, Duration::from_secs(45));
        assert_eq!(c.max_retries, 2);
    }

    #[test]
    fn a_pin_probed_for_another_model_is_not_sent() {
        let mut s = LlmSettings {
            pinned_provider: Some("OldHost".into()),
            pinned_model: Some("deepseek/older-model".into()),
            ..LlmSettings::default()
        };
        assert_eq!(
            LlmConfig::for_ask(&s, Some("k".into()), None).pinned_provider,
            None
        );
        assert_eq!(LlmConfig::for_summary(&s, Some("k".into())).pinned_provider, None);
        s.pinned_model = Some(s.model.clone());
        assert_eq!(
            LlmConfig::for_ask(&s, Some("k".into()), None)
                .pinned_provider
                .as_deref(),
            Some("OldHost")
        );
    }

    #[test]
    fn summary_config_uses_pinned_model_and_fallback() {
        let s = LlmSettings::default();
        let c = LlmConfig::for_summary(&s, Some("k".into()));
        assert_eq!(c.model, lowk_types::DEFAULT_LLM_MODEL_PINNED);
        assert_eq!(c.fallback_model.as_deref(), Some(FALLBACK_MODEL));
        assert!(!c.reasoning);
    }
}
