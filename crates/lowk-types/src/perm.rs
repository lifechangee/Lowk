use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PermKind {
    Microphone,
    SystemAudio,
    ScreenRecording,
    InputMonitoring,
    Accessibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PermState {
    Granted,
    Denied,
    NotDetermined,
    Unknown,
    NotApplicable,
}
