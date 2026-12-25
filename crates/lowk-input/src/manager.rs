use crate::combo::{ComboBackend, ComboEvents, ComboRegistrar};
use crate::conflicts::{analyze, ConflictKind};
use crate::cursor::SystemCursor;
use crate::lowlevel::LowLevelBackend;
use crate::platform::PermSnapshot;
use lowk_types::{
    ActionId, BindEvent, BindReport, BindSpec, BindStatus, BindStatusEntry, CursorSource, InputBackend, Os,
    PermKind, Result, Trigger,
};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputStatus {
    pub combo_adapter: bool,
    pub hook_running: bool,
    pub can_swallow: bool,
    pub permissions: PermSnapshot,
    pub working_without_hook: Vec<ActionId>,
    pub needs_hook: Vec<ActionId>,
}

pub struct InputManager {
    os: Os,
    combo: Option<ComboBackend>,
    low: LowLevelBackend,
    rx: Mutex<Option<Receiver<BindEvent>>>,
    status: InputStatus,
    applied: Option<Applied>,
}

struct Applied {
    binds: Vec<BindSpec>,
    live: Vec<bool>,
    permissions: PermSnapshot,
    report: BindReport,
    retry: bool,
}

impl InputManager {
    pub fn new(registrar: Option<Box<dyn ComboRegistrar>>) -> Self {
        Self::with_os(Os::current(), registrar)
    }

    pub fn with_os(os: Os, registrar: Option<Box<dyn ComboRegistrar>>) -> Self {
        let (tx, rx) = channel();
        Self {
            os,
            combo: registrar.map(|r| ComboBackend::with_sender(r, tx.clone())),
            low: LowLevelBackend::with_sender(tx),
            rx: Mutex::new(Some(rx)),
            status: InputStatus::default(),
            applied: None,
        }
    }

    pub fn combo_events(&self) -> Option<ComboEvents> {
        self.combo.as_ref().map(|c| c.events_handle())
    }

    pub fn reset_holds(&self) {
        self.low.reset_holds();
    }

    pub fn watch_typing(
        &mut self,
        tx: Option<std::sync::mpsc::Sender<crate::Typed>>,
    ) -> std::result::Result<(), crate::HookError> {
        self.low.watch_typing(tx)
    }

    pub fn status(&self) -> InputStatus {
        let mut st = self.status.clone();
        let info = self.low.hook_info();
        st.hook_running = info.is_some();
        st.can_swallow = info.is_some_and(|i| i.swallow_capable);
        st
    }

    pub fn retry_failed(&mut self) {
        if let Some(a) = &mut self.applied {
            a.retry = a
                .report
                .entries
                .iter()
                .any(|e| matches!(e.status, BindStatus::Failed(_)));
        }
    }

    pub fn set_live_binds(
        &mut self,
        binds: &[BindSpec],
        live: impl Fn(ActionId) -> bool,
    ) -> Result<BindReport> {
        let live: Vec<bool> = binds.iter().map(|b| live(b.action)).collect();
        let permissions = self.low.permissions();
        if let Some(a) = &self.applied {
            if a.binds == binds && a.live == live && a.permissions == permissions && !a.retry {
                return Ok(a.report.clone());
            }
        }
        let report = self.register(binds, &live);
        self.applied = Some(Applied {
            binds: binds.to_vec(),
            live,
            permissions,
            report: report.clone(),
            retry: false,
        });
        Ok(report)
    }

    fn last_status(&self, bind: &BindSpec) -> BindStatus {
        self.applied
            .as_ref()
            .and_then(|a| {
                let i = a.binds.iter().position(|b| b == bind)?;
                Some(a.report.entries[i].status.clone())
            })
            .filter(|s| !matches!(s, BindStatus::Conflict(_)))
            .unwrap_or(BindStatus::Active)
    }

    pub fn cursor(&self) -> Arc<dyn CursorSource> {
        Arc::new(SystemCursor)
    }

    pub fn request_input_monitoring(&self) -> bool {
        crate::platform::request_input_monitoring()
    }

    pub fn record_start(&mut self) -> Result<Receiver<Trigger>> {
        self.low.start_record()
    }

    pub fn record_stop(&mut self) {
        self.low.stop_record();
    }
}

impl InputBackend for InputManager {
    fn set_hold_delay(&mut self, delay: Duration) {
        self.low.set_hold_delay(delay);
    }

