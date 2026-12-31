use crate::*;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum AppEvent {
    Stt(SttEvent),
    Session(SessionState),
    Llm(LlmEvent),
    Overlay(OverlayEvent),
    Stealth(StealthStatus),
    Bind(BindEvent),
    Perm {
        kind: PermKind,
        state: PermState,
    },
    Queue(QueueState),
    Store(StoreChange),
    Level(AudioLevel),
    MyAnswer(QaUpdate),
    SttError(SttError),
    SttRecovered(Stream),
    SttLoading(bool),
    EngineProgress(EngineProgress),
    SttBehind(SttBehind),
    Notice(ErrorCode),
    Ingest(IngestProgress),
    Index(IndexStatus),
    Summary(SummaryEvent),
    Retx(RetxEvent),
    AiHealth {
        issue: Option<AiIssue>,
        service: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AiIssue {
    Offline,
    Key,
    NoKey,
    Credit,
    Unavailable,
    Busy,
    Unknown,
}

impl AiIssue {
    pub fn of(e: &AppError) -> Option<Self> {
        let status = e.params.get("status").and_then(|s| s.parse::<u16>().ok());
        Some(match (e.code, status) {
            (ErrorCode::Network, _) => Self::Offline,
            (ErrorCode::ApiKeyMissing, _) => Self::NoKey,
            (ErrorCode::ApiKeyRejected, _) => Self::Key,
            (ErrorCode::ProviderBlocked, _) => Self::Unavailable,
            (ErrorCode::NoCredit, _) => Self::Credit,
            (ErrorCode::LlmProvider, Some(429)) => Self::Busy,
            (ErrorCode::LlmProvider, Some(400 | 404 | 500..)) => Self::Unavailable,
            (ErrorCode::LlmProvider | ErrorCode::LlmBadResponse, _) => Self::Unknown,
            _ => return None,
        })
    }
}

impl AppEvent {
    pub fn name(&self) -> &'static str {
        use crate::events::*;
        match self {
            AppEvent::Stt(_) => STT_SEGMENT,
            AppEvent::Session(_) => SESSION_STATE,
            AppEvent::Llm(LlmEvent::Start { .. }) => LLM_START,
            AppEvent::Llm(LlmEvent::Delta { .. }) => LLM_DELTA,
            AppEvent::Llm(LlmEvent::Done { .. }) => LLM_DONE,
            AppEvent::Llm(LlmEvent::Error { .. }) => LLM_ERROR,
            AppEvent::Llm(LlmEvent::Sources { .. }) => LLM_SOURCES,
            AppEvent::Llm(LlmEvent::Meta { .. }) => LLM_META,
            AppEvent::Overlay(OverlayEvent::Mode(_)) => OVERLAY_MODE,
            AppEvent::Overlay(OverlayEvent::Tone(_)) => OVERLAY_TONE,
            AppEvent::Stealth(_) => STEALTH_STATUS,
            AppEvent::Bind(_) => BIND_EVENT,
            AppEvent::Perm { .. } => PERM_CHANGED,
            AppEvent::Queue(_) => QUEUE_CHANGED,
            AppEvent::Store(_) => STORE_CHANGED,
            AppEvent::Level(_) => AUDIO_LEVEL,
            AppEvent::MyAnswer(_) => QA_MY_ANSWER,
            AppEvent::SttError(_) => STT_ERROR,
            AppEvent::SttRecovered(_) => STT_RECOVERED,
            AppEvent::SttLoading(_) => STT_LOADING,
            AppEvent::EngineProgress(_) => ENGINE_PROGRESS,
            AppEvent::SttBehind(_) => STT_BEHIND,
            AppEvent::Notice(_) => APP_NOTICE,
            AppEvent::Ingest(_) => DOC_PROGRESS,
            AppEvent::Index(_) => INDEX_STATUS,
            AppEvent::Summary(_) => SUMMARY_EVENT,
            AppEvent::Retx(_) => RETX_EVENT,
            AppEvent::AiHealth { .. } => AI_HEALTH,
        }
    }
}
