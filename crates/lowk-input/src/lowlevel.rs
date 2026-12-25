use crate::engine::Engine;
use crate::keys::is_known_code;
use crate::platform::{self, HookError, HookHandle, HookInfo, PermSnapshot};
use lowk_types::{
    AppError, BindEvent, BindReport, BindSpec, BindStatus, BindStatusEntry, ErrorCode, InputBackend,
    MouseBtn, PermKind, Result, Trigger,
};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct LowLevelBackend {
    engine: Arc<Engine>,
    hook: Option<(HookHandle, HookInfo)>,
    last_error: Option<HookError>,
    start: Start,
    active_binds: usize,
    watching: bool,
    rx: Mutex<Option<Receiver<BindEvent>>>,
}

pub(crate) type Start = fn(Arc<Engine>, bool) -> std::result::Result<(HookHandle, HookInfo), HookError>;

fn unsupported_reason(b: &BindSpec) -> Option<String> {
    match &b.trigger {
        Trigger::Combo { key, .. } if !is_known_code(&key.0) => Some(format!("unknown key {}", key.0)),
        Trigger::Mouse {
            button: MouseBtn::Other(n),
            ..
        } if cfg!(windows) || *n < 5 => Some(format!("mouse button {n} is not supported")),
        _ => None,
    }
}

impl LowLevelBackend {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        let mut s = Self::with_sender(tx);
        s.rx = Mutex::new(Some(rx));
        s
    }

    pub fn with_sender(tx: Sender<BindEvent>) -> Self {
        Self {
            engine: Arc::new(Engine::new(tx)),
            hook: None,
            last_error: None,
            start: platform::start,
            active_binds: 0,
            watching: false,
            rx: Mutex::new(None),
        }
    }

    pub fn reset_holds(&self) {
        self.engine.on_raw(crate::matcher::Raw::Reset);
    }

    pub fn watch_typing(&mut self, tx: Option<Sender<crate::Typed>>) -> std::result::Result<(), HookError> {
        self.engine.watch_typing(None);
        self.watching = false;
        let Some(tx) = tx else {
            self.release_if_idle();
            return Ok(());
        };
        if !self.ensure_hook(false).is_ok_and(|_| self.hook_info().is_some()) {
            return Err(self
                .last_error
                .clone()
                .unwrap_or_else(|| HookError::Failed("the keyboard listener is down".into())));
        }
        self.engine.watch_typing(Some(tx));
        self.watching = true;
        Ok(())
    }

    pub fn set_hold_delay(&self, delay: Duration) {
        self.engine.set_hold_delay(delay);
    }

    pub fn hook_info(&self) -> Option<HookInfo> {
        self.hook.as_ref().and_then(|(h, info)| match h.live() {
            Some(live) => live.current(),
            None => Some(*info),
        })
    }

    pub fn last_error(&self) -> Option<&HookError> {
        self.last_error.as_ref()
    }

    pub fn permissions(&self) -> PermSnapshot {
        platform::permissions()
    }

    fn ensure_hook(&mut self, want_swallow: bool) -> std::result::Result<HookInfo, HookError> {
        if self.hook.is_some() {
            let info = self.hook_info().unwrap_or(HookInfo {
                swallow_capable: false,
            });
            let upgradable =
                want_swallow && !info.swallow_capable && platform::permissions().accessibility == Some(true);
            if !upgradable {
                return Ok(info);
            }
            self.drop_hook();
        }
        match (self.start)(self.engine.clone(), want_swallow) {
            Ok((h, info)) => {
                self.hook = Some((h, info));
                self.last_error = None;
                Ok(info)
            }
            Err(e) => {
                self.engine.lost();
                self.last_error = Some(e.clone());
                Err(e)
            }
        }
    }

    fn release_if_idle(&mut self) {
        if self.active_binds == 0 && !self.watching && !self.engine.is_recording() {
            self.drop_hook();
        }
    }

    fn drop_hook(&mut self) {
        if self.hook.take().is_some() {
            self.reset_holds();
        }
    }

    pub fn apply(&mut self, binds: &[BindSpec]) -> Vec<BindStatus> {
        let valid: Vec<&BindSpec> = binds.iter().filter(|b| unsupported_reason(b).is_none()).collect();
        self.engine
            .set_binds(valid.iter().map(|b| (*b).clone()).collect());
        self.active_binds = valid.len();
        let want_swallow = valid.iter().any(|b| b.swallow);
        let hook = if valid.is_empty() {
            self.release_if_idle();
            Ok(None)
        } else {
            self.ensure_hook(want_swallow).map(Some)
        };
        binds
            .iter()
            .map(|b| {
                if let Some(r) = unsupported_reason(b) {
                    return BindStatus::Failed(r);
                }
                match &hook {
                    Ok(Some(info)) if b.swallow && !info.swallow_capable => {
                        BindStatus::Degraded(PermKind::Accessibility)
                    }
                    Ok(_) => BindStatus::Active,
                    Err(HookError::Permission(k)) => BindStatus::Degraded(*k),
                    Err(HookError::Failed(s)) => BindStatus::Failed(s.clone()),
                    Err(HookError::Unsupported) => BindStatus::Failed("unsupported platform".into()),
                }
            })
            .collect()
    }

    pub fn start_record(&mut self) -> Result<Receiver<Trigger>> {
        match self.ensure_hook(false) {
            Ok(_) => Ok(self.engine.start_record()),
            Err(HookError::Permission(PermKind::InputMonitoring)) => {
                Err(AppError::new(ErrorCode::PermInputMonitoring))
            }
            Err(HookError::Permission(_)) => Err(AppError::new(ErrorCode::PermissionDenied)),
            Err(HookError::Unsupported) => Err(AppError::new(ErrorCode::Unsupported)),
            Err(HookError::Failed(s)) => Err(AppError::new(ErrorCode::Unknown).with_detail(s)),
        }
    }

    pub fn stop_record(&mut self) {
        self.engine.stop_record();
        self.release_if_idle();
    }
}

