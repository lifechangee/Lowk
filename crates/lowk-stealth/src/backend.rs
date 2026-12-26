use crate::mode::Interaction;
use crate::policy::WindowPolicy;
use lowk_types::{AppError, ErrorCode, Rect, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readback {
    pub capture_excluded: bool,
    pub window_server_excluded: Option<bool>,
    pub detail: String,
}

impl Readback {
    pub fn matches(&self, p: &WindowPolicy) -> bool {
        self.capture_excluded == p.capture_excluded
            && self
                .window_server_excluded
                .is_none_or(|w| w == p.capture_excluded)
    }
}

pub trait WindowBackend: Send + Sync {
    fn prepare(&self, policy: &WindowPolicy) -> Result<()>;
    fn apply(&self, policy: &WindowPolicy) -> Result<Readback>;
    fn verify(&self, policy: &WindowPolicy) -> Readback;
    fn show(&self, policy: &WindowPolicy) -> Result<()>;
    fn hide(&self);
    fn is_visible(&self) -> bool;
    fn set_interaction(&self, i: Interaction) -> Result<()>;
    fn frame(&self) -> Rect;
    fn set_origin(&self, x: f64, y: f64);
    fn set_frame(&self, panel: Rect, window: Rect, clip: bool);
    fn display_frames(&self) -> Vec<Rect>;
    fn is_key(&self) -> bool;
    fn ignores_mouse(&self) -> Option<bool> {
        None
    }
    fn rejoin_desktops(&self) -> bool {
        false
    }
}

pub fn unavailable(detail: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::StealthUnavailable).with_detail(detail)
}

pub mod fake {
    use super::*;
    use parking_lot::Mutex;
    use std::sync::Arc;

    #[derive(Default)]
    pub struct FakeState {
        pub excluded: bool,
        pub visible: bool,
        pub interaction: Option<Interaction>,
        pub origin: (f64, f64),
        pub size: (f64, f64),
        pub window: Option<Rect>,
        pub clip: bool,
        pub displays: Vec<Rect>,
        pub refuse_flag: bool,
        pub reset_on_show: bool,
        pub fail_prepare: bool,
        pub calls: Vec<String>,
    }

    #[derive(Clone, Default)]
    pub struct FakeBackend(pub Arc<Mutex<FakeState>>);

    impl FakeBackend {
        pub fn new() -> Self {
            let b = Self::default();
            {
                let mut s = b.0.lock();
                s.size = (360.0, 160.0);
                s.displays = vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 1440.0,
                    h: 900.0,
                }];
            }
            b
        }
        pub fn calls(&self) -> Vec<String> {
            self.0.lock().calls.clone()
        }
        fn rb(s: &FakeState) -> Readback {
            Readback {
                capture_excluded: s.excluded,
                window_server_excluded: None,
                detail: format!("fake excluded={}", s.excluded),
            }
        }
    }

    impl WindowBackend for FakeBackend {
        fn prepare(&self, _p: &WindowPolicy) -> Result<()> {
            let mut s = self.0.lock();
            s.calls.push("prepare".into());
            if s.fail_prepare {
                return Err(unavailable("prepare failed"));
            }
            Ok(())
        }
        fn apply(&self, p: &WindowPolicy) -> Result<Readback> {
            let mut s = self.0.lock();
            s.calls.push("apply".into());
            if !s.refuse_flag {
                s.excluded = p.capture_excluded;
            }
            Ok(Self::rb(&s))
        }
        fn verify(&self, _p: &WindowPolicy) -> Readback {
            Self::rb(&self.0.lock())
        }
        fn show(&self, _p: &WindowPolicy) -> Result<()> {
            let mut s = self.0.lock();
            s.calls.push("show".into());
            s.visible = true;
            if s.reset_on_show {
                s.excluded = false;
                s.reset_on_show = false;
            }
            Ok(())
        }
        fn hide(&self) {
            let mut s = self.0.lock();
            s.calls.push("hide".into());
            s.visible = false;
        }
        fn is_visible(&self) -> bool {
            self.0.lock().visible
        }
        fn set_interaction(&self, i: Interaction) -> Result<()> {
            let mut s = self.0.lock();
            s.calls.push(format!("interaction:{i:?}"));
            s.interaction = Some(i);
            Ok(())
        }
        fn frame(&self) -> Rect {
            let s = self.0.lock();
            Rect {
                x: s.origin.0,
                y: s.origin.1,
                w: s.size.0,
                h: s.size.1,
            }
        }
        fn set_origin(&self, x: f64, y: f64) {
            self.0.lock().origin = (x, y);
        }
        fn set_frame(&self, r: Rect, window: Rect, clip: bool) {
            let mut s = self.0.lock();
            s.calls.push("set_frame".into());
            (s.window, s.clip) = (Some(window), clip);
            s.origin = (r.x, r.y);
            s.size = (r.w, r.h);
        }
        fn display_frames(&self) -> Vec<Rect> {
            self.0.lock().displays.clone()
        }
        fn is_key(&self) -> bool {
            self.0.lock().interaction == Some(Interaction::Interactive)
        }
        fn ignores_mouse(&self) -> Option<bool> {
            Some(!matches!(
                self.0.lock().interaction,
                Some(Interaction::Interactive | Interaction::Hover)
            ))
        }
    }
}
