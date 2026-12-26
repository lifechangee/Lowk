use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    Passive,
    Interactive,
    Moving,
    Hover,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", content = "reason", rename_all = "snake_case")]
pub enum StealthStatus {
    Verified,
    Degraded(String),
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ToneKind {
    Dark,
    Light,
    Color,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct Tone {
    pub tone: ToneKind,
    pub rgb: String,
    pub fg: String,
    pub inv: String,
    pub int: String,
    pub mv: String,
    pub luma: f32,
    pub busy: f32,
    #[serde(default)]
    pub scrim_min: f32,
    #[serde(default)]
    pub grid: Option<ToneGrid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ToneGrid {
    pub cols: u8,
    pub rows: u8,
    pub cells: Vec<Tone>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum OverlayEvent {
    Mode(OverlayMode),
    Tone(Tone),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SelfTestReport {
    pub overlay_hidden: bool,
    pub pixels_checked: bool,
    pub main_visible: bool,
    pub details: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OverlayLayout {
    pub bottom: bool,
    pub height: f64,
    pub above: f64,
    pub limit: f64,
    pub own: Option<f64>,
    pub inset: f64,
    pub revision: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
