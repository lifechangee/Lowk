use crate::{AppError, CallId, ErrorCode, FolderRef, MicMode, SessionClock, Target, TranscriptLine};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Idle,
    Starting,
    Recording,
    Paused,
    Stopping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Indicator {
    Hidden,
    Background,
    Attention { reason: AttentionReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    EngineMissing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    Listen,
    Assist,
    Run,
}

impl Scenario {
    pub fn name_ru(self) -> &'static str {
        match self {
            Self::Listen => "Я слушаю",
            Self::Assist => "Мне нужна помощь",
            Self::Run => "Я веду встречу",
        }
    }
    pub fn template(self) -> &'static str {
        match self {
            Self::Listen => "explain",
            Self::Assist => "brief",
            Self::Run => "say",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Listen => Self::Assist,
            Self::Assist => Self::Run,
            Self::Run => Self::Listen,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionState {
    pub phase: SessionPhase,
    #[serde(default)]
    pub scenario: Option<Scenario>,
    pub call: Option<CallId>,
    pub demo: bool,
    #[serde(default = "mic_default")]
    pub mic_on: bool,
    #[serde(default)]
    pub mic_mode: MicMode,
    #[serde(default)]
    pub mic_auto_unsupported: bool,
    #[serde(default)]
    pub mic_issue: Option<MicIssue>,
    #[serde(default)]
    pub system_issue: Option<SystemIssue>,
    #[serde(default)]
    pub audio_lost: bool,
    #[serde(default)]
    pub cloud_cut: bool,
    #[serde(default)]
    pub cloud_folder: Option<FolderRef>,
    #[serde(default)]
    pub auto_stop: Option<AutoStop>,
    #[serde(default)]
    pub stuck: Option<Stuck>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Stuck {
    pub lost_lines: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SystemIssue {
    NoPermission,
    Silent,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MicIssue {
    NotFound,
    NoPermission,
}

impl MicIssue {
    pub fn of(e: &AppError) -> Self {
        if e.code == ErrorCode::PermMicrophone {
            Self::NoPermission
        } else {
            Self::NotFound
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AutoStop {
    Saved,
    SaveFailed,
}

fn mic_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StartOpts {
    #[serde(default)]
    pub scenario: Option<Scenario>,
    pub title: Option<String>,
    pub folder: Option<FolderRef>,
    pub system: Option<Target>,
    pub mic: Option<String>,
    pub demo: bool,
    #[serde(default)]
    pub languages: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionSnapshot {
    pub state: SessionState,
    pub clock: Option<SessionClock>,
    pub transcript: Vec<TranscriptLine>,
    pub queue: QueueState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QueueState {
    pub shots: u32,
    pub thumbs: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AudioLevel {
    pub me: f32,
    pub sys: f32,
}