    fn set_binds(&mut self, binds: &[BindSpec]) -> Result<BindReport> {
        self.set_live_binds(binds, |_| true)
    }

    fn events(&self) -> Receiver<BindEvent> {
        self.rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .unwrap_or_else(|| channel().1)
    }
}

impl InputManager {
    fn register(&mut self, binds: &[BindSpec], live: &[bool]) -> BindReport {
        let mut status: Vec<Option<BindStatus>> = vec![None; binds.len()];
        let mut os_note: Vec<Option<&'static str>> = vec![None; binds.len()];

        let mut skip = vec![false; binds.len()];
        for c in analyze(self.os, binds) {
            match c.kind {
                ConflictKind::Duplicate { of } => {
                    skip[c.index] = true;
                    status[c.index] = Some(BindStatus::Conflict(format!("duplicate of {of:?}")));
                }
                ConflictKind::Os(name) => os_note[c.index] = Some(name),
            }
        }

        let mut via_low: Vec<usize> = Vec::new();
        if let Some(c) = self.combo.as_mut() {
            c.clear();
        }
        for (i, b) in binds.iter().enumerate() {
            if skip[i] {
                continue;
            }
            if !live[i] {
                status[i] = Some(self.last_status(b));
                continue;
            }
            let plain = matches!(b.trigger, Trigger::Combo { .. }) && !b.swallow;
            match (plain, self.combo.as_mut()) {
                (true, Some(c)) => match c.register_one(b) {
                    Ok(()) => status[i] = Some(BindStatus::Active),
                    Err(_) => via_low.push(i),
                },
                _ => via_low.push(i),
            }
        }
        let low_binds: Vec<BindSpec> = via_low.iter().map(|&i| binds[i].clone()).collect();
        let low_status = self.low.apply(&low_binds);
        for (&i, s) in via_low.iter().zip(low_status) {
            status[i] = Some(s);
        }

        for (i, note) in os_note.iter().enumerate() {
            if let (Some(n), Some(BindStatus::Active)) = (note, &status[i]) {
                status[i] = Some(BindStatus::Conflict((*n).to_owned()));
            }
        }

        let info = self.low.hook_info();
        let mut st = InputStatus {
            combo_adapter: self.combo.is_some(),
            hook_running: info.is_some(),
            can_swallow: info.is_some_and(|i| i.swallow_capable),
            permissions: self.low.permissions(),
            ..Default::default()
        };
        for (i, b) in binds.iter().enumerate().filter(|(i, _)| live[*i]) {
            let via_hook = via_low.contains(&i);
            match (&status[i], via_hook, info.is_some()) {
                (Some(BindStatus::Degraded(PermKind::InputMonitoring)), _, _)
                | (Some(BindStatus::Failed(_)), true, _) => st.needs_hook.push(b.action),
                (Some(BindStatus::Active | BindStatus::Conflict(_)), false, _) => {
                    st.working_without_hook.push(b.action)
                }
                _ => {}
            }
        }
        self.status = st;

        BindReport {
            entries: binds
                .iter()
                .zip(status)
                .map(|(b, s)| BindStatusEntry {
                    action: b.action,
                    template: b.template.clone(),
                    status: s.unwrap_or(BindStatus::Failed("not routed".into())),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combo::fake::FakeRegistrar;
    use lowk_types::{default_binds, Phase};

    fn no_desktop() -> bool {
        cfg!(target_os = "macos") && std::env::var("LOWK_REAL_HOOK_TESTS").as_deref() != Ok("1")
    }

    #[test]
    fn plain_combos_go_to_adapter_others_to_hook() {
        if no_desktop() {
            return;
        }
        let reg = FakeRegistrar::default();
        let registered = reg.registered.clone();
        let mut m = InputManager::with_os(Os::Macos, Some(Box::new(reg)));
        let rep = m.set_binds(&default_binds(Os::Macos)).unwrap();
        assert_eq!(registered.lock().unwrap().len(), 8);
        let mv = rep
            .entries
            .iter()
            .find(|e| e.action == ActionId::MoveHold)
            .unwrap();
        assert!(!matches!(mv.status, BindStatus::Conflict(_)));
        assert!(m.status().combo_adapter);
        for e in rep
            .entries
            .iter()
            .filter(|e| !matches!(e.action, ActionId::MoveHold | ActionId::ClickHold))
        {
            assert_eq!(e.status, BindStatus::Active, "{:?}", e.action);
        }
    }

    #[test]
    fn refused_combo_falls_back_and_duplicates_conflict() {
        if no_desktop() {
            return;
        }
        let reg = FakeRegistrar::default();
        reg.refuse.lock().unwrap().push(ActionId::AskBrief);
        let mut m = InputManager::with_os(Os::Windows, Some(Box::new(reg)));
        let mut binds = default_binds(Os::Windows);
        binds.push(binds[1].clone());
        let rep = m.set_binds(&binds).unwrap();
        assert!(matches!(
            rep.entries.last().unwrap().status,
            BindStatus::Conflict(_)
        ));
        let ask = &rep.entries[0];
        assert!(!matches!(ask.status, BindStatus::Active) || m.status().hook_running);
    }

    #[test]
    fn released_hotkeys_are_registered_once_and_stay_unbroken_in_the_report() {
        let reg = FakeRegistrar::default();
        let log = reg.log.clone();
        let mut m = InputManager::with_os(Os::Macos, Some(Box::new(reg)));
        let mut binds: Vec<BindSpec> = default_binds(Os::Macos)
            .into_iter()
            .filter(|b| matches!(b.trigger, Trigger::Combo { .. }) && !b.swallow)
            .collect();
        let duplicate = BindSpec {
            action: ActionId::PanicHide,
            ..binds[0].clone()
        };
        binds.push(duplicate);
        let hidden = |a| a == ActionId::ToggleOverlay;
        let took = |log: &std::sync::Mutex<Vec<ActionId>>| std::mem::take(&mut *log.lock().unwrap());
        let full = m.set_live_binds(&binds, |_| true).unwrap();
        assert_eq!(took(&log).len(), binds.len() - 1);

        let released = m.set_live_binds(&binds, hidden).unwrap();
        assert_eq!(
            took(&log),
            [ActionId::ToggleOverlay],
            "one registration, only what stays live"
        );
        assert_eq!(released, full, "conflicts stay, released hotkeys are not broken");

        m.set_live_binds(&binds, hidden).unwrap();
        assert_eq!(took(&log), [], "nothing changed");

        m.set_live_binds(&binds, |_| true).unwrap();
        assert_eq!(took(&log).len(), binds.len() - 1);
    }

    #[test]
    fn a_failed_hotkey_is_tried_again_only_when_saved() {
        let reg = FakeRegistrar::default();
        let log = reg.log.clone();
        let mut m = InputManager::with_os(Os::Macos, Some(Box::new(reg)));
        let combo = |action, key: &str| BindSpec {
            action,
            trigger: Trigger::Combo {
                mods: lowk_types::Mods::META,
                key: lowk_types::KeyCode::new(key),
            },
            swallow: false,
            template: None,
        };
        let binds = [
            combo(ActionId::ToggleOverlay, "KeyO"),
            combo(ActionId::Ask, "NoSuchKey"),
        ];
        let first = m.set_binds(&binds).unwrap();
        assert!(matches!(first.entries[1].status, BindStatus::Failed(_)));
        log.lock().unwrap().clear();
        m.set_binds(&binds).unwrap();
        assert_eq!(*log.lock().unwrap(), [], "a phase change releases no held key");
        m.retry_failed();
        m.set_binds(&binds).unwrap();
        assert_eq!(*log.lock().unwrap(), [ActionId::ToggleOverlay]);
        log.lock().unwrap().clear();
        m.set_binds(&binds).unwrap();
        assert_eq!(*log.lock().unwrap(), [], "one retry per save");
    }

    #[test]
    fn combo_events_reach_merged_channel() {
        let mut m = InputManager::with_os(Os::Macos, Some(Box::new(FakeRegistrar::default())));
        let rx = m.events();
        m.set_binds(&[]).unwrap();
        let h = m.combo_events().unwrap();
        h.pressed(ActionId::Ask, None);
        h.released(ActionId::Ask, None);
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Down);
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Up);
    }

    #[test]
    fn without_adapter_everything_goes_to_hook() {
        if no_desktop() {
            return;
        }
        let mut m = InputManager::with_os(Os::current(), None);
        let rep = m.set_binds(&default_binds(Os::current())).unwrap();
        assert_eq!(rep.entries.len(), 10);
        assert!(!m.status().combo_adapter);
    }
}
