use crate::{MonoNs, QaId};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    NextAsk,
    QaDone,
    SessionEnd,
    ScenarioChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MyAnswerState {
    BeforeFirstAsk,
    Listening,
    Paused,
    Limit,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QaOrigin {
    System,
    Me,
    Typed,
    Screenshot,
}

impl QaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Me => "me",
            Self::Typed => "typed",
            Self::Screenshot => "screenshot",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "system" => Self::System,
            "me" => Self::Me,
            "typed" => Self::Typed,
            "screenshot" => Self::Screenshot,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QaRecord {
    pub qa_id: QaId,
    pub question: String,
    pub hint: String,
    pub my_answer: String,
    pub armed_at: MonoNs,
    pub first_at: Option<MonoNs>,
    pub closed: Option<CloseReason>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QaUpdate {
    pub qa_id: Option<QaId>,
    pub state: MyAnswerState,
    pub text: String,
    pub partial_text: String,
    pub elapsed_ms: u64,
    pub char_count: u32,
}
