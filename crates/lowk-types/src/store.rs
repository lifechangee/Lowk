use crate::{CallId, FolderRef, LangTag, QaId, SessionClock, SttEvent, TranscriptLine, Ulid};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MicMode {
    #[default]
    On,
    Off,
    Auto,
}

impl<'de> Deserialize<'de> for MicMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = MicMode;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a bool or one of \"on\", \"off\", \"auto\"")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<MicMode, E> {
                Ok(if v { MicMode::On } else { MicMode::Off })
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<MicMode, E> {
                match v {
                    "on" | "true" => Ok(MicMode::On),
                    "off" | "false" => Ok(MicMode::Off),
                    "auto" => Ok(MicMode::Auto),
                    other => Err(E::unknown_variant(other, &["on", "off", "auto"])),
                }
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MicPreset {
    #[default]
    Inherit,
    On,
    Off,
    Auto,
}

impl MicPreset {
    pub fn resolve(self, global: MicMode) -> MicMode {
        match self {
            MicPreset::Inherit => global,
            MicPreset::On => MicMode::On,
            MicPreset::Off => MicMode::Off,
            MicPreset::Auto => MicMode::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RetxPreset {
    #[default]
    Inherit,
    On,
    Off,
}

impl RetxPreset {
    pub fn resolve(self, global: bool) -> bool {
        match self {
            RetxPreset::Inherit => global,
            RetxPreset::On => true,
            RetxPreset::Off => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderMeta {
    pub id: FolderRef,
    pub title: String,
    pub tags: Vec<String>,
    pub allow_cloud: bool,
    pub default_template: Option<String>,
    #[serde(default)]
    pub mic: MicPreset,
    #[serde(default)]
    pub retx: RetxPreset,
    pub path: String,
    pub call_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TrashedFolder {
    pub id: Ulid,
    pub title: String,
    pub deleted_at: String,
    pub calls: u32,
    pub docs: u32,
    pub call_ids: Vec<Ulid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NewFolder {
    pub title: String,
    pub allow_cloud: bool,
    pub instructions: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CallSources {
    pub me: Option<String>,
    pub system: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CallMeta {
    pub id: CallId,
    pub title: String,
    pub folder: FolderRef,
    pub started: String,
    pub ended: Option<String>,
    pub duration_s: Option<u64>,
    pub languages: Vec<LangTag>,
    pub tags: Vec<String>,
    pub sources: CallSources,
    pub stt_engine: Option<String>,
    pub path: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NewCall {
    pub title: String,
    pub folder: FolderRef,
    pub started: String,
    pub sources: CallSources,
    pub stt_engine: Option<String>,
    pub languages: Vec<LangTag>,
    pub speaker_me: String,
    pub speaker_system: String,
    #[serde(default)]
    pub clock: Option<SessionClock>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallEntry {
    Final {
        event: SttEvent,
    },
    Qa {
        id: QaId,
        at_s: u32,
        template: String,
        model: String,
        range: String,
        question: String,
        answer: String,
        #[serde(default)]
        origin: Option<crate::QaOrigin>,
    },
    Image {
        at_s: u32,
        rel_path: String,
        source: String,
        caption: String,
    },
    Marker {
        at_s: u32,
        text: String,
    },
    Pin {
        at_s: u32,
        lines: Vec<TranscriptLine>,
    },
    MyAnswer {
        qa_id: QaId,
        at_s: u32,
        text: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StoreChangeKind {
    Created,
    Updated,
    Moved,
    Trashed,
    Restored,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StoreChange {
    pub kind: StoreChangeKind,
    pub id: Ulid,
    pub is_folder: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VaultInfo {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecoveredCall {
    pub id: Ulid,
    pub title: String,
    pub duration_s: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StuckOutcome {
    Recovered {
        id: Ulid,
        title: String,
        duration_s: u64,
        partly: bool,
    },
    Failed {
        file: String,
    },
}
