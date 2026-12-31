#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowRole {
    Overlay,
    Main,
    Pill,
    Area,
    Stuck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPolicy {
    pub role: WindowRole,
    pub capture_excluded: bool,
    pub hidden_from_switchers: bool,
    pub activates: bool,
}

impl WindowPolicy {
    pub const OVERLAY: WindowPolicy = WindowPolicy {
        role: WindowRole::Overlay,
        capture_excluded: true,
        hidden_from_switchers: true,
        activates: false,
    };
    pub const PILL: WindowPolicy = WindowPolicy {
        role: WindowRole::Pill,
        capture_excluded: true,
        hidden_from_switchers: true,
        activates: false,
    };
    pub const AREA: WindowPolicy = WindowPolicy {
        role: WindowRole::Area,
        capture_excluded: true,
        hidden_from_switchers: true,
        activates: false,
    };
    pub const STUCK: WindowPolicy = WindowPolicy {
        role: WindowRole::Stuck,
        capture_excluded: true,
        hidden_from_switchers: true,
        activates: false,
    };
    pub fn overlay(capture_visible: bool) -> WindowPolicy {
        WindowPolicy {
            capture_excluded: !capture_visible,
            ..Self::OVERLAY
        }
    }
    pub fn pill(capture_visible: bool) -> WindowPolicy {
        WindowPolicy {
            capture_excluded: !capture_visible,
            ..Self::PILL
        }
    }
    pub fn main(hide_main: bool) -> WindowPolicy {
        WindowPolicy {
            role: WindowRole::Main,
            capture_excluded: hide_main,
            hidden_from_switchers: false,
            activates: true,
        }
    }
    pub fn is_stealth(&self) -> bool {
        self.hidden_from_switchers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay_and_pill_are_always_stealth() {
        assert!(WindowPolicy::OVERLAY.is_stealth());
        assert!(WindowPolicy::PILL.is_stealth());
        assert!(WindowPolicy::AREA.is_stealth());
        assert!(WindowPolicy::STUCK.is_stealth() && WindowPolicy::STUCK.capture_excluded);
        const { assert!(!WindowPolicy::OVERLAY.activates) };
    }
    #[test]
    fn capture_visible_lifts_only_the_exclusion() {
        let o = WindowPolicy::overlay(true);
        assert!(!o.capture_excluded && o.is_stealth() && o.role == WindowRole::Overlay);
        assert_eq!(WindowPolicy::overlay(false), WindowPolicy::OVERLAY);
        let p = WindowPolicy::pill(true);
        assert!(!p.capture_excluded && p.is_stealth() && p.role == WindowRole::Pill);
        assert_eq!(WindowPolicy::pill(false), WindowPolicy::PILL);
    }
    #[test]
    fn main_policy_is_independent() {
        assert!(!WindowPolicy::main(false).capture_excluded);
        assert!(WindowPolicy::main(true).capture_excluded);
        assert!(!WindowPolicy::main(true).is_stealth());
        const { assert!(WindowPolicy::OVERLAY.capture_excluded) };
    }
}
