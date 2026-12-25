use std::time::Duration;

pub(crate) const WAKE_GAP: Duration = Duration::from_secs(5);
pub(crate) const BACKOFF_MAX: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    LoopEnded,
    PortInvalid,
    Wake,
    TapDisabled,
    ModsDiverged,
    Retry,
}

impl Reason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Reason::LoopEnded => "run loop ended (tap port invalidated)",
            Reason::PortInvalid => "tap mach port invalid",
            Reason::Wake => "wake from sleep",
            Reason::TapDisabled => "tap stays disabled after re-enable",
            Reason::ModsDiverged => "modifier state diverged from the OS",
            Reason::Retry => "retry after a failed create",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Probe {
    pub slept: Duration,
    pub loop_ended: bool,
    pub port_valid: bool,
    pub tap_enabled: bool,
    pub mods_tracked: u8,
    pub mods_actual: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Ok,
    Reenable,
    Recreate(Reason),
}

#[derive(Default)]
pub(crate) struct TapHealth {
    reenabled: bool,
    mods_suspect: bool,
}

impl TapHealth {
    pub(crate) fn step(&mut self, p: &Probe) -> Step {
        if p.loop_ended {
            return self.recreate(Reason::LoopEnded);
        }
        if !p.port_valid {
            return self.recreate(Reason::PortInvalid);
        }
        if p.slept >= WAKE_GAP {
            return self.recreate(Reason::Wake);
        }
        if !p.tap_enabled {
            if self.reenabled {
                return self.recreate(Reason::TapDisabled);
            }
            self.reenabled = true;
            return Step::Reenable;
        }
        self.reenabled = false;
        if p.mods_tracked != p.mods_actual {
            if self.mods_suspect {
                return self.recreate(Reason::ModsDiverged);
            }
            self.mods_suspect = true;
        } else {
            self.mods_suspect = false;
        }
        Step::Ok
    }

    fn recreate(&mut self, r: Reason) -> Step {
        *self = Self::default();
        Step::Recreate(r)
    }
}

pub(crate) fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(5)).min(BACKOFF_MAX)
}

pub(crate) trait TapOs {
    fn permitted(&self) -> bool;
    fn create(&mut self) -> bool;
    fn destroy(&mut self);
    fn enable(&mut self);
    fn reset_held(&mut self);
    fn lost(&mut self);
    fn sample(&mut self) -> OsSample;
    fn release_stale(&mut self, immediate: bool);
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OsSample {
    pub port_valid: bool,
    pub tap_enabled: bool,
    pub mods_tracked: u8,
    pub mods_actual: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    Quiet,
    Reenabled,
    Recreated(Reason),
    CreateFailed { retry_in: Duration },
}

pub(crate) struct Supervisor<O: TapOs> {
    pub os: O,
    health: TapHealth,
    up: bool,
    failures: u32,
    retry_at: Duration,
}

impl<O: TapOs> Supervisor<O> {
    pub(crate) fn started(os: O) -> Self {
        Self {
            os,
            health: TapHealth::default(),
            up: true,
            failures: 0,
            retry_at: Duration::ZERO,
        }
    }

    pub(crate) fn is_up(&self) -> bool {
        self.up
    }

    pub(crate) fn tick(&mut self, now: Duration, slept: Duration, loop_ended: bool) -> Tick {
        if !self.up {
            if now < self.retry_at {
                return Tick::Quiet;
            }
            return self.rebuild(Reason::Retry, now);
        }
        let s = self.os.sample();
        let p = Probe {
            slept,
            loop_ended,
            port_valid: s.port_valid,
            tap_enabled: s.tap_enabled,
            mods_tracked: s.mods_tracked,
            mods_actual: s.mods_actual,
        };
        match self.health.step(&p) {
            Step::Ok => {
                self.os.release_stale(false);
                Tick::Quiet
            }
            Step::Reenable => {
                tracing::info!("input: event tap was disabled, re-enabling it");
                self.os.enable();
                Tick::Reenabled
            }
            Step::Recreate(r) => self.rebuild(r, now),
        }
    }

