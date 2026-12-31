use crate::time::MonoNs;
use crate::UttId;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Me,
    System,
}

pub type LangTag = String;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SttKind {
    Partial,
    Final,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SttEvent {
    pub stream: Stream,
    pub utt: UttId,
    pub rev: u32,
    pub kind: SttKind,
    pub text: String,
    pub lang: Option<LangTag>,
    #[serde(skip)]
    pub lang_src: Option<String>,
    pub t_start_ns: MonoNs,
    pub t_audio_end_ns: MonoNs,
    pub t_emit_ns: MonoNs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SttError {
    pub stream: Stream,
    pub message: String,
    pub recoverable: bool,
    #[serde(default)]
    pub code: Option<crate::ErrorCode>,
    #[serde(default)]
    pub service: Option<String>,
}

pub trait SttSink: Send + Sync {
    fn emit(&self, ev: SttEvent);
    fn error(&self, e: SttError);
    fn recovered(&self, stream: Stream);
}

impl<T: SttSink + ?Sized> SttSink for Arc<T> {
    fn emit(&self, ev: SttEvent) {
        (**self).emit(ev)
    }
    fn error(&self, e: SttError) {
        (**self).error(e)
    }
    fn recovered(&self, stream: Stream) {
        (**self).recovered(stream)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Local,
    Cloud,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StreamingMode {
    Native,
    Pseudo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EngineDescriptor {
    pub id: String,
    pub name: String,
    pub kind: EngineKind,
    pub languages: Vec<LangTag>,
    pub streaming: StreamingMode,
    pub size_mb: u32,
    pub license: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum Fitness {
    Recommended,
    Possible,
    Unsupported(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Target {
    App(String),
    WholeSystem,
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            kind: String,
            #[serde(default)]
            id: Option<String>,
        }

        let repr = Repr::deserialize(deserializer)?;
        match repr.kind.as_str() {
            "app" => repr
                .id
                .map(Target::App)
                .ok_or_else(|| serde::de::Error::missing_field("id")),
            "whole_system" => Ok(Target::WholeSystem),
            kind => Err(serde::de::Error::unknown_variant(kind, &["app", "whole_system"])),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AudioApp {
    pub id: String,
    pub name: String,
    pub producing_audio: bool,
    pub pids: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    App,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub bundle_id: String,
    pub pid: u32,
    pub icon_png_b64: Option<String>,
    pub producing_audio: bool,
    pub kind: SourceKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct Frame16k {
    pub stream: Stream,
    pub t_mono_ns: MonoNs,
    pub pcm: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EngineInfo {
    pub descriptor: EngineDescriptor,
    pub fitness: Fitness,
    pub installed: bool,
    pub recommended: bool,
    pub needs_key: bool,
    pub license_url: String,
    pub runtime_missing: bool,
    #[serde(default)]
    pub extra_mb: u32,
    #[serde(default)]
    pub installing: Option<EngineProgress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    Downloading,
    Retrying,
    Verifying,
    Repairing,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EngineProgress {
    pub engine: String,
    pub file: String,
    pub phase: InstallPhase,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Percentiles {
    pub samples: u32,
    pub p50_ms: u32,
    pub p95_ms: u32,
    pub max_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StreamDiag {
    pub stream: Stream,
    pub emit_lag: Percentiles,
    pub final_lag: Percentiles,
    pub backlog_ms: u32,
    pub restarts: u32,
    pub dropped_frames: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SttBehind {
    pub seconds: u32,
    pub dropped: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SttDiagnostics {
    pub engine: String,
    pub lookahead_ms: u32,
    pub streams: Vec<StreamDiag>,
    pub corrected: u32,
    pub correction_skipped: u32,
    pub correction_lag: Percentiles,
    pub backend: Option<String>,
    pub cpu_fallback: bool,
}

pub fn backend_is_cpu(backend: &str) -> bool {
    let b = backend.trim().to_lowercase();
    b.is_empty() || b.starts_with("cpu")
}

#[cfg(test)]
mod backend_tests {
    use super::backend_is_cpu;

    #[test]
    fn cpu_backend_detection() {
        assert!(backend_is_cpu("cpu"));
        assert!(backend_is_cpu("CPU"));
        assert!(backend_is_cpu(" "));
        assert!(!backend_is_cpu("vulkan"));
        assert!(!backend_is_cpu("metal"));
    }
}
