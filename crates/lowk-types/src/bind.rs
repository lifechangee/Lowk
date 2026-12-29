use crate::MonoNs;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActionId {
    ToggleRecord,
    TogglePause,
    CycleScenario,
    MarkMoment,
    PinMoment,
    Ask,
    Screenshot,
    ScreenshotArea,
    ToggleInteractive,
    ToggleOverlay,
    MoveHold,
    PanicHide,
    ToggleMain,
    NextTemplate,
    PrevTemplate,
    CancelAnswer,
    CopyAnswer,
    ClearShots,
    ToggleMic,
    ToggleCaptureVisible,
    ClickHold,
    AskBrief,
    AskComplement,
    AskSay,
    AskFactcheck,
    AskFollowup,
    AskRecap,
    AskTemplate,
}

impl ActionId {
    pub fn template_id(self) -> Option<&'static str> {
        Some(match self {
            ActionId::AskBrief => "brief",
            ActionId::AskComplement => "complement",
            ActionId::AskSay => "say",
            ActionId::AskFactcheck => "factcheck",
            ActionId::AskFollowup => "followup",
            ActionId::AskRecap => "recap",
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct Mods {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub meta: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        meta: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    pub const ALT: Mods = Mods {
        alt: true,
        ..Mods::NONE
    };
    pub const META: Mods = Mods {
        meta: true,
        ..Mods::NONE
    };
    pub const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        ..Mods::NONE
    };
    pub const META_SHIFT: Mods = Mods {
        meta: true,
        shift: true,
        ..Mods::NONE
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct KeyCode(pub String);

impl KeyCode {
    pub fn new(code: &str) -> Self {
        Self(code.to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "n", rename_all = "snake_case")]
pub enum MouseBtn {
    Middle,
    Back,
    Forward,
    Other(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    Combo { mods: Mods, key: KeyCode },
    ModifierOnly { mods: Mods },
    Mouse { button: MouseBtn, mods: Mods },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Down,
    Up,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BindSpec {
    pub action: ActionId,
    pub trigger: Trigger,
    #[serde(default)]
    pub swallow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

impl BindSpec {
    pub fn new(action: ActionId, trigger: Trigger) -> Self {
        Self {
            action,
            trigger,
            swallow: false,
            template: None,
        }
    }

    pub fn for_template(template_id: &str, trigger: Trigger) -> Self {
        let mut b = Self::new(ActionId::AskTemplate, trigger);
        b.template = Some(template_id.to_owned());
        b
    }

    pub fn same_slot(&self, other: &BindSpec) -> bool {
        self.action == other.action && self.template == other.template
    }

    pub fn ask_template(&self) -> Option<&str> {
        match self.action {
            ActionId::AskTemplate => self.template.as_deref(),
            a => a.template_id(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BindEvent {
    pub action: ActionId,
    pub phase: Phase,
    pub t_mono_ns: MonoNs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", content = "reason", rename_all = "snake_case")]
pub enum BindStatus {
    Active,
    Degraded(crate::PermKind),
    Conflict(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BindStatusEntry {
    pub action: ActionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    pub status: BindStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BindReport {
    pub entries: Vec<BindStatusEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BindsState {
    pub binds: Vec<BindSpec>,
    pub report: BindReport,
}