impl Default for LowLevelBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InputBackend for LowLevelBackend {
    fn set_binds(&mut self, binds: &[BindSpec]) -> Result<BindReport> {
        let st = self.apply(binds);
        Ok(BindReport {
            entries: binds
                .iter()
                .zip(st)
                .map(|(b, status)| BindStatusEntry {
                    action: b.action,
                    template: b.template.clone(),
                    status,
                })
                .collect(),
        })
    }

    fn events(&self) -> Receiver<BindEvent> {
        self.rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .unwrap_or_else(|| channel().1)
    }

    fn set_hold_delay(&mut self, delay: Duration) {
        LowLevelBackend::set_hold_delay(self, delay);
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    use crate::matcher::Raw;
    use crate::Typed;
    use lowk_types::{ActionId, Mods};

    fn fake_hook(_: Arc<Engine>, _: bool) -> std::result::Result<(HookHandle, HookInfo), HookError> {
        Ok((
            HookHandle::new(Box::new(|| {})),
            HookInfo {
                swallow_capable: false,
            },
        ))
    }

    fn backend() -> LowLevelBackend {
        let mut b = LowLevelBackend::new();
        b.start = fake_hook;
        b
    }

    fn modifier_bind() -> BindSpec {
        BindSpec {
            action: ActionId::MoveHold,
            trigger: Trigger::ModifierOnly { mods: Mods::ALT },
            swallow: false,
            template: None,
        }
    }

    #[test]
    fn a_modifier_held_when_the_listener_stops_is_not_stuck_in_the_next_one() {
        let mut b = backend();
        b.apply(&[modifier_bind()]);
        b.engine.on_raw(Raw::Mods(Mods::META));
        b.apply(&[]);
        assert!(b.hook_info().is_none());
        b.apply(&[modifier_bind()]);
        let (tx, rx) = channel();
        b.engine.watch_typing(Some(tx));
        b.engine.on_key(
            Raw::Key {
                code: "KeyA",
                down: true,
                repeat: false,
            },
            || Some('a'),
        );
        assert_eq!(rx.try_recv(), Ok(Typed::Char('a')));
    }

    #[test]
    fn watching_typing_needs_the_listener_without_any_hotkey_on_it() {
        let mut b = backend();
        let (tx, _rx) = channel();
        b.watch_typing(Some(tx)).unwrap();
        assert!(b.hook_info().is_some(), "watching starts the listener");
        b.apply(&[]);
        assert!(b.hook_info().is_some(), "no hotkeys left, still watching");
        b.watch_typing(None).unwrap();
        assert!(b.hook_info().is_none());
    }

    #[test]
    fn watching_without_input_monitoring_is_an_error() {
        let mut b = backend();
        b.start = |_, _| Err(HookError::Permission(PermKind::InputMonitoring));
        let (tx, rx) = channel();
        assert_eq!(
            b.watch_typing(Some(tx)),
            Err(HookError::Permission(PermKind::InputMonitoring))
        );
        assert_eq!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn watching_while_the_hooks_are_down_is_an_error() {
        let mut b = backend();
        b.start = |engine, _| {
            let live = std::sync::Arc::new(crate::platform::LiveInfo::new(true, true));
            assert!(crate::platform::installed::<()>(Err("gone".into()), &live, &engine).is_none());
            Ok((
                HookHandle::new(Box::new(|| {})).with_live(live),
                HookInfo {
                    swallow_capable: true,
                },
            ))
        };
        let (tx, rx) = channel();
        assert!(b.watch_typing(Some(tx)).is_err());
        assert_eq!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    }
}
