use crate::{AppError, CallId, FolderId, LangTag, QaId, ReqId, SourceRef, Stream};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RetrievalScope {
    pub folder: Option<FolderId>,
    pub call: Option<CallId>,
    pub all_folders: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RetrievalQuery {
    pub text: String,
    pub scope: RetrievalScope,
    pub budget_tokens: u32,
    pub exclude: Vec<String>,
    pub cloud_provider: bool,
    #[serde(default)]
    pub pinned_budget_tokens: u32,
    #[serde(default)]
    pub include_folder_context: bool,
    #[serde(default)]
    pub include_previous_calls: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChunkKind {
    Speech,
    Doc,
    Qa,
    Image,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ContextChunk {
    pub id: String,
    pub kind: ChunkKind,
    pub text: String,
    pub source: String,
    pub heading_path: Vec<String>,
    pub page: Option<u32>,
    pub score: f32,
    pub source_ref: SourceRef,
    pub pinned: bool,
    pub tokens: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AskRequest {
    pub template_id: String,
    pub typed_text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LlmUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LlmEvent {
    Start {
        req_id: ReqId,
        qa_id: QaId,
    },
    Delta {
        req_id: ReqId,
        text: String,
    },
    Done {
        req_id: ReqId,
        truncated: bool,
        usage: Option<LlmUsage>,
    },
    Error {
        req_id: ReqId,
        error: crate::AppError,
    },
    Sources {
        req_id: ReqId,
        sources: Vec<SourceRef>,
        withheld: u32,
        unsearched: bool,
    },
    Meta {
        req_id: ReqId,
        model: String,
        images: u32,
        template_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TranscriptLine {
    pub seq: u64,
    pub stream: Stream,
    pub offset_s: u32,
    pub text: String,
    pub is_final: bool,
    #[serde(skip)]
    pub correction: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryTask {
    pub who: Option<String>,
    pub what: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryQuestion {
    pub question: String,
    pub my_answer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummarySection {
    pub heading: String,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Summary {
    pub call: CallId,
    pub key_points: Vec<String>,
    pub decisions: Vec<String>,
    pub tasks: Vec<SummaryTask>,
    pub questions: Vec<SummaryQuestion>,
    #[serde(default)]
    pub sections: Vec<SummarySection>,
    pub md: String,
    pub model: String,
    pub generated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QaDigest {
    pub question: String,
    pub hint: String,
    pub my_answer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PinDigest {
    pub at: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummarizeInput {
    #[serde(default)]
    pub scenario: Option<crate::Scenario>,
    pub call: CallId,
    pub title: String,
    pub transcript: String,
    pub qa: Vec<QaDigest>,
    #[serde(default)]
    pub pins: Vec<PinDigest>,
    pub languages: Vec<LangTag>,
    pub output_language: Option<LangTag>,
    pub folder_instructions: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SummaryEvent {
    Start { call: CallId },
    Progress { call: CallId, step: u32, total: u32 },
    ReadableProgress { call: CallId, step: u32, total: u32 },
    Delta { call: CallId, text: String },
    Done { call: CallId, summary: Summary },
    Error { call: CallId, error: AppError },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LlmProviderStatus {
    pub provider: crate::LlmProvider,
    pub model: String,
    pub pinned_provider: Option<String>,
    pub key_present: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalServerKind {
    Ollama,
    Lmstudio,
    LlamaServer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalModel {
    pub name: String,
    pub vision: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalServer {
    pub kind: LocalServerKind,
    pub base_url: String,
    pub models: Vec<LocalModel>,
}

pub trait LlmService: Send + Sync {
    fn summarize(
        &self,
        input: &SummarizeInput,
        on_delta: &mut dyn FnMut(&str),
        should_continue: &dyn Fn() -> bool,
    ) -> crate::Result<Summary>;
}

#[derive(Clone, Debug)]
pub struct QueuedImage {
    pub id: u64,
    pub index: u32,
    pub primary: bool,
    pub width: u32,
    pub height: u32,
    pub png: std::sync::Arc<Vec<u8>>,
    pub send: SentImage,
}

#[derive(Clone, Debug)]
pub struct SentImage {
    pub id: u64,
    pub ext: &'static str,
    pub bytes: std::sync::Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}
