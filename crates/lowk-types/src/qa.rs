//! Q&A link DTOs («Вопрос -> подсказка ИИ -> Мой ответ», docs/architecture.md).
use crate::{MonoNs, QaId};
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    /// The user pressed Ask again.
    NextAsk,
    /// The user explicitly finished the answer.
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

/// Where the question of a Q&A came from (saved with the call, shown in the review).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QaOrigin {
    /// The other side's speech (System stream).
    System,
    /// My own speech (Me stream), used when nobody else spoke since the last Ask.
    Me,
    /// Typed into the Ask field.
    Typed,
    /// Nothing typed or said: the question is the queued screenshot.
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

/// One question/hint/answer triple.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QaRecord {
    pub qa_id: QaId,
    pub question: String,
    pub hint: String,
    pub my_answer: String,
    pub armed_at: MonoNs,
    /// Event time of the first collected Me segment.
    pub first_at: Option<MonoNs>,
    /// `None` while the link is still collecting.
    pub closed: Option<CloseReason>,
}

/// `qa://my-answer`: the «Мой ответ» text of a link changed or the link closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QaUpdate {
    pub qa_id: Option<QaId>,
    pub state: MyAnswerState,
    pub text: String,
    pub partial_text: String,
    pub elapsed_ms: u64,
    pub char_count: u32,
}
