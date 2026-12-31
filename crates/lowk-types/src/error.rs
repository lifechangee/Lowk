use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    #[error("unknown error")]
    Unknown,
    #[error("invalid argument")]
    InvalidArgument,
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    #[error("not supported on this platform")]
    Unsupported,
    #[error("not implemented yet")]
    NotImplemented,
    #[error("i/o error")]
    Io,
    #[error("permission denied by the operating system")]
    PermissionDenied,
    #[error("microphone permission missing")]
    PermMicrophone,
    #[error("system audio permission missing")]
    PermSystemAudio,
    #[error("screen recording permission missing")]
    PermScreenRecording,
    #[error("input monitoring permission missing")]
    PermInputMonitoring,
    #[error("accessibility permission missing")]
    PermAccessibility,
    #[error("vault is not open")]
    VaultNotOpen,
    #[error("vault path is invalid")]
    VaultInvalid,
    #[error("file format error")]
    FormatInvalid,
    #[error("settings are invalid")]
    SettingsInvalid,
    #[error("keychain error")]
    SecretStore,
    #[error("audio device error")]
    AudioDevice,
    #[error("neither the call audio nor a microphone was found")]
    NoAudioSource,
    #[error("audio target lost")]
    AudioTargetLost,
    #[error("speech engine failed")]
    SttEngine,
    #[error("speech engine backlog")]
    SttBacklog,
    #[error("the cloud did not answer before the stop")]
    SttCloudLate,
    #[error("speech engine is not installed or has no key")]
    EngineNotReady,
    #[error("engine asset download failed")]
    DownloadFailed,
    #[error("network error")]
    Network,
    #[error("llm provider error")]
    LlmProvider,
    #[error("llm request cancelled")]
    LlmCancelled,
    #[error("api key missing")]
    ApiKeyMissing,
    #[error("api key rejected")]
    ApiKeyRejected,
    #[error("no credit left at the service")]
    NoCredit,
    #[error("model has no vision support")]
    NoVision,
    #[error("stealth could not be verified")]
    StealthUnavailable,
    #[error("a session is already running")]
    SessionBusy,
    #[error("no session is running")]
    SessionIdle,
    #[error("my answer is empty")]
    MyAnswerEmpty,
    #[error("bind conflict")]
    BindConflict,
    #[error("ingest failed")]
    IngestFailed,
    #[error("search index error")]
    Index,
    #[error("unsupported document type")]
    DocUnsupported,
    #[error("document is encrypted or password protected")]
    DocEncrypted,
    #[error("the same document is already in this folder")]
    DocDuplicate,
    #[error("document is too large")]
    DocTooLarge,
    #[error("no text could be extracted from the document")]
    DocEmpty,
    #[error("ocr failed")]
    OcrFailed,
    #[error("ingest cancelled")]
    IngestCancelled,
    #[error("embedder is not installed")]
    EmbedderMissing,
    #[error("embedding failed")]
    EmbedFailed,
    #[error("llm returned an unusable answer")]
    LlmBadResponse,
    #[error("llm answer was cut off before the end")]
    LlmCutOff,
    #[error("no model is chosen for this provider")]
    LlmModelMissing,
    #[error("archive is invalid")]
    ArchiveInvalid,
    #[error("folder is local-only and no local model is configured")]
    LocalOnlyBlocked,
    #[error("screenshots in a local-only folder need a local vision model")]
    ImageLocalOnly,
    #[error("screenshots are too large for the model")]
    ImageTooLarge,
    #[error("the provider rejected the request from this network")]
    ProviderBlocked,
    #[error("the processor lacks a required instruction set")]
    CpuUnsupported,
    #[error("the speech engine did not become ready in time")]
    EngineLoadTimeout,
    #[error("folder is local-only and no local speech model is installed")]
    LocalSpeechNeeded,
    #[error("the deleted files are not where the trash record says")]
    TrashFilesMissing,
    #[error("the folder of the call was moved or deleted while it was recorded")]
    CallFolderGone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppError {
    pub code: ErrorCode,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub detail: Option<String>,
}

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            params: BTreeMap::new(),
            detail: None,
        }
    }
    pub fn with_detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
    pub fn with_param(mut self, k: impl Into<String>, v: impl ToString) -> Self {
        self.params.insert(k.into(), v.to_string());
        self
    }
}
impl From<ErrorCode> for AppError {
    fn from(c: ErrorCode) -> Self {
        Self::new(c)
    }
}
impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        Self::new(ErrorCode::Io).with_detail(e.to_string())
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(d) = &self.detail {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}
impl std::error::Error for AppError {}