    fn rebuild(&mut self, reason: Reason, now: Duration) -> Tick {
        self.os.reset_held();
        self.os.destroy();
        self.up = false;
        if !self.os.permitted() {
            self.os.lost();
            self.failures += 1;
            let wait = backoff(self.failures);
            self.retry_at = now + wait;
            tracing::warn!(
                reason = reason.as_str(),
                "input: event tap not re-created, Input Monitoring is not granted"
            );
            return Tick::CreateFailed { retry_in: wait };
        }
        if self.os.create() {
            self.up = true;
            self.failures = 0;
            self.health = TapHealth::default();
            tracing::info!(reason = reason.as_str(), "input: event tap re-created");
            Tick::Recreated(reason)
        } else {
            self.os.lost();
            self.failures += 1;
            let wait = backoff(self.failures);
            self.retry_at = now + wait;
            tracing::warn!(
                reason = reason.as_str(),
                retry_in_s = wait.as_secs(),
                "input: event tap could not be created, will retry"
            );
            Tick::CreateFailed { retry_in: wait }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::matcher::Raw;
    use lowk_types::{ActionId, BindSpec, Mods, Phase, Trigger};
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    const S: fn(u64) -> Duration = Duration::from_secs;

    fn healthy() -> Probe {
        Probe {
            slept: Duration::ZERO,
            loop_ended: false,
            port_valid: true,
            tap_enabled: true,
            mods_tracked: 0,
            mods_actual: 0,
        }
    }

    #[test]
    fn a_healthy_tap_is_left_alone() {
        let mut h = TapHealth::default();
        for _ in 0..10 {
            assert_eq!(h.step(&healthy()), Step::Ok);
        }
    }

    #[test]
    fn a_run_loop_that_ended_on_its_own_is_recreated() {
        let mut h = TapHealth::default();
        let p = Probe {
            loop_ended: true,
            ..healthy()
        };
        assert_eq!(h.step(&p), Step::Recreate(Reason::LoopEnded));
    }

    #[test]
    fn an_invalidated_port_is_recreated() {
        let mut h = TapHealth::default();
        let p = Probe {
            port_valid: false,
            ..healthy()
        };
        assert_eq!(h.step(&p), Step::Recreate(Reason::PortInvalid));
    }

    #[test]
    fn time_asleep_recreates_but_a_short_stall_does_not() {
        let mut h = TapHealth::default();
        assert_eq!(
            h.step(&Probe {
                slept: S(4),
                ..healthy()
            }),
            Step::Ok
        );
        assert_eq!(
            h.step(&Probe {
                slept: S(3600),
                ..healthy()
            }),
            Step::Recreate(Reason::Wake)
        );
    }

    #[test]
    fn a_disabled_tap_is_re_enabled_once_then_recreated() {
        let mut h = TapHealth::default();
        let off = Probe {
            tap_enabled: false,
            ..healthy()
        };
        assert_eq!(h.step(&off), Step::Reenable);
        assert_eq!(h.step(&off), Step::Recreate(Reason::TapDisabled));
        assert_eq!(h.step(&off), Step::Reenable);
        assert_eq!(h.step(&healthy()), Step::Ok);
        assert_eq!(
            h.step(&off),
            Step::Reenable,
            "a one-off disable does not accumulate"
        );
    }

    #[test]
    fn diverging_modifiers_need_two_ticks() {
        let mut h = TapHealth::default();
        let d = Probe {
            mods_actual: 0b10,
            ..healthy()
        };
        assert_eq!(h.step(&d), Step::Ok, "first look only suspects");
        assert_eq!(h.step(&healthy()), Step::Ok, "agreement clears the suspicion");
        assert_eq!(h.step(&d), Step::Ok);
        assert_eq!(h.step(&d), Step::Recreate(Reason::ModsDiverged));
    }

    #[test]
    fn hard_failures_beat_everything_else() {
        let mut h = TapHealth::default();
        let p = Probe {
            loop_ended: true,
            port_valid: false,
            tap_enabled: false,
            slept: S(100),
            ..healthy()
        };
        assert_eq!(h.step(&p), Step::Recreate(Reason::LoopEnded));
    }

    #[test]
    fn creation_retries_back_off_up_to_thirty_seconds() {
        let v: Vec<u64> = (0..8).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(v, [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[derive(Default)]
    struct FakeOs {
        permitted: bool,
        create_ok: bool,
        sample: Option<OsSample>,
        calls: Vec<&'static str>,
    }
    fn ok_sample() -> OsSample {
        OsSample {
            port_valid: true,
            tap_enabled: true,
            mods_tracked: 0,
            mods_actual: 0,
        }
    }
    impl TapOs for FakeOs {
        fn permitted(&self) -> bool {
            self.permitted
        }
        fn create(&mut self) -> bool {
            self.calls.push("create");
            self.create_ok
        }
        fn destroy(&mut self) {
            self.calls.push("destroy");
        }
        fn enable(&mut self) {
            self.calls.push("enable");
        }
        fn reset_held(&mut self) {
            self.calls.push("reset");
        }
        fn lost(&mut self) {
            self.calls.push("lost");
        }
        fn sample(&mut self) -> OsSample {
            self.sample.unwrap_or_else(ok_sample)
        }
        fn release_stale(&mut self, immediate: bool) {
            self.calls.push(if immediate { "stale!" } else { "stale" });
        }
    }
    fn sup() -> Supervisor<FakeOs> {
        Supervisor::started(FakeOs {
            permitted: true,
            create_ok: true,
            ..Default::default()
        })
    }

    #[test]
    fn supervisor_recovers_after_sleep_and_releases_held_state_first() {
        let mut s = sup();
        assert_eq!(s.tick(S(1), S(0), false), Tick::Quiet);
        assert_eq!(s.tick(S(7200), S(7199), false), Tick::Recreated(Reason::Wake));
        let c = &s.os.calls;
        let (r, d, n) = (
            c.iter().position(|x| *x == "reset").unwrap(),
            c.iter().position(|x| *x == "destroy").unwrap(),
            c.iter().position(|x| *x == "create").unwrap(),
        );
        assert!(r < d && d < n, "reset, destroy, then create: {c:?}");
        assert!(s.is_up());
        assert_eq!(s.tick(S(7201), S(0), false), Tick::Quiet);
    }

    #[test]
    fn supervisor_keeps_retrying_with_backoff_until_the_tap_can_be_created() {
        let mut s = sup();
        s.os.create_ok = false;
        s.os.sample = Some(OsSample {
            port_valid: false,
            ..ok_sample()
        });
        assert_eq!(s.tick(S(10), S(0), false), Tick::CreateFailed { retry_in: S(2) });
        assert!(!s.is_up());
        assert_eq!(
            s.tick(S(11), S(0), false),
            Tick::Quiet,
            "waiting for the back-off"
        );
        assert_eq!(s.tick(S(12), S(0), false), Tick::CreateFailed { retry_in: S(4) });
        s.os.create_ok = true;
        assert_eq!(s.tick(S(16), S(0), false), Tick::Recreated(Reason::Retry));
        s.os.sample = None;
        assert_eq!(s.tick(S(17), S(0), false), Tick::Quiet);
    }

    #[test]
    fn supervisor_never_creates_a_tap_without_the_permission() {
        let mut s = sup();
        s.os.permitted = false;
        assert!(matches!(s.tick(S(1), S(0), true), Tick::CreateFailed { .. }));
        assert!(!s.os.calls.contains(&"create"), "{:?}", s.os.calls);
        s.os.permitted = true;
        assert_eq!(s.tick(S(10), S(0), false), Tick::Recreated(Reason::Retry));
    }

    #[test]
    fn supervisor_reports_a_tap_it_cannot_bring_back() {
        for (permitted, create_ok) in [(false, true), (true, false)] {
            let mut s = sup();
            s.os.permitted = permitted;
            s.os.create_ok = create_ok;
            s.tick(S(1), S(0), true);
            assert!(s.os.calls.contains(&"lost"), "{:?}", s.os.calls);
        }
        let mut s = sup();
        s.tick(S(1), S(0), true);
        assert!(!s.os.calls.contains(&"lost"), "re-created at once");
    }

    #[test]
    fn supervisor_re_enables_without_losing_state() {
        let mut s = sup();
        s.os.sample = Some(OsSample {
            tap_enabled: false,
            ..ok_sample()
        });
        assert_eq!(s.tick(S(1), S(0), false), Tick::Reenabled);
        assert_eq!(s.os.calls, vec!["enable"]);
    }

    #[test]
    fn supervisor_checks_stale_keys_only_while_healthy() {
        let mut s = sup();
        s.tick(S(1), S(0), false);
        assert_eq!(s.os.calls, vec!["stale"]);
        s.os.calls.clear();
        s.tick(S(2), S(0), true);
        assert!(!s.os.calls.contains(&"stale"));
    }

    #[test]
    fn a_healthy_tap_is_never_replaced_however_long_it_idles() {
        let mut s = sup();
        for t in 1..=600 {
            assert_eq!(s.tick(S(t), S(0), false), Tick::Quiet);
        }
        assert!(!s.os.calls.contains(&"create") && !s.os.calls.contains(&"destroy"));
    }

    struct EngineOs {
        engine: Arc<Engine>,
        os_mods: Arc<Mutex<Mods>>,
        tracked: Mods,
    }
    fn pack(m: Mods) -> u8 {
        m.shift as u8 | (m.ctrl as u8) << 1 | (m.alt as u8) << 2 | (m.meta as u8) << 3
    }
    impl TapOs for EngineOs {
        fn permitted(&self) -> bool {
            true
        }
        fn create(&mut self) -> bool {
            let m = *self.os_mods.lock().unwrap();
            self.tracked = m;
            self.engine.baseline_mods(m);
            true
        }
        fn destroy(&mut self) {}
        fn enable(&mut self) {}
        fn reset_held(&mut self) {
            self.tracked = Mods::NONE;
            self.engine.on_raw(Raw::Reset);
        }
        fn sample(&mut self) -> OsSample {
            OsSample {
                port_valid: true,
                tap_enabled: true,
                mods_tracked: pack(self.tracked),
                mods_actual: pack(*self.os_mods.lock().unwrap()),
            }
        }
        fn lost(&mut self) {}
        fn release_stale(&mut self, _immediate: bool) {}
    }

    #[test]
    fn recovery_while_control_is_held_rebuilds_once_fires_nothing_and_the_next_press_fires() {
        let (tx, rx): (_, Receiver<_>) = channel();
        let engine = Arc::new(Engine::new(tx));
        engine.set_binds(vec![BindSpec {
            action: ActionId::ClickHold,
            trigger: Trigger::ModifierOnly { mods: Mods::CTRL },
            swallow: false,
            template: None,
        }]);
        let os_mods = Arc::new(Mutex::new(Mods::NONE));
        let mut s = Supervisor::started(EngineOs {
            engine: engine.clone(),
            os_mods: os_mods.clone(),
            tracked: Mods::NONE,
        });
        *os_mods.lock().unwrap() = Mods::CTRL;
        s.os.tracked = Mods::CTRL;
        engine.on_raw(Raw::Mods(Mods::CTRL));
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Down);
        assert_eq!(s.tick(S(1), S(3600), false), Tick::Recreated(Reason::Wake));
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Up);
        for t in 2..12 {
            assert_eq!(s.tick(S(t), S(0), false), Tick::Quiet, "no repeated rebuilds");
        }
        assert!(rx.try_recv().is_err(), "the held modifier does not fire again");
        *os_mods.lock().unwrap() = Mods::NONE;
        s.os.tracked = Mods::NONE;
        engine.on_raw(Raw::Mods(Mods::NONE));
        assert!(rx.try_recv().is_err());
        *os_mods.lock().unwrap() = Mods::CTRL;
        s.os.tracked = Mods::CTRL;
        engine.on_raw(Raw::Mods(Mods::CTRL));
        assert_eq!(rx.try_recv().unwrap().phase, Phase::Down);
        assert!(rx.try_recv().is_err());
    }
}
